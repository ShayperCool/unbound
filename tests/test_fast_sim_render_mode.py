#!/usr/bin/env python3
"""
End-to-end test suite for Fast-Sim / No-Render & On-Demand Lazy Render mode
(`--render-mode always|on-demand|none`, `--software-gpu`, and MCP `playmode`/`play_step`/`screenshot`).

Verifies:
  1. Fast-sim throughput: 600 frames (10.0s @ 60 FPS) in `none` and `on_demand` run in a
     fraction of a second with 0 GPU frames rendered during stepping; `screenshot` in `none`
     fails cleanly with `render_disabled` unless `force_render=true`.
  2. Semantic equivalence: PhysX rigidbody motion, FixedUpdate/Update/LateUpdate/WaitForEndOfFrame
     counts, Camera.WorldToScreenPoint, Canvas/RectTransform layout, and script-created
     Shader/Material/RenderTexture/Texture2D/CommandBuffer match 1:1 between `always`,
     `on_demand`, and `none`.
  3. Lazy on-demand screenshot parity: step 60 frames with `render_mode=on_demand` (0 renders
     during frames 1-60), capture `screenshot` on frame 60, and verify pixel-for-pixel parity
     against `render_mode=always` (`MAE`, `median_block32`, `max_block32`), plus mid-session
     `on_demand -> always -> on_demand` transitions and `unbound run` CLI parity.
  4. Software fallback & GPU-less resilience: `--render-mode=none` succeeds with zero GPU
     device (`DISPLAY=""` and `VK_ICD_FILENAMES="/nonexistent"`), and
     `--render-mode=on-demand --software-gpu` renders a valid non-black PNG via CPU fallback
     when a software Vulkan/wgpu adapter (e.g. Mesa Lavapipe) is present.
  5. Opt-in virtual wall clock (`--virtual-wall-clock`, `--virtual-clock-start`, MCP
     `playmode`/`play_enter`/`set_render_mode`): advances `DateTime.Now`/`UtcNow`/`Today`
     and `DateTimeOffset.Now`/`UtcNow` synchronously with virtual frame time (including
     midnight `Today` rollover and `Time.timeScale = 0`), leaves `Stopwatch` strictly on real
     time, preserves disabled-by-default behavior on a shared `--project-data` cache, and
     maintains `always` vs `on_demand` visual + state parity.

Usage:
    python3 tests/test_fast_sim_render_mode.py [--unbound /path/to/unbound]
"""

from __future__ import annotations

import argparse
import base64
import io
import json
import os
import re
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path


def resolve_unbound_bin(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit).expanduser().resolve()
        if not p.is_file():
            raise SystemExit(f"--unbound binary not found: {p}")
        return p
    repo = Path(__file__).resolve().parents[1]
    sys.path.insert(0, str(repo / "tools"))
    import build as unbound_build  # type: ignore

    target = unbound_build.default_target(repo, unbound_build.build_root())
    for cand in (
        target / "release" / "unbound",
        repo / "target" / "release" / "unbound",
    ):
        if cand.is_file():
            return cand
    raise SystemExit("Could not locate release `unbound` binary; pass --unbound PATH")


class McpStdioClient:
    def __init__(self, proc: subprocess.Popen[bytes]):
        self.proc = proc
        self._next_id = 1
        self.stderr_lines: list[str] = []
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for raw in self.proc.stderr:
            self.stderr_lines.append(raw.decode("utf-8", errors="replace").rstrip("\r\n"))

    def send_raw(self, obj: dict) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write((json.dumps(obj, separators=(",", ":")) + "\n").encode("utf-8"))
        self.proc.stdin.flush()

    def request(self, method: str, params: dict | None = None, timeout: float = 120.0) -> dict:
        req_id = self._next_id
        self._next_id += 1
        payload: dict = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            payload["params"] = params
        self.send_raw(payload)
        assert self.proc.stdout is not None
        box: list[bytes] = []
        err: list[BaseException] = []

        def read_line() -> None:
            try:
                box.append(self.proc.stdout.readline())  # type: ignore[union-attr]
            except BaseException as exc:
                err.append(exc)

        t = threading.Thread(target=read_line, daemon=True)
        t.start()
        t.join(timeout)
        if t.is_alive():
            raise TimeoutError(
                f"Timeout waiting for MCP response id={req_id}\n" + "\n".join(self.stderr_lines[-40:])
            )
        if err:
            raise err[0]
        if not box or not box[0]:
            raise RuntimeError(
                f"EOF waiting for id={req_id} (rc={self.proc.poll()})\n"
                + "\n".join(self.stderr_lines[-40:])
            )
        msg = json.loads(box[0].decode("utf-8"))
        if msg.get("id") != req_id:
            raise AssertionError(f"Mismatched id: expected {req_id}, got {msg!r}")
        if msg.get("error") is not None:
            raise RuntimeError(f"JSON-RPC error: {msg['error']}")
        return msg["result"]

    def notify(self, method: str, params: dict | None = None) -> None:
        payload: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            payload["params"] = params
        self.send_raw(payload)

    def initialize(self) -> None:
        res = self.request(
            "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "fast-sim-test", "version": "1.0"},
            },
        )
        assert res["serverInfo"]["name"] == "unbound-edit"
        self.notify("notifications/initialized")

    def call_tool(self, name: str, arguments: dict | None = None, *, expect_error: bool = False) -> dict:
        res = self.request("tools/call", {"name": name, "arguments": arguments or {}})
        is_err = bool(res.get("isError", False))
        content = res.get("content", [])
        parsed: dict = {}
        for item in content:
            if item.get("type") == "text":
                try:
                    data = json.loads(item["text"])
                    if isinstance(data, dict):
                        parsed.update(data)
                    else:
                        parsed["value"] = data
                except json.JSONDecodeError:
                    parsed["text"] = item["text"]
            elif item.get("type") == "image":
                parsed["imageBase64"] = item["data"]
                parsed["mimeType"] = item.get("mimeType")
        if expect_error:
            assert is_err, f"Expected error for {name}, got success: {parsed}"
            return parsed
        assert not is_err, f"Tool {name} failed: {parsed}\nStderr:\n" + "\n".join(self.stderr_lines[-25:])
        return parsed

    def close(self) -> None:
        try:
            self.call_tool("session_close", {"discard": True})
        except Exception:
            pass
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except Exception:
            pass
        try:
            self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)


def decode_png_rgba(data: bytes) -> tuple[int, int, bytes]:
    """Minimal pure-stdlib PNG decoder for 8-bit RGB/RGBA non-interlaced PNGs."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "Not a valid PNG signature"
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk)
            assert bit_depth == 8 and comp == 0 and filt == 0 and interlace == 0
            assert color_type in (2, 6), f"Unsupported PNG color_type {color_type}"
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    raw = zlib.decompress(bytes(idat))
    out = bytearray(width * height * 4)
    prev = bytearray(stride)
    idx = 0
    for y in range(height):
        ftype = raw[idx]
        idx += 1
        row = bytearray(raw[idx : idx + stride])
        idx += stride
        if ftype == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((left + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        prev = row
        dst_off = y * width * 4
        if bpp == 4:
            out[dst_off : dst_off + width * 4] = row
        else:
            for x in range(width):
                out[dst_off + x * 4 : dst_off + x * 4 + 3] = row[x * 3 : x * 3 + 3]
                out[dst_off + x * 4 + 3] = 255
    return width, height, bytes(out)


def compare_png_metrics(png_a: bytes, png_b: bytes) -> dict[str, float]:
    wa, ha, rgba_a = decode_png_rgba(png_a)
    wb, hb, rgba_b = decode_png_rgba(png_b)
    assert (wa, ha) == (wb, hb), f"Dimension mismatch: {(wa, ha)} vs {(wb, hb)}"
    total_abs = 0
    for i in range(0, len(rgba_a), 4):
        total_abs += abs(rgba_a[i] - rgba_b[i])
        total_abs += abs(rgba_a[i + 1] - rgba_b[i + 1])
        total_abs += abs(rgba_a[i + 2] - rgba_b[i + 2])
    mae = total_abs / (wa * ha * 3)

    block_maes: list[float] = []
    for by in range(0, ha, 32):
        for bx in range(0, wa, 32):
            bh = min(32, ha - by)
            bw = min(32, wa - bx)
            b_sum = 0
            for y in range(by, by + bh):
                row_off = y * wa * 4
                for x in range(bx, bx + bw):
                    p = row_off + x * 4
                    b_sum += (
                        abs(rgba_a[p] - rgba_b[p])
                        + abs(rgba_a[p + 1] - rgba_b[p + 1])
                        + abs(rgba_a[p + 2] - rgba_b[p + 2])
                    )
            block_maes.append(b_sum / (bw * bh * 3))
    return {
        "mae": mae,
        "median_block32": statistics.median(block_maes),
        "max_block32": max(block_maes),
    }


def assert_non_black_png(png: bytes) -> None:
    w, h, rgba = decode_png_rgba(png)
    assert w >= 64 and h >= 64
    rgb_sum = 0
    distinct = set()
    for i in range(0, len(rgba), 4):
        rgb = (rgba[i], rgba[i + 1], rgba[i + 2])
        rgb_sum += rgb[0] + rgb[1] + rgb[2]
        if len(distinct) < 8:
            distinct.add(rgb)
    mean_rgb = rgb_sum / (w * h * 3)
    assert mean_rgb > 5.0, f"PNG appears nearly black (mean RGB={mean_rgb:.2f})"
    assert len(distinct) >= 3, f"PNG lacks expected scene variation (distinct={distinct})"


def create_fixture_project(root: Path) -> None:
    """Creates a Unity 6000.0.71f1 project with a moving rig, UI, audio, physics and callbacks."""
    (root / "Assets" / "Scenes").mkdir(parents=True)
    (root / "Assets" / "Scripts").mkdir(parents=True)
    (root / "Packages").mkdir(parents=True)
    (root / "ProjectSettings").mkdir(parents=True)

    (root / "ProjectSettings" / "ProjectVersion.txt").write_text(
        "m_EditorVersion: 6000.0.71f1\n", encoding="utf-8"
    )
    (root / "Packages" / "manifest.json").write_text(
        json.dumps({"dependencies": {
            "com.unity.modules.physics": "1.0.0",
            "com.unity.modules.ui": "1.0.0",
            "com.unity.modules.audio": "1.0.0",
            "com.unity.modules.animation": "1.0.0",
            "com.unity.modules.particlesystem": "1.0.0",
            "com.unity.ugui": "2.0.0",
        }}, indent=2),
        encoding="utf-8",
    )
    (root / "ProjectSettings" / "EditorBuildSettings.asset").write_text(
        """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1045 &1
EditorBuildSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Main.unity
    guid: 11111111111111111111111111111111
""",
        encoding="utf-8",
    )
    (root / "ProjectSettings" / "TimeManager.asset").write_text(
        """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!5 &1
TimeManager:
  m_ObjectHideFlags: 0
  Fixed Timestep: 0.02
  Maximum Allowed Timestep: 0.33333334
  m_TimeScale: 1
  Maximum Particle Timestep: 0.03
""",
        encoding="utf-8",
    )

    script_guid = "22222222222222222222222222222222"
    (root / "Assets" / "Scripts" / "SimProbe.cs").write_text(
        """using System.Collections;
using System.Globalization;
using UnityEngine;
using UnityEngine.Rendering;

using UnityEngine.Animations;
using UnityEngine.Playables;
using UnityEngine.UI;

public class SimEvents : MonoBehaviour
{
    public int collisions, triggers, animationEvents, becameVisible, becameInvisible;
    void OnCollisionEnter(Collision collision) => collisions++;
    void OnTriggerEnter(Collider other) => triggers++;
    void OnProbeEvent() => animationEvents++;
    void OnBecameVisible() => becameVisible++;
    void OnBecameInvisible() => becameInvisible++;
}

public class SimProbe : MonoBehaviour
{
    public int fixedUpdateCount;
    public int updateCount;
    public int lateUpdateCount;
    public int endOfFrameCount;
    public float sphereY;
    public float screenX;
    public float screenY;
    public float canvasWidth;
    public float canvasHeight;
    public bool gpuObjectsSafe;

    private SimEvents _contacts, _events, _visEvents;
    private PlayableGraph _graph, _culledGraph, _hiddenGraph;
    private AudioSource _audio;
    private SkinnedMeshRenderer _skin;
    private Transform _bone, _culledBone, _hiddenBone;
    private ParticleSystem _psIn, _psOut;
    private GameObject _visProbe;
    private Renderer _visRenderer;
    private Image _image;
    private Mesh _baked;
    private GameObject _sphere;
    private GameObject _cube;
    private RectTransform _panelRect;
    private RenderTexture _rt;
    private Texture2D _tex;
    private Material _mat;
    private CommandBuffer _cb;

    void Awake()
    {
        // Build a deterministic colorful scene with PhysX physics, a rotating cube, and a Canvas.
        var lightGo = new GameObject("Sun");
        var light = lightGo.AddComponent<Light>();
        light.type = LightType.Directional;
        light.color = new Color(1.0f, 0.96f, 0.88f, 1f);
        light.intensity = 1.2f;
        lightGo.transform.rotation = Quaternion.Euler(45f, -30f, 0f);

        var ground = GameObject.CreatePrimitive(PrimitiveType.Cube);
        ground.name = "Ground";
        ground.transform.position = new Vector3(0f, -1.5f, 0f);
        ground.transform.localScale = new Vector3(10f, 1f, 10f);
        var groundMat = new Material(Shader.Find("Standard"));
        groundMat.color = new Color(0.25f, 0.55f, 0.30f, 1f);
        ground.GetComponent<Renderer>().sharedMaterial = groundMat;

        _sphere = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        _sphere.name = "FallingSphere";
        _sphere.transform.position = new Vector3(-1.2f, 2.5f, 0f);
        var rb = _sphere.AddComponent<Rigidbody>();
        rb.mass = 1.0f;
        _contacts = _sphere.AddComponent<SimEvents>();
        var trigger = new GameObject("Trigger").AddComponent<BoxCollider>();
        trigger.isTrigger = true;
        trigger.transform.position = new Vector3(-1.2f, 1f, 0f);

        gameObject.AddComponent<AudioListener>();
        _audio = gameObject.AddComponent<AudioSource>();
        _audio.clip = AudioClip.Create("Clock", 96000, 1, 48000, false);
        _audio.loop = true;
        _audio.Play();
        var sphereMat = new Material(Shader.Find("Standard"));
        sphereMat.color = new Color(0.90f, 0.25f, 0.20f, 1f);
        _sphere.GetComponent<Renderer>().sharedMaterial = sphereMat;

        _cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        _cube.name = "SpinningCube";
        _cube.transform.position = new Vector3(1.5f, 0.5f, 0f);
        var cubeMat = new Material(Shader.Find("Standard"));
        cubeMat.color = new Color(0.20f, 0.45f, 0.92f, 1f);
        _cube.GetComponent<Renderer>().sharedMaterial = cubeMat;

        var canvasGo = new GameObject("HudCanvas");
        var canvas = canvasGo.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        var panelGo = new GameObject("HudPanel");
        panelGo.transform.SetParent(canvasGo.transform, false);
        _panelRect = panelGo.AddComponent<RectTransform>();
        _panelRect.anchorMin = new Vector2(0f, 0f);
        _panelRect.anchorMax = new Vector2(1f, 1f);
        _panelRect.offsetMin = Vector2.zero;
        _panelRect.offsetMax = Vector2.zero;

        _image = new GameObject("Indicator", typeof(RectTransform)).AddComponent<Image>();
        _image.transform.SetParent(_panelRect, false);
        _image.rectTransform.sizeDelta = new Vector2(48f, 16f);
        _image.rectTransform.anchoredPosition = new Vector2(0f, 90f);

        var rig = new GameObject("Rig");
        _events = rig.AddComponent<SimEvents>();
        var animator = rig.AddComponent<Animator>();
        animator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
        _bone = new GameObject("Bone").transform;
        _bone.SetParent(rig.transform, false);
        _skin = rig.AddComponent<SkinnedMeshRenderer>();
        var weight = new BoneWeight { boneIndex0 = 0, weight0 = 1f };
        _skin.sharedMesh = new Mesh {
            vertices = new[] { Vector3.zero, Vector3.up, Vector3.right },
            triangles = new[] { 0, 1, 2 },
            boneWeights = new[] { weight, weight, weight },
            bindposes = new[] { Matrix4x4.identity },
        };
        _skin.sharedMesh.RecalculateNormals();
        _skin.sharedMesh.RecalculateBounds();
        _skin.bones = new[] { _bone };
        _skin.sharedMaterial = cubeMat;
        _baked = new Mesh();
        var clip = new AnimationClip();
        clip.SetCurve("Bone", typeof(Transform), "localPosition.y", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        clip.AddEvent(new AnimationEvent { time = 0.25f, functionName = "OnProbeEvent" });
        _graph = PlayableGraph.Create("BoneAnimation");
        var output = AnimationPlayableOutput.Create(_graph, "Bone", animator);
        output.SetSourcePlayable(AnimationClipPlayable.Create(_graph, clip));
        _graph.Play();

        // Visibility-culled Animator (CullUpdateTransforms) in view + out-of-view control.
        var culledClip = new AnimationClip();
        culledClip.SetCurve("Bone", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        var culledRig = new GameObject("CulledRig");
        culledRig.transform.position = new Vector3(0f, 0f, 0f);
        var culledMesh = GameObject.CreatePrimitive(PrimitiveType.Cube);
        culledMesh.transform.SetParent(culledRig.transform, false);
        culledMesh.transform.localScale = new Vector3(0.4f, 0.4f, 0.4f);
        culledMesh.GetComponent<Renderer>().sharedMaterial = cubeMat;
        _culledBone = new GameObject("Bone").transform;
        _culledBone.SetParent(culledRig.transform, false);
        var culledAnim = culledRig.AddComponent<Animator>();
        culledAnim.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
        _culledGraph = PlayableGraph.Create("CulledBoneAnimation");
        AnimationPlayableOutput.Create(_culledGraph, "CulledBone", culledAnim)
            .SetSourcePlayable(AnimationClipPlayable.Create(_culledGraph, culledClip));
        _culledGraph.Play();

        var hiddenRig = new GameObject("HiddenRig");
        hiddenRig.transform.position = new Vector3(0f, 0f, -50f);
        var hiddenMesh = GameObject.CreatePrimitive(PrimitiveType.Cube);
        hiddenMesh.transform.SetParent(hiddenRig.transform, false);
        hiddenMesh.GetComponent<Renderer>().sharedMaterial = cubeMat;
        _hiddenBone = new GameObject("Bone").transform;
        _hiddenBone.SetParent(hiddenRig.transform, false);
        var hiddenAnim = hiddenRig.AddComponent<Animator>();
        hiddenAnim.cullingMode = AnimatorCullingMode.CullUpdateTransforms;
        _hiddenGraph = PlayableGraph.Create("HiddenBoneAnimation");
        AnimationPlayableOutput.Create(_hiddenGraph, "HiddenBone", hiddenAnim)
            .SetSourcePlayable(AnimationClipPlayable.Create(_hiddenGraph, culledClip));
        _hiddenGraph.Play();

        // Visibility-culled ParticleSystem (PauseAndCatchup) in view + out-of-view control.
        var psInGo = new GameObject("PsInView");
        psInGo.transform.position = new Vector3(0f, 0.5f, 0f);
        _psIn = psInGo.AddComponent<ParticleSystem>();
        _psIn.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        _psIn.useAutoRandomSeed = false;
        _psIn.randomSeed = 1234u;
        var psInMain = _psIn.main;
        psInMain.cullingMode = ParticleSystemCullingMode.PauseAndCatchup;
        psInMain.startSpeed = 0f;
        var psInEm = _psIn.emission;
        psInEm.rateOverTime = 60f;
        psInGo.GetComponent<ParticleSystemRenderer>().sharedMaterial = cubeMat;
        _psIn.Play();

        var psOutGo = new GameObject("PsOutOfView");
        psOutGo.transform.position = new Vector3(0f, 0.5f, -50f);
        _psOut = psOutGo.AddComponent<ParticleSystem>();
        _psOut.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        _psOut.useAutoRandomSeed = false;
        _psOut.randomSeed = 1234u;
        var psOutMain = _psOut.main;
        psOutMain.cullingMode = ParticleSystemCullingMode.PauseAndCatchup;
        psOutMain.startSpeed = 0f;
        var psOutEm = _psOut.emission;
        psOutEm.rateOverTime = 60f;
        psOutGo.GetComponent<ParticleSystemRenderer>().sharedMaterial = cubeMat;
        _psOut.Play();

        // Moving renderer exercising OnBecameVisible -> OnBecameInvisible -> OnBecameVisible.
        _visProbe = GameObject.CreatePrimitive(PrimitiveType.Cube);
        _visProbe.name = "VisProbe";
        _visProbe.transform.position = new Vector3(-2.5f, 0.5f, 0f);
        _visProbe.transform.localScale = new Vector3(0.3f, 0.3f, 0.3f);
        _visRenderer = _visProbe.GetComponent<Renderer>();
        _visRenderer.sharedMaterial = sphereMat;
        _visEvents = _visProbe.AddComponent<SimEvents>();

        // Verify GPU/rendering script objects allocate safely even before lazy GPU init.
        var sh = Shader.Find("Standard");
        _mat = new Material(sh);
        _rt = new RenderTexture(64, 64, 16);
        _rt.Create();
        _tex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
        _tex.SetPixel(0, 0, Color.yellow);
        _tex.Apply(false, makeNoLongerReadable: true);
        _cb = new CommandBuffer { name = "ProbeCB" };
        _cb.SetGlobalFloat("_ProbeVal", 1.25f);
        gpuObjectsSafe = (sh != null && _mat != null && _rt != null && _tex != null && _cb != null);
    }

    void Start()
    {
        StartCoroutine(EndOfFrameCounter());
    }

    IEnumerator EndOfFrameCounter()
    {
        while (true)
        {
            yield return new WaitForEndOfFrame();
            endOfFrameCount++;
        }
    }

    void FixedUpdate()
    {
        fixedUpdateCount++;
    }

    void Update()
    {
        updateCount++;
        _image.color = (updateCount & 1) == 0 ? Color.cyan : Color.yellow;
        _cube.transform.Rotate(0f, 90f * Time.deltaTime, 45f * Time.deltaTime);
        if (updateCount == 20) _visProbe.transform.position = new Vector3(0f, 0f, -50f);
        else if (updateCount == 40) _visProbe.transform.position = new Vector3(-2.5f, 0.5f, 0f);
    }

    void LateUpdate()
    {
        lateUpdateCount++;
        sphereY = _sphere.transform.position.y;
        var cam = Camera.main;
        if (cam != null)
        {
            var sp = cam.WorldToScreenPoint(_cube.transform.position);
            screenX = sp.x;
            screenY = sp.y;
        }
        if (_panelRect != null)
        {
            canvasWidth = _panelRect.rect.width;
            canvasHeight = _panelRect.rect.height;
        }
        if (updateCount == 60)
        {
            _skin.BakeMesh(_baked);
            var point = new Vector2(Screen.width * 0.5f, Screen.height * 0.5f + 90f);
            bool hit = RectTransformUtility.RectangleContainsScreenPoint(_image.rectTransform, point)
                && _image.Raycast(point, null)
                && !RectTransformUtility.RectangleContainsScreenPoint(_image.rectTransform, Vector2.zero);
            Debug.Log(string.Format(
                CultureInfo.InvariantCulture,
                "SIMPROBE_F60 fixed={0} upd={1} late={2} eof={3} t={4:F4} y={5:F5} sx={6:F3} sy={7:F3} cw={8:F1} ch={9:F1} safe={10} " +
                "coll={11} trig={12} anim={13} bone={14:F5} baked={15:F5} samples={16} hit={17} verts={18} " +
                "cbone={19:F5} hbone={20:F5} psin={21} psout={22} vis={23} invis={24} isvis={25}",
                fixedUpdateCount, updateCount, lateUpdateCount, endOfFrameCount,
                Time.time, sphereY, screenX, screenY, canvasWidth, canvasHeight, gpuObjectsSafe,
                _contacts.collisions, _contacts.triggers, _events.animationEvents, _bone.localPosition.y,
                _baked.vertices[0].y, _audio.timeSamples, hit, _image.canvasRenderer.GetMesh().vertexCount,
                _culledBone.localPosition.x, _hiddenBone.localPosition.x, _psIn.particleCount, _psOut.particleCount,
                _visEvents.becameVisible, _visEvents.becameInvisible, _visRenderer.isVisible));
        }
    }

    void OnDestroy()
    {
        if (_graph.IsValid()) _graph.Destroy();
        if (_culledGraph.IsValid()) _culledGraph.Destroy();
        if (_hiddenGraph.IsValid()) _hiddenGraph.Destroy();
        if (_rt != null) _rt.Release();
        if (_cb != null) _cb.Release();
    }
}
""",
        encoding="utf-8",
    )
    (root / "Assets" / "Scripts" / "SimProbe.cs.meta").write_text(
        f"fileFormatVersion: 2\nguid: {script_guid}\nMonoImporter:\n  serializedVersion: 2\n",
        encoding="utf-8",
    )

    scene_yaml = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
--- !u!104 &2
RenderSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 10
  m_AmbientMode: 3
  m_AmbientSkyColor: {{r: 0.35, g: 0.38, b: 0.45, a: 1}}
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  m_Layer: 0
  m_Name: Main Camera
  m_TagString: MainCamera
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0.08715574, y: 0, z: 0, w: 0.9961947}}
  m_LocalPosition: {{x: 0, y: 1.5, z: -8}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!20 &102
Camera:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  serializedVersion: 2
  m_ClearFlags: 2
  m_BackGroundColor: {{r: 0.14, g: 0.18, b: 0.28, a: 1}}
  m_projectionMatrixMode: 1
  m_FOVAxisMode: 0
  field of view: 60
  orthographic: 0
  orthographic size: 5
  near clip plane: 0.3
  far clip plane: 1000
  m_NormalizedViewPortRect:
    serializedVersion: 2
    x: 0
    y: 0
    width: 1
    height: 1
  m_Depth: -1
  m_CullingMask:
    serializedVersion: 2
    m_Bits: 4294967295
  m_RenderingPath: -1
  m_TargetTexture: {{fileID: 0}}
  m_TargetDisplay: 0
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}
  m_Name: 
  m_EditorClassIdentifier: 
"""
    (root / "Assets" / "Scenes" / "Main.unity").write_text(scene_yaml, encoding="utf-8")
    (root / "Assets" / "Scenes" / "Main.unity.meta").write_text(
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nDefaultImporter:\n",
        encoding="utf-8",
    )


def start_mcp_session(
    unbound_bin: Path,
    project: Path,
    project_data: Path,
    render_mode: str,
    *,
    extra_args: list[str] | None = None,
    env_override: dict[str, str] | None = None,
) -> McpStdioClient:
    cmd = [
        str(unbound_bin),
        "--project-data",
        str(project_data),
        "edit",
        "--project",
        str(project),
        "--headless",
        "--mcp-stdio",
        "--size",
        "320x240",
        "--fixed-fps",
        "60",
        "--render-mode",
        render_mode,
        "--no-watch",
        "--no-prewarm",
    ]
    if extra_args:
        cmd.extend(extra_args)
    env = os.environ.copy()
    if env_override:
        env.update(env_override)
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    client = McpStdioClient(proc)
    client.initialize()
    # Wait until EditSession finishes booting and transitions out of 'starting'.
    deadline = time.monotonic() + 60.0
    while time.monotonic() < deadline:
        st = client.call_tool("session_status")
        if st.get("phase") != "starting":
            break
        time.sleep(0.05)
    return client


def parse_kv_line(text: str, marker: str) -> dict[str, str]:
    for line in text.splitlines():
        if marker in line:
            out: dict[str, str] = {}
            for tok in line.split():
                if "=" in tok:
                    k, v = tok.split("=", 1)
                    out[k] = v
            return out
    raise AssertionError(f"{marker} line not found in output:\n{text[-2000:]}")


def create_virtual_clock_fixture_project(root: Path) -> None:
    """Creates a minimal Unity 6000.0.71f1 project probing DateTime/DateTimeOffset vs Stopwatch."""
    (root / "Assets" / "Scenes").mkdir(parents=True)
    (root / "Assets" / "Scripts").mkdir(parents=True)
    (root / "Packages").mkdir(parents=True)
    (root / "ProjectSettings").mkdir(parents=True)

    (root / "ProjectSettings" / "ProjectVersion.txt").write_text(
        "m_EditorVersion: 6000.0.71f1\n", encoding="utf-8"
    )
    (root / "Packages" / "manifest.json").write_text(
        json.dumps({"dependencies": {}}, indent=2),
        encoding="utf-8",
    )
    (root / "ProjectSettings" / "EditorBuildSettings.asset").write_text(
        """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1045 &1
EditorBuildSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Scenes:
  - enabled: 1
    path: Assets/Scenes/Main.unity
    guid: 33333333333333333333333333333333
""",
        encoding="utf-8",
    )
    (root / "ProjectSettings" / "TimeManager.asset").write_text(
        """%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!5 &1
TimeManager:
  m_ObjectHideFlags: 0
  Fixed Timestep: 0.02
  Maximum Allowed Timestep: 0.33333334
  m_TimeScale: 1
  Maximum Particle Timestep: 0.03
""",
        encoding="utf-8",
    )

    script_guid = "44444444444444444444444444444444"
    (root / "Assets" / "Scripts" / "VirtualClockProbe.cs").write_text(
        """using System;
using System.Diagnostics;
using System.Globalization;
using UnityEngine;
using Debug = UnityEngine.Debug;

public class VirtualClockProbe : MonoBehaviour
{
    private int _frame;
    private DateTime _startUtc;
    private Stopwatch _sw;
    private DateTime _ts0StartUtc;
    private float _ts0StartTime;
    private double _ts0UtcDelta = -1.0;
    private float _ts0TimeDelta = -1.0f;
    private GameObject _cube;
    private Material _cubeMat;

    void Awake()
    {
        var lightGo = new GameObject("Sun");
        var light = lightGo.AddComponent<Light>();
        light.type = LightType.Directional;
        light.intensity = 1.2f;
        lightGo.transform.rotation = Quaternion.Euler(40f, -25f, 0f);

        _cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        _cube.name = "ClockCube";
        _cube.transform.position = new Vector3(0f, 0f, 0f);
        _cube.transform.localScale = new Vector3(2.2f, 2.2f, 2.2f);
        _cubeMat = new Material(Shader.Find("Standard"));
        _cubeMat.color = new Color(0.25f, 0.70f, 0.90f, 1f);
        _cube.GetComponent<Renderer>().sharedMaterial = _cubeMat;
    }

    void Update()
    {
        _frame++;
        var utc = DateTime.UtcNow;
        var now = DateTime.Now;
        var today = DateTime.Today;
        var dtoUtc = DateTimeOffset.UtcNow;
        var dtoNow = DateTimeOffset.Now;

        if (_frame == 1)
        {
            _startUtc = utc;
            _sw = Stopwatch.StartNew();
            Debug.Log(string.Format(
                CultureInfo.InvariantCulture,
                "VCLOCK_START utc={0:O} today={1:yyyy-MM-dd} now={2:yyyy-MM-ddTHH:mm:ss.fffffff} dto_utc={3:O} dto_now_utc={4:O}",
                utc, today, now, dtoUtc.UtcDateTime, dtoNow.UtcDateTime));
        }

        // Freeze Time.timeScale = 0 for 60 frames (frames 121..180 = 1.0s @ 60 FPS) to prove
        // VirtualWallClock advances independently of Time.timeScale.
        if (_frame == 121)
        {
            _ts0StartUtc = utc;
            _ts0StartTime = Time.time;
            Time.timeScale = 0f;
        }
        else if (_frame == 181)
        {
            _ts0UtcDelta = (utc - _ts0StartUtc).TotalSeconds;
            _ts0TimeDelta = Time.time - _ts0StartTime;
            Time.timeScale = 1f;
        }

        double elapsedSec = (utc - _startUtc).TotalSeconds;
        _cube.transform.rotation = Quaternion.Euler((float)(elapsedSec * 18.0), (float)(elapsedSec * 36.0), 0f);
        float pulse = (float)(0.2 + 0.7 * Math.Abs(Math.Sin(elapsedSec * 0.5)));
        _cubeMat.color = new Color(pulse, 0.45f, 1.0f - pulse * 0.5f, 1f);

        if (_frame == 601)
        {
            Debug.Log(string.Format(
                CultureInfo.InvariantCulture,
                "VCLOCK_F600 utc={0:O} today={1:yyyy-MM-dd} now={2:yyyy-MM-ddTHH:mm:ss.fffffff} dto_utc={3:O} dto_now_utc={4:O} utc_delta={5:F3} ts0_utc_delta={6:F3} ts0_time_delta={7:F3} sw_ms={8:F2}",
                utc, today, now, dtoUtc.UtcDateTime, dtoNow.UtcDateTime,
                elapsedSec, _ts0UtcDelta, _ts0TimeDelta, _sw.Elapsed.TotalMilliseconds));
        }
    }
}
""",
        encoding="utf-8",
    )
    (root / "Assets" / "Scripts" / "VirtualClockProbe.cs.meta").write_text(
        f"fileFormatVersion: 2\nguid: {script_guid}\nMonoImporter:\n  serializedVersion: 2\n",
        encoding="utf-8",
    )

    scene_yaml = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
--- !u!104 &2
RenderSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 10
  m_AmbientMode: 3
  m_AmbientSkyColor: {{r: 0.35, g: 0.38, b: 0.45, a: 1}}
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 101}}
  - component: {{fileID: 102}}
  - component: {{fileID: 103}}
  m_Layer: 0
  m_Name: Main Camera
  m_TagString: MainCamera
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  serializedVersion: 2
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: -6}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_Children: []
  m_Father: {{fileID: 0}}
--- !u!20 &102
Camera:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  serializedVersion: 2
  m_ClearFlags: 2
  m_BackGroundColor: {{r: 0.12, g: 0.16, b: 0.24, a: 1}}
  m_projectionMatrixMode: 1
  m_FOVAxisMode: 0
  field of view: 60
  near clip plane: 0.3
  far clip plane: 1000
  m_NormalizedViewPortRect:
    serializedVersion: 2
    x: 0
    y: 0
    width: 1
    height: 1
  m_Depth: -1
  m_CullingMask:
    serializedVersion: 2
    m_Bits: 4294967295
  m_RenderingPath: -1
  m_TargetTexture: {{fileID: 0}}
  m_TargetDisplay: 0
--- !u!114 &103
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}
  m_Name: 
  m_EditorClassIdentifier: 
"""
    (root / "Assets" / "Scenes" / "Main.unity").write_text(scene_yaml, encoding="utf-8")
    (root / "Assets" / "Scenes" / "Main.unity.meta").write_text(
        "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nDefaultImporter:\n",
        encoding="utf-8",
    )


def parse_simprobe_line(entries: list[dict]) -> dict[str, str]:
    for entry in entries:
        msg = entry.get("message", "")
        if "SIMPROBE_F60" in msg:
            out: dict[str, str] = {}
            for tok in msg.split():
                if "=" in tok:
                    k, v = tok.split("=", 1)
                    out[k] = v
            return out
    raise AssertionError(f"SIMPROBE_F60 line not found in console entries: {entries}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--unbound", default=None)
    args = parser.parse_args()
    unbound_bin = resolve_unbound_bin(args.unbound)

    with tempfile.TemporaryDirectory(prefix="unbound-fastsim-e2e-") as td:
        tmp = Path(td)
        project = tmp / "proj"
        project_data = tmp / "pdata"
        create_fixture_project(project)

        print(f"[1/5] Fast-sim throughput & render_mode=none checks ({unbound_bin})...")
        c_none = start_mcp_session(unbound_bin, project, project_data, "none")
        try:
            st = c_none.call_tool("session_status")
            assert st["renderMode"] == "none", st
            assert st["rendererInitialized"] is False, st
            assert st["gpuFramesRendered"] == 0, st

            # Pause before entering Play mode (Unity Editor's Pause+Play semantics) so zero
            # free-running frames execute before deterministic `play_step` calls.
            c_none.call_tool("play_pause")
            enter = c_none.call_tool("play_enter", {"render_mode": "none", "fixed_fps": 60})
            assert enter["render_mode"] == "none"
            assert enter["renderer_initialized"] is False

            # Screenshot in render_mode=none must fail cleanly with render_disabled.
            err = c_none.call_tool("screenshot", {}, expect_error=True)
            assert err.get("code") == "render_disabled", f"Expected render_disabled, got {err}"

            # Step 60 frames first to capture SIMPROBE_F60, then 540 more (total 600 frames = 10.0s).
            s60 = c_none.call_tool("play_step", {"frames": 60})
            assert s60["frames_stepped"] == 60
            assert s60["gpu_frames_rendered"] == 0
            assert s60["new_error_count"] == 0, s60["new_errors"]
            logs_none = c_none.call_tool("console_read", {"search": "SIMPROBE_F60", "limit": 10})
            probe_none = parse_simprobe_line(logs_none["entries"])

            s600 = c_none.call_tool("play_step", {"frames": 600})
            assert s600["frames_stepped"] == 600
            assert abs(s600["simulated_seconds"] - 10.0) < 1e-4
            assert s600["gpu_frames_rendered"] == 0
            assert s600["render_mode"] == "none"
            assert s600["new_error_count"] == 0, s600["new_errors"]
            assert s600["wall_ms"] < 5000.0, f"Expected fast 600-frame batch step, took {s600['wall_ms']:.1f}ms"

            # Verify playmode domain facade action='step' with seconds=2.5 (150 frames @ 60 FPS).
            s_sec = c_none.call_tool("playmode", {"action": "step", "seconds": 2.5})
            assert s_sec["frames_stepped"] == 150
            assert s_sec["gpu_frames_rendered"] == 0
            assert s_sec["isPaused"] is True

            # Verify calling play_step from UNPAUSED Play mode pauses Play mode (preserving
            # EditorApplication.Step() semantics) so subsequent idle time does not drift frames.
            c_none.call_tool("play_resume")
            s_unpaused = c_none.call_tool("play_step", {"frames": 5})
            assert s_unpaused["frames_stepped"] == 5
            assert s_unpaused["isPaused"] is True
            stats_before = c_none.call_tool("runtime_stats")
            unity_frame_after_step = stats_before["frameCount"]
            time.sleep(0.15)
            st_after_wait = c_none.call_tool("session_status")
            stats_after = c_none.call_tool("runtime_stats")
            assert st_after_wait["isPaused"] is True
            assert stats_after["frameCount"] == unity_frame_after_step, (
                f"Expected paused Unity Time.frameCount {unity_frame_after_step} to stay stable, got {stats_after}"
            )

            # Verify force_render=True allows a one-shot lazy screenshot even in render_mode=none.
            shot_forced = c_none.call_tool(
                "screenshot",
                {"source": "game_view", "width": 320, "height": 240, "force_render": True},
            )
            assert shot_forced["render_mode"] == "none"
            assert shot_forced["force_render"] is True
            assert shot_forced["lazy_rendered"] is True
            assert_non_black_png(base64.b64decode(shot_forced["imageBase64"]))
            print(
                f"      render_mode=none: 600 frames in {s600['wall_ms']:.1f} ms "
                f"({s600['effective_fps']:.0f} sim FPS, 0 GPU frames)"
            )
        finally:
            c_none.close()

        print("[2/5] Baseline render_mode=always (60 frames + screenshot)...")
        c_always = start_mcp_session(unbound_bin, project, project_data, "always")
        try:
            st = c_always.call_tool("session_status")
            assert st["renderMode"] == "always"
            assert st["rendererInitialized"] is True
            c_always.call_tool("play_pause")
            c_always.call_tool("play_enter", {"render_mode": "always", "fixed_fps": 60})
            step_a = c_always.call_tool("play_step", {"frames": 60})
            assert step_a["frames_stepped"] == 60
            assert step_a["gpu_frames_rendered"] >= 60, step_a
            assert step_a["new_error_count"] == 0, step_a["new_errors"]
            logs_always = c_always.call_tool("console_read", {"search": "SIMPROBE_F60", "limit": 10})
            probe_always = parse_simprobe_line(logs_always["entries"])

            shot_always = c_always.call_tool("screenshot", {"source": "game_view", "width": 320, "height": 240})
            png_always = base64.b64decode(shot_always["imageBase64"])
            assert_non_black_png(png_always)
            # The changing indicator must actually reach the captured overlay.
            width, _, pixels = decode_png_rgba(png_always)
            center = 4 * (30 * width + width // 2)
            assert pixels[center:center + 3] == bytes((0, 255, 255))
            assert shot_always["lazy_rendered"] is False
            assert shot_always["render_mode"] == "always"
            print(f"      render_mode=always: 60 frames in {step_a['wall_ms']:.1f} ms ({step_a['gpu_frames_rendered']} GPU frames)")
        finally:
            c_always.close()

        print("[3/5] Lazy render_mode=on_demand parity + mid-session switching...")
        c_od = start_mcp_session(unbound_bin, project, project_data, "on-demand")
        try:
            st0 = c_od.call_tool("session_status")
            assert st0["renderMode"] == "on_demand"
            assert st0["rendererInitialized"] is False
            assert st0["gpuFramesRendered"] == 0

            c_od.call_tool("play_pause")
            c_od.call_tool("play_enter", {"render_mode": "on_demand", "fixed_fps": 60})
            step_od = c_od.call_tool("play_step", {"frames": 60})
            assert step_od["frames_stepped"] == 60
            assert step_od["gpu_frames_rendered"] == 0
            assert step_od["new_error_count"] == 0, step_od["new_errors"]

            # Confirm still zero GPU initialization after 60 simulated frames!
            st60 = c_od.call_tool("session_status")
            assert st60["rendererInitialized"] is False
            assert st60["gpuFramesRendered"] == 0

            # 1:1 Semantic equivalence across always, on_demand, and none!
            logs_od = c_od.call_tool("console_read", {"search": "SIMPROBE_F60", "limit": 10})
            probe_od = parse_simprobe_line(logs_od["entries"])
            assert probe_od == probe_always, f"on_demand != always:\n  od={probe_od}\n  al={probe_always}"
            assert probe_none == probe_always, f"none != always:\n  none={probe_none}\n  al={probe_always}"
            assert probe_od["safe"] == "True"
            assert int(probe_od["coll"]) > 0 and int(probe_od["trig"]) > 0, probe_od
            assert int(probe_od["anim"]) == 1, probe_od
            assert float(probe_od["bone"]) > 0.5 and probe_od["bone"] == probe_od["baked"], probe_od
            assert float(probe_od["cbone"]) > 0.5 and float(probe_od["hbone"]) == 0.0, probe_od
            assert int(probe_od["psin"]) > int(probe_od["psout"]) + 20, probe_od
            assert int(probe_od["vis"]) == 2 and int(probe_od["invis"]) == 1 and probe_od["isvis"] == "True", probe_od
            assert 40000 < int(probe_od["samples"]) < 50000, probe_od
            assert probe_od["hit"] == "True" and int(probe_od["verts"]) == 4, probe_od
            assert int(probe_od["fixed"]) > 0
            assert int(probe_od["upd"]) == 60
            assert int(probe_od["late"]) == 60
            assert int(probe_od["eof"]) >= 59
            assert float(probe_od["cw"]) == 320.0 and float(probe_od["ch"]) == 240.0
            print(f"      1:1 semantic parity verified: {probe_od}")

            # Trigger lazy on-demand screenshot at frame 60!
            shot_od = c_od.call_tool("screenshot", {"source": "game_view", "width": 320, "height": 240})
            png_od = base64.b64decode(shot_od["imageBase64"])
            assert_non_black_png(png_od)
            assert shot_od["render_mode"] == "on_demand"
            assert shot_od["lazy_rendered"] is True
            assert shot_od["gpu_lazy_initialized"] is True
            assert shot_od["renderer_backend"] in ("gpu", "software")

            metrics = compare_png_metrics(png_always, png_od)
            print(
                f"      Frame-60 on_demand vs always parity: "
                f"MAE={metrics['mae']:.4f}, median_block32={metrics['median_block32']:.4f}, "
                f"max_block32={metrics['max_block32']:.4f} (backend={shot_od['renderer_backend']})"
            )
            assert metrics["mae"] == metrics["median_block32"] == metrics["max_block32"] == 0, metrics

            # Immediately returns to zero-render fast stepping after screenshot!
            step_after = c_od.call_tool("play_step", {"frames": 600})
            assert step_after["frames_stepped"] == 600
            assert step_after["gpu_frames_rendered"] == 0
            assert step_after["render_mode"] == "on_demand"
            assert step_after["wall_ms"] < 5000.0
            print(
                f"      render_mode=on_demand post-screenshot: 600 frames in {step_after['wall_ms']:.1f} ms "
                f"({step_after['effective_fps']:.0f} sim FPS, 0 GPU frames)"
            )

            # Mid-session switching: on_demand -> always -> on_demand
            sw1 = c_od.call_tool("playmode", {"action": "set_render_mode", "render_mode": "always"})
            assert sw1["render_mode"] == "always"
            assert sw1["renderer_initialized"] is True
            step_al2 = c_od.call_tool("play_step", {"frames": 5})
            assert step_al2["gpu_frames_rendered"] >= 5, step_al2

            sw2 = c_od.call_tool("playmode", {"action": "set_render_mode", "render_mode": "on_demand"})
            assert sw2["render_mode"] == "on_demand"
            step_od2 = c_od.call_tool("play_step", {"frames": 30})
            assert step_od2["gpu_frames_rendered"] == 0
            shot_od2 = c_od.call_tool("screenshot", {"source": "game_view", "width": 320, "height": 240})
            assert shot_od2["lazy_rendered"] is True
            assert shot_od2["gpu_lazy_initialized"] is False
            assert_non_black_png(base64.b64decode(shot_od2["imageBase64"]))
        finally:
            c_od.close()

        print("[4/5] CLI `unbound run` parity, GPU-less resilience, and --software-gpu fallback...")
        run_always_png = tmp / "run_always_f60.png"
        run_od_png = tmp / "run_od_f60.png"
        for mode_args, out_png in (
            (["--headless", "60", "--render-mode", "always", "--screenshot", str(run_always_png)], run_always_png),
            (["--render-mode", "on-demand", "--frames", "60", "--screenshot", str(run_od_png)], run_od_png),
        ):
            r = subprocess.run(
                [
                    str(unbound_bin),
                    "--project-data",
                    str(project_data),
                    "run",
                    "--project",
                    str(project),
                    "--size",
                    "320x240",
                    "--fixed-fps",
                    "60",
                    "--no-watch",
                    *mode_args,
                ],
                capture_output=True,
                text=True,
                timeout=120,
            )
            assert r.returncode == 0, f"unbound run {mode_args} failed:\n{r.stderr}"
            assert out_png.is_file(), f"Missing screenshot {out_png}"
        run_metrics = compare_png_metrics(run_always_png.read_bytes(), run_od_png.read_bytes())
        print(
            f"      CLI `unbound run` frame-60 parity: MAE={run_metrics['mae']:.4f}, "
            f"median_block32={run_metrics['median_block32']:.4f}, max_block32={run_metrics['max_block32']:.4f}"
        )
        assert run_metrics["mae"] == run_metrics["median_block32"] == run_metrics["max_block32"] == 0, run_metrics

        # Explicit `--headless N --render-mode always` without captures must still initialize the
        # offscreen GPU renderer and submit all N GPU frames (unlike legacy `--headless N`).
        info_env = os.environ.copy()
        info_env["RUST_LOG"] = "unbound=info"
        r_always_nocap = subprocess.run(
            [
                str(unbound_bin),
                "--project-data",
                str(project_data),
                "run",
                "--project",
                str(project),
                "--size",
                "320x240",
                "--fixed-fps",
                "60",
                "--no-watch",
                "--headless",
                "10",
                "--render-mode",
                "always",
            ],
            capture_output=True,
            text=True,
            env=info_env,
            timeout=120,
        )
        assert r_always_nocap.returncode == 0, (
            f"explicit --headless 10 --render-mode always failed:\n{r_always_nocap.stderr}"
        )
        nocap_log = r_always_nocap.stdout + "\n" + r_always_nocap.stderr
        assert "render_mode=always, gpu_frames=10" in nocap_log, (
            f"expected 10 GPU frames in explicit headless always mode, got:\n{nocap_log}"
        )

        # GPU-less resilience: --render-mode=none with empty DISPLAY and nonexistent Vulkan ICD.
        no_gpu_env = os.environ.copy()
        no_gpu_env["DISPLAY"] = ""
        no_gpu_env["WAYLAND_DISPLAY"] = ""
        no_gpu_env["VK_ICD_FILENAMES"] = "/nonexistent/icd.json"
        r_nogpu = subprocess.run(
            [
                str(unbound_bin),
                "--project-data",
                str(project_data),
                "run",
                "--project",
                str(project),
                "--render-mode",
                "none",
                "--frames",
                "60",
                "--fixed-fps",
                "60",
                "--no-watch",
            ],
            capture_output=True,
            text=True,
            env=no_gpu_env,
            timeout=120,
        )
        assert r_nogpu.returncode == 0, f"GPU-less --render-mode=none failed:\n{r_nogpu.stderr}"
        assert "SIMPROBE_F60" in r_nogpu.stdout or "SIMPROBE_F60" in r_nogpu.stderr
        print("      GPU-less --render-mode=none passed cleanly with 0 GPU devices.")

        # Software GPU fallback check (Mesa Lavapipe when available on Linux).
        lvp_icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
        if lvp_icd.is_file() or sys.platform == "win32":
            sw_png = tmp / "run_software_f15.png"
            sw_env = os.environ.copy()
            sw_env["DISPLAY"] = ""
            r_sw = subprocess.run(
                [
                    str(unbound_bin),
                    "--project-data",
                    str(project_data),
                    "run",
                    "--project",
                    str(project),
                    "--render-mode",
                    "on-demand",
                    "--software-gpu",
                    "--size",
                    "320x240",
                    "--frames",
                    "15",
                    "--fixed-fps",
                    "60",
                    "--no-watch",
                    "--screenshot",
                    str(sw_png),
                ],
                capture_output=True,
                text=True,
                env=sw_env,
                timeout=180,
            )
            assert r_sw.returncode == 0, f"--software-gpu run failed:\n{r_sw.stderr}"
            assert_non_black_png(sw_png.read_bytes())

            c_sw = start_mcp_session(
                unbound_bin,
                project,
                project_data,
                "on-demand",
                extra_args=["--software-gpu"],
                env_override={"DISPLAY": ""},
            )
            try:
                c_sw.call_tool("play_pause")
                c_sw.call_tool("play_enter", {"render_mode": "on_demand", "fixed_fps": 60})
                c_sw.call_tool("play_step", {"frames": 5})
                shot_sw = c_sw.call_tool("screenshot", {"source": "game_view", "width": 320, "height": 240})
                assert shot_sw["renderer_backend"] == "software", shot_sw
                assert shot_sw["lazy_rendered"] is True
                assert_non_black_png(base64.b64decode(shot_sw["imageBase64"]))
                print("      --software-gpu CPU fallback rendered valid non-black PNG (renderer_backend='software').")
            finally:
                c_sw.close()
        else:
            print("      (Skipping Lavapipe software-GPU test: no software Vulkan ICD found on host)")

        print("[5/5] Opt-in --virtual-wall-clock, midnight rollover, Stopwatch isolation & MCP toggling...")
        vc_project = tmp / "vc_proj"
        vc_pdata = tmp / "vc_pdata"
        create_virtual_clock_fixture_project(vc_project)
        utc_env = os.environ.copy()
        utc_env["TZ"] = "UTC"

        # 5A: CLI --render-mode none --virtual-wall-clock --virtual-clock-start 2026-01-01T23:59:55Z
        t0 = time.monotonic()
        r_vc = subprocess.run(
            [
                str(unbound_bin),
                "--project-data",
                str(vc_pdata),
                "run",
                "--project",
                str(vc_project),
                "--render-mode",
                "none",
                "--frames",
                "601",
                "--fixed-fps",
                "60",
                "--virtual-wall-clock",
                "--virtual-clock-start",
                "2026-01-01T23:59:55Z",
                "--no-watch",
            ],
            capture_output=True,
            text=True,
            env=utc_env,
            timeout=120,
        )
        vc_wall = time.monotonic() - t0
        assert r_vc.returncode == 0, f"virtual-wall-clock run failed:\n{r_vc.stderr}"
        vc_out = r_vc.stdout + "\n" + r_vc.stderr
        vc_start = parse_kv_line(vc_out, "VCLOCK_START")
        vc_end = parse_kv_line(vc_out, "VCLOCK_F600")
        assert vc_start["utc"] == "2026-01-01T23:59:55.0000000Z", vc_start
        assert vc_start["today"] == "2026-01-01", vc_start
        assert vc_end["utc"] == "2026-01-02T00:00:05.0000000Z", vc_end
        assert vc_end["today"] == "2026-01-02", vc_end
        assert vc_end["now"] == "2026-01-02T00:00:05.0000000", vc_end
        assert vc_end["dto_utc"] == "2026-01-02T00:00:05.0000000Z", vc_end
        assert vc_end["dto_now_utc"] == "2026-01-02T00:00:05.0000000Z", vc_end
        assert abs(float(vc_end["utc_delta"]) - 10.0) < 1e-3, vc_end
        assert abs(float(vc_end["ts0_utc_delta"]) - 1.0) < 1e-3, vc_end
        assert abs(float(vc_end["ts0_time_delta"])) < 1e-6, vc_end
        assert float(vc_end["sw_ms"]) < 2000.0, f"Stopwatch must stay on real time, got {vc_end}"
        print(
            f"      CLI --virtual-wall-clock: +10.000s virtual (midnight rollover 2026-01-01 -> 2026-01-02), "
            f"Time.timeScale=0 delta=+1.000s, Stopwatch={vc_end['sw_ms']}ms, total wall={vc_wall:.2f}s"
        )

        # 5B: Same project & shared --project-data WITHOUT --virtual-wall-clock -> real wall clock
        r_real = subprocess.run(
            [
                str(unbound_bin),
                "--project-data",
                str(vc_pdata),
                "run",
                "--project",
                str(vc_project),
                "--render-mode",
                "none",
                "--frames",
                "601",
                "--fixed-fps",
                "60",
                "--no-watch",
            ],
            capture_output=True,
            text=True,
            env=utc_env,
            timeout=120,
        )
        assert r_real.returncode == 0, f"disabled virtual-wall-clock control run failed:\n{r_real.stderr}"
        real_out = r_real.stdout + "\n" + r_real.stderr
        real_start = parse_kv_line(real_out, "VCLOCK_START")
        real_end = parse_kv_line(real_out, "VCLOCK_F600")
        assert real_start["utc"] != "2026-01-01T23:59:55.0000000Z", real_start
        assert float(real_end["utc_delta"]) < 3.0, f"Disabled mode must use real wall clock, got {real_end}"
        print(
            f"      Shared-cache disabled control: real DateTime delta={real_end['utc_delta']}s "
            f"(Stopwatch={real_end['sw_ms']}ms)"
        )

        # 5C: always vs on-demand pixel + state parity with --virtual-wall-clock
        vc_always_png = tmp / "vc_always_f601.png"
        vc_od_png = tmp / "vc_od_f601.png"
        vc_states: list[dict[str, str]] = []
        for mode_args, out_png in (
            (["--headless", "601", "--render-mode", "always", "--screenshot", str(vc_always_png)], vc_always_png),
            (["--render-mode", "on-demand", "--frames", "601", "--screenshot", str(vc_od_png)], vc_od_png),
        ):
            r = subprocess.run(
                [
                    str(unbound_bin),
                    "--project-data",
                    str(vc_pdata),
                    "run",
                    "--project",
                    str(vc_project),
                    "--size",
                    "320x240",
                    "--fixed-fps",
                    "60",
                    "--virtual-wall-clock",
                    "--virtual-clock-start",
                    "2026-01-01T23:59:55Z",
                    "--no-watch",
                    *mode_args,
                ],
                capture_output=True,
                text=True,
                env=utc_env,
                timeout=120,
            )
            assert r.returncode == 0, f"virtual-wall-clock {mode_args} failed:\n{r.stderr}"
            st_line = parse_kv_line(r.stdout + "\n" + r.stderr, "VCLOCK_F600")
            st_line.pop("sw_ms", None)
            vc_states.append(st_line)
        assert vc_states[0] == vc_states[1], f"always vs on-demand state mismatch: {vc_states}"
        vc_metrics = compare_png_metrics(vc_always_png.read_bytes(), vc_od_png.read_bytes())
        assert vc_metrics["mae"] <= 1.0 and vc_metrics["max_block32"] <= 3.0, vc_metrics
        print(
            f"      Virtual-clock always vs on-demand parity: MAE={vc_metrics['mae']:.4f}, "
            f"max_block32={vc_metrics['max_block32']:.4f}"
        )

        # 5D: MCP live toggling via playmode(action='enter') & playmode(action='set_render_mode')
        c_vc = start_mcp_session(
            unbound_bin,
            vc_project,
            vc_pdata,
            "on-demand",
            env_override={"TZ": "UTC"},
        )
        try:
            st0 = c_vc.call_tool("session_status")
            assert st0["virtualWallClock"] is False, st0
            assert st0.get("virtualClockUtc") is None, st0

            c_vc.call_tool("play_pause")
            ent = c_vc.call_tool(
                "playmode",
                {
                    "action": "enter",
                    "render_mode": "on_demand",
                    "fixed_fps": 60,
                    "virtual_wall_clock": True,
                    "virtual_clock_start": "2026-01-01T23:59:55Z",
                },
            )
            assert ent["virtual_wall_clock"] is True, ent
            assert ent["virtual_clock_start"] == "2026-01-01T23:59:55Z", ent

            step_res = c_vc.call_tool("play_step", {"frames": 601})
            assert step_res["frames_stepped"] == 601
            assert step_res["gpu_frames_rendered"] == 0
            assert step_res["virtual_wall_clock"] is True
            assert str(step_res["virtual_clock_utc"]).startswith("2026-01-02T00:00:05"), step_res

            logs_vc = c_vc.call_tool("console_read", {"search": "VCLOCK_F600", "limit": 10})
            mcp_end = parse_kv_line("\n".join(e.get("message", "") for e in logs_vc["entries"]), "VCLOCK_F600")
            assert mcp_end["utc"] == "2026-01-02T00:00:05.0000000Z", mcp_end
            assert mcp_end["today"] == "2026-01-02", mcp_end
            assert float(mcp_end["sw_ms"]) < 2000.0, mcp_end

            # Verify screenshot parity against CLI always screenshot!
            shot_mcp = c_vc.call_tool("screenshot", {"source": "game_view", "width": 320, "height": 240})
            mcp_metrics = compare_png_metrics(vc_always_png.read_bytes(), base64.b64decode(shot_mcp["imageBase64"]))
            assert mcp_metrics["mae"] <= 1.0 and mcp_metrics["max_block32"] <= 3.0, mcp_metrics

            # Disable mid-session, then verify atomic validation: an invalid virtual_clock_start
            # alongside render_mode='always' must fail without mutating render_mode or fixed_fps.
            off = c_vc.call_tool("playmode", {"action": "set_render_mode", "virtual_wall_clock": False})
            assert off["virtual_wall_clock"] is False
            assert off.get("virtual_clock_utc") is None

            bad = c_vc.call_tool(
                "playmode",
                {
                    "action": "set_render_mode",
                    "render_mode": "always",
                    "fixed_fps": 120,
                    "virtual_clock_start": "2026-01-01T00:00:00Z",
                },
                expect_error=True,
            )
            assert bad.get("code") == "invalid_argument", bad
            st_after_bad = c_vc.call_tool("session_status")
            assert st_after_bad["renderMode"] == "on_demand", st_after_bad
            assert st_after_bad["fixedFps"] == 60.0, st_after_bad
            assert st_after_bad["virtualWallClock"] is False, st_after_bad

            dyn = c_vc.call_tool(
                "playmode",
                {"action": "set_render_mode", "virtual_wall_clock": True, "virtual_clock_start": None},
            )
            assert dyn["virtual_wall_clock"] is True
            assert dyn.get("virtual_clock_start") is None
            assert dyn.get("virtual_clock_utc") is not None
            assert not str(dyn["virtual_clock_utc"]).startswith("2026-01-02T"), dyn
            print(
                f"      MCP live virtual wall clock verified (utc={step_res['virtual_clock_utc']}, "
                f"screenshot MAE={mcp_metrics['mae']:.4f})"
            )
        finally:
            c_vc.close()

    print("ALL FAST-SIM / ON-DEMAND RENDER & VIRTUAL WALL CLOCK E2E CHECKS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
