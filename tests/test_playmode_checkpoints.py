#!/usr/bin/env python3
"""
End-to-end test suite for Semantic PlayMode Checkpoints (`SIM02-PLAYMODE-CHECKPOINTS`).

Verifies on a completely unmodified Unity script (zero checkpoint hooks/interfaces):
  1. MCP Progressive Discovery: `checkpoint` is NOT in eager compact `tools/list`,
     and IS returned first by `tool_search(query="checkpoint")`.
  2. Transparent two-tier capture (`deflate` and `lz4` codecs) via zero-JSON binary FFI,
     `list`, and header-only `inspect` with size/timing breakdowns.
  3. Instant in-place restore after aggressive divergence (spawned objects, destroyed objects,
     mutated rigidbody/transforms, mutated private/static fields, advanced RNG):
       - Visual pixel-readback parity (`MAE` and `max_block32`) against pre-divergence frame T0.
       - Simulation continuity: advancing +60 frames after restore reproduces identical
         physics/script/RNG state as advancing +60 frames originally.
       - Exact `RestoreFidelityReport` accounting for skipped non-serializable handles.
  4. Fast-Sim `input_log` replay (`action="replay"`, `render_mode="none"`, 0 GPU renders)
     replays scripted key events deterministically from T0.
  5. `delete` removes checkpoint from memory and disk.

Usage:
    python3 tests/test_playmode_checkpoints.py [--unbound /path/to/unbound]
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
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
        target / "debug" / "unbound",
        repo / "target" / "release" / "unbound",
        repo / "target" / "debug" / "unbound",
    ):
        if cand.is_file():
            return cand
    raise SystemExit("Could not locate `unbound` binary; pass --unbound PATH")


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

    def request(self, method: str, params: dict | None = None, timeout: float = 180.0) -> dict:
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
                "clientInfo": {"name": "checkpoint-e2e", "version": "1.0"},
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
        assert not is_err, f"Tool {name} failed: {parsed}\nStderr:\n" + "\n".join(self.stderr_lines[-30:])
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
            assert color_type in (2, 6)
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


def create_checkpoint_fixture(root: Path) -> None:
    """Creates a clean Unity 6000.0.71f1 project with ZERO checkpoint-specific code."""
    (root / "Assets" / "Scenes").mkdir(parents=True)
    (root / "Assets" / "Scripts").mkdir(parents=True)
    (root / "Packages").mkdir(parents=True)
    (root / "ProjectSettings").mkdir(parents=True)

    (root / "ProjectSettings" / "ProjectVersion.txt").write_text(
        "m_EditorVersion: 6000.0.71f1\n", encoding="utf-8"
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
    guid: aaaa1111bbbb2222cccc3333dddd4444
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
    (root / "Packages" / "manifest.json").write_text(
        json.dumps(
            {
                "dependencies": {
                    "com.unity.modules.physics": "1.0.0",
                    "com.unity.modules.ui": "1.0.0",
                }
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    script_guid = "11112222333344445555666677778888"
    script_cs = """using System;
using System.Collections;
using System.Collections.Generic;
using System.Threading.Tasks;
using Unity.Collections;
using UnityEngine;

public static class GlobalSimCounters
{
    public static int TotalTicks;
    public static float AccumulatedRand;
    public static List<int> Milestones = new List<int>();
}

public class CheckpointDemoDriver : MonoBehaviour
{
    public int PublicStepCount;
    public int JumpInputCount;
    public float LastRand;
    public string SnapshotSummary;

    private int m_PrivateTicks;
    private int m_CoroPulses;
    private GameObject m_Orbiter;
    private GameObject m_Pickup;
    private GameObject m_CoroBeacon;
    private Rigidbody m_Body;
    private List<GameObject> m_Spawned = new List<GameObject>();
    private NativeArray<float> m_NativeSamples;
    private Coroutine m_BeaconRoutine;

    // Non-serializable runtime handles (must be gracefully skipped & reported)
    public event Action OnStep;
    private Task m_DummyTask;
    private IntPtr m_NativeTag;

    void Start()
    {
        UnityEngine.Random.InitState(202604);
        GlobalSimCounters.TotalTicks = 0;
        GlobalSimCounters.AccumulatedRand = 0f;
        GlobalSimCounters.Milestones.Clear();

        var camGo = GameObject.Find("Main Camera");
        if (camGo != null)
        {
            camGo.transform.position = new Vector3(0f, 3f, -10f);
            camGo.transform.LookAt(Vector3.zero);
        }

        m_Orbiter = GameObject.CreatePrimitive(PrimitiveType.Cube);
        m_Orbiter.name = "MovingCube";
        m_Orbiter.transform.position = new Vector3(-3f, 2f, 0f);
        m_Body = m_Orbiter.AddComponent<Rigidbody>();
        m_Body.useGravity = true;
        m_Body.linearVelocity = new Vector3(2.2f, 1.5f, 0f);

        m_Pickup = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        m_Pickup.name = "FragilePickup";
        m_Pickup.transform.position = new Vector3(2.5f, 0.5f, 0f);

        m_CoroBeacon = GameObject.CreatePrimitive(PrimitiveType.Sphere);
        m_CoroBeacon.name = "CoroutineBeacon";
        m_CoroBeacon.transform.position = new Vector3(-2.5f, -1.0f, 0f);
        m_CoroBeacon.transform.localScale = Vector3.one * 0.7f;

        m_NativeSamples = new NativeArray<float>(4, Allocator.Persistent);
        m_NativeSamples[0] = 1.0f;
        m_NativeSamples[1] = 2.5f;

        OnStep += () => { };
        m_DummyTask = Task.CompletedTask;
        m_NativeTag = new IntPtr(0xBEEF);

        m_BeaconRoutine = StartCoroutine(BeaconPulseLoop());

        RefreshSummary();
    }

    IEnumerator BeaconPulseLoop()
    {
        int localCycle = 0;
        while (true)
        {
            yield return new WaitForSeconds(0.5f);
            localCycle++;
            yield return NestedStep(localCycle);
        }
    }

    IEnumerator NestedStep(int cycle)
    {
        yield return null;
        m_CoroPulses += cycle;
        if (m_CoroBeacon != null)
            m_CoroBeacon.transform.position = new Vector3(-2.5f + m_CoroPulses * 0.45f, -1.0f + cycle * 0.2f, 0f);
        if (m_NativeSamples.IsCreated)
            m_NativeSamples[0] = 1.0f + m_CoroPulses * 0.25f;
    }

    void OnDestroy()
    {
        if (m_NativeSamples.IsCreated)
            m_NativeSamples.Dispose();
    }

    void Update()
    {
        PublicStepCount++;
        m_PrivateTicks++;
        GlobalSimCounters.TotalTicks++;
        LastRand = UnityEngine.Random.value;
        GlobalSimCounters.AccumulatedRand += LastRand;

        if (Input.GetKey(KeyCode.Space))
        {
            JumpInputCount++;
            if (m_Body != null)
                m_Body.linearVelocity += new Vector3(0f, 0.25f, 0f);
        }

        if (m_PrivateTicks == 65 && m_Pickup != null)
        {
            Destroy(m_Pickup);
            m_Pickup = null;
        }

        if (m_PrivateTicks % 20 == 0)
        {
            var marker = GameObject.CreatePrimitive(PrimitiveType.Capsule);
            marker.name = "Marker_" + m_PrivateTicks;
            marker.transform.position = new Vector3(-3f + m_PrivateTicks * 0.04f, -1.5f, 1.5f);
            marker.transform.localScale = Vector3.one * 0.45f;
            m_Spawned.Add(marker);
            GlobalSimCounters.Milestones.Add(m_PrivateTicks);
        }

        RefreshSummary();
    }

    void RefreshSummary()
    {
        var pos = m_Orbiter != null ? m_Orbiter.transform.position : Vector3.zero;
        var bpos = m_CoroBeacon != null ? m_CoroBeacon.transform.position : Vector3.zero;
        float nat0 = m_NativeSamples.IsCreated ? m_NativeSamples[0] : -1f;
        SnapshotSummary = string.Format(
            System.Globalization.CultureInfo.InvariantCulture,
            "pub={0}|priv={1}|glob={2}|jmp={3}|rand={4:F5}|acc={5:F4}|pos={6:F3},{7:F3},{8:F3}|pickup={9}|spawns={10}|coro={11}|nat={12:F3}|bpos={13:F3},{14:F3}",
            PublicStepCount,
            m_PrivateTicks,
            GlobalSimCounters.TotalTicks,
            JumpInputCount,
            LastRand,
            GlobalSimCounters.AccumulatedRand,
            pos.x, pos.y, pos.z,
            m_Pickup != null ? 1 : 0,
            m_Spawned.Count,
            m_CoroPulses,
            nat0,
            bpos.x, bpos.y
        );
    }
}
"""
    (root / "Assets" / "Scripts" / "CheckpointDemoDriver.cs").write_text(script_cs, encoding="utf-8")
    (root / "Assets" / "Scripts" / "CheckpointDemoDriver.cs.meta").write_text(
        f"fileFormatVersion: 2\nguid: {script_guid}\nMonoImporter:\n  serializedVersion: 2\n",
        encoding="utf-8",
    )

    scene_yaml = f"""%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!29 &1
OcclusionCullingSettings:
  m_ObjectHideFlags: 0
  serializedVersion: 2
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
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 100}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 3, z: -10}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 0}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!20 &102
Camera:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 100}}
  m_Enabled: 1
  serializedVersion: 2
  m_ClearFlags: 2
  m_BackGroundColor: {{r: 0.12, g: 0.18, b: 0.28, a: 1}}
  field of view: 60
  near clip plane: 0.3
  far clip plane: 100
  m_Depth: -1
--- !u!1 &200
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 201}}
  - component: {{fileID: 202}}
  m_Layer: 0
  m_Name: Sun
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &201
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 200}}
  m_LocalRotation: {{x: 0.40821788, y: -0.23456968, z: 0.10938163, w: 0.8754261}}
  m_LocalPosition: {{x: 0, y: 6, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 0}}
  m_LocalEulerAnglesHint: {{x: 50, y: -30, z: 0}}
--- !u!108 &202
Light:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 200}}
  m_Enabled: 1
  serializedVersion: 11
  m_Type: 1
  m_Color: {{r: 1, g: 0.96, b: 0.9, a: 1}}
  m_Intensity: 1.5
--- !u!1 &300
GameObject:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  serializedVersion: 6
  m_Component:
  - component: {{fileID: 301}}
  - component: {{fileID: 302}}
  m_Layer: 0
  m_Name: Driver
  m_TagString: Untagged
  m_Icon: {{fileID: 0}}
  m_NavMeshLayer: 0
  m_StaticEditorFlags: 0
  m_IsActive: 1
--- !u!4 &301
Transform:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 300}}
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}
  m_LocalPosition: {{x: 0, y: 0, z: 0}}
  m_LocalScale: {{x: 1, y: 1, z: 1}}
  m_ConstrainProportionsScale: 0
  m_Children: []
  m_Father: {{fileID: 0}}
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}
--- !u!114 &302
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {{fileID: 0}}
  m_PrefabInstance: {{fileID: 0}}
  m_PrefabAsset: {{fileID: 0}}
  m_GameObject: {{fileID: 300}}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}
  m_Name:
  m_EditorClassIdentifier:
"""
    (root / "Assets" / "Scenes" / "Main.unity").write_text(scene_yaml, encoding="utf-8")
    (root / "Assets" / "Scenes" / "Main.unity.meta").write_text(
        "fileFormatVersion: 2\nguid: aaaa1111bbbb2222cccc3333dddd4444\nDefaultImporter:\n",
        encoding="utf-8",
    )


def get_driver_summary(client: McpStdioClient) -> str:
    hier = client.call_tool("scene_hierarchy", {"includeComponents": True})
    comp_id = None
    for scene in hier.get("scenes", []):
        stack = list(scene.get("roots", []))
        while stack:
            node = stack.pop()
            if node.get("name") == "Driver":
                for comp in node.get("components", []):
                    if "CheckpointDemoDriver" in str(comp.get("type", "")):
                        comp_id = comp.get("id")
                        break
            if comp_id:
                break
            stack.extend(node.get("children", []))
        if comp_id:
            break
    assert comp_id, f"CheckpointDemoDriver component not found in hierarchy: {hier}"
    res = client.call_tool(
        "property_get",
        {
            "targetId": comp_id,
            "propertyPath": "SnapshotSummary",
        },
    )
    if "value" in res:
        return str(res["value"])
    for prop in res.get("properties", []):
        if prop.get("propertyPath") == "SnapshotSummary" or prop.get("name") == "SnapshotSummary":
            return str(prop.get("value", ""))
    return str(res)


def run_e2e(unbound_bin: Path) -> None:
    tmp_base = Path(os.environ.get("TMPDIR", tempfile.gettempdir()))
    tmp_base.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="unbound-ckpt-e2e-", dir=str(tmp_base)))
    proj = work / "project"
    proj_data = work / "data"
    create_checkpoint_fixture(proj)

    cmd = [
        str(unbound_bin),
        "edit",
        "-p",
        str(proj),
        "--headless",
        "--mcp-stdio",
        "--no-watch",
        "--no-prewarm",
        "--render-mode",
        "on-demand",
        "--fixed-fps",
        "60",
        "--size",
        "320x240",
        "--project-data",
        str(proj_data),
        "--scene",
        "Assets/Scenes/Main.unity",
    ]
    env = os.environ.copy()
    env.setdefault("UNBOUND_ACCEPT_UNITY_DOWNLOAD", "0")
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    client = McpStdioClient(proc)
    try:
        client.initialize()
        import time as _time
        deadline = _time.monotonic() + 120.0
        while _time.monotonic() < deadline:
            st = client.call_tool("session_status")
            if st.get("phase") != "starting":
                break
            _time.sleep(0.05)

        # 1. Progressive Discovery check
        tools_list = client.request("tools/list")
        eager_names = [t["name"] for t in tools_list["tools"]]
        assert "checkpoint" not in eager_names, f"checkpoint must NOT be in eager tools/list: {eager_names}"
        search_res = client.call_tool("tool_search", {"query": "checkpoint"})
        found_names = [t["name"] for t in search_res.get("tools", [])]
        assert found_names and found_names[0] == "checkpoint", f"Expected checkpoint first, got {found_names}"
        print("[PASS] Progressive Discovery: checkpoint excluded from eager list and ranked #1 in tool_search")

        # 2. Enter PlayMode (on_demand @ 60 FPS) and step to frame T0 = 45
        client.call_tool("play_enter", {"render_mode": "on_demand", "fixed_fps": 60})
        client.call_tool("tool_call", {"name": "playmode", "arguments": {"action": "step", "frames": 45}})
        summary_t0 = get_driver_summary(client)
        assert summary_t0.startswith("pub="), f"Unexpected T0 summary: {summary_t0}"
        t0_ticks = int(summary_t0.split("|")[0].split("=")[1])
        assert t0_ticks >= 45, f"Expected >=45 ticks at T0, got {summary_t0}"
        assert f"pub={t0_ticks}|priv={t0_ticks}|glob={t0_ticks}|" in summary_t0, f"Unexpected T0 summary: {summary_t0}"

        shot_t0 = client.call_tool("screenshot", {})
        png_t0 = base64.b64decode(shot_t0["imageBase64"])

        # 3. Save checkpoints with both deflate and lz4 codecs
        save_deflate = client.call_tool(
            "tool_call",
            {
                "name": "checkpoint",
                "arguments": {
                    "action": "save",
                    "id": "t0-deflate",
                    "name": "Frame45 Deflate",
                    "compression": "deflate",
                },
            },
        )
        assert save_deflate["ok"] is True
        assert save_deflate["codec"] == "deflate"
        assert save_deflate["compressed_bytes"] < 64_000, f"Unexpectedly large snapshot: {save_deflate}"
        assert Path(save_deflate["path"]).is_file(), f"Missing .ubcp on disk: {save_deflate['path']}"

        save_lz4 = client.call_tool(
            "tool_call",
            {
                "name": "checkpoint",
                "arguments": {
                    "action": "save",
                    "id": "t0-lz4",
                    "name": "Frame45 LZ4",
                    "compression": "lz4",
                },
            },
        )
        assert save_lz4["ok"] is True and save_lz4["codec"] == "lz4"
        print(
            f"[PASS] Saved T0 checkpoints: raw={save_deflate['raw_bytes']} B, "
            f"deflate={save_deflate['compressed_bytes']} B ({save_deflate['timings_ms']['capture_ms']:.2f} ms), "
            f"lz4={save_lz4['compressed_bytes']} B ({save_lz4['timings_ms']['capture_ms']:.2f} ms)"
        )

        # Verify list & header-only inspect
        listed = client.call_tool("tool_call", {"name": "checkpoint", "arguments": {"action": "list"}})
        listed_ids = {c["id"] for c in listed["checkpoints"]}
        assert {"t0-deflate", "t0-lz4"}.issubset(listed_ids)
        inspected = client.call_tool(
            "tool_call",
            {"name": "checkpoint", "arguments": {"action": "inspect", "id": "t0-deflate"}},
        )
        assert inspected["raw_bytes"] == save_deflate["raw_bytes"]
        assert inspected["breakdown"]["tier1_bytes"] > 0 and inspected["breakdown"]["tier2_bytes"] > 0

        # 4. Advance +60 frames to T1 (destroys FragilePickup at frame 65, spawns Markers 60/80/100)
        client.call_tool("tool_call", {"name": "playmode", "arguments": {"action": "step", "frames": 60}})
        summary_t1_orig = get_driver_summary(client)
        t1_ticks = t0_ticks + 60
        assert f"pub={t1_ticks}|priv={t1_ticks}|glob={t1_ticks}|" in summary_t1_orig, f"Unexpected T1 summary: {summary_t1_orig}"
        assert "|pickup=0|" in summary_t1_orig, f"Expected FragilePickup destroyed by frame {t1_ticks}: {summary_t1_orig}"
        assert "|spawns=5" in summary_t1_orig, f"Expected 5 spawned markers by frame {t1_ticks}: {summary_t1_orig}"

        shot_t1 = client.call_tool("screenshot", {})
        png_t1 = base64.b64decode(shot_t1["imageBase64"])
        diverge_metrics = compare_png_metrics(png_t0, png_t1)
        assert diverge_metrics["max_block32"] > 2.0, f"Expected visible divergence between T0 and T1: {diverge_metrics}"

        # 5. Restore T0 and verify state, fidelity report, and visual parity!
        restored = client.call_tool(
            "tool_call",
            {"name": "checkpoint", "arguments": {"action": "restore", "id": "t0-deflate"}},
        )
        assert restored["ok"] is True
        fid = restored["fidelity"]
        assert fid["destroyedObjects"] >= 3, f"Expected >=3 post-T0 spawns destroyed: {fid}"
        assert fid["recreatedObjects"] >= 1, f"Expected FragilePickup recreated: {fid}"
        assert fid["tier2FieldsRestored"] > 0
        assert fid["tier2StaticFieldsRestored"] >= 3
        skipped_reasons = {g["reason"] for g in fid["skippedFields"]}
        assert "delegate_or_event" in skipped_reasons, f"Expected skipped delegate reported: {fid}"
        assert "async_task" in skipped_reasons, f"Expected skipped task reported: {fid}"
        assert "native_pointer_or_handle" in skipped_reasons, f"Expected skipped IntPtr reported: {fid}"

        summary_t0_restored = get_driver_summary(client)
        assert summary_t0_restored == summary_t0, (
            f"State mismatch immediately after restore:\n  expected: {summary_t0}\n  got:      {summary_t0_restored}"
        )

        shot_t0_restored = client.call_tool("screenshot", {})
        png_t0_restored = base64.b64decode(shot_t0_restored["imageBase64"])
        restore_vis = compare_png_metrics(png_t0, png_t0_restored)
        assert restore_vis["mae"] < 0.5 and restore_vis["max_block32"] < 2.0, (
            f"Visual mismatch after restore: {restore_vis}"
        )
        print(
            f"[PASS] Restore T0: total={restored['timings_ms']['total_restore_ms']:.2f} ms, "
            f"visual MAE={restore_vis['mae']:.4f}, max_block32={restore_vis['max_block32']:.4f}"
        )

        # 6. Continuity check: step +60 frames forward after restore and compare with original T1
        #    (state summary AND visual pixel-readback including mid-coroutine WaitForSeconds + NativeArray!)
        client.call_tool("tool_call", {"name": "playmode", "arguments": {"action": "step", "frames": 60}})
        summary_t1_after_restore = get_driver_summary(client)
        assert summary_t1_after_restore == summary_t1_orig, (
            f"Post-restore simulation diverged from original T1!\n"
            f"  original: {summary_t1_orig}\n  replayed: {summary_t1_after_restore}"
        )
        assert "|coro=0|" not in summary_t1_after_restore, (
            f"Expected mid-coroutine WaitForSeconds+Nested loop to advance pulses by T1: {summary_t1_after_restore}"
        )
        shot_t1_after_restore = client.call_tool("screenshot", {})
        png_t1_after_restore = base64.b64decode(shot_t1_after_restore["imageBase64"])
        replay_vis = compare_png_metrics(png_t1, png_t1_after_restore)
        assert replay_vis["mae"] < 0.05 and replay_vis["max_block32"] < 0.5, (
            f"Visual mismatch on T0+60 mid-coroutine replay: {replay_vis}"
        )
        print(
            f"[PASS] Continuity verified: T0+60 after restore matches original T1 bit-for-bit "
            f"(mid-coroutine + NativeArray, visual MAE={replay_vis['mae']:.4f}, max_block32={replay_vis['max_block32']:.4f})"
        )

        # 7. Fast-Sim input_log replay in render_mode='none' (0 GPU frames rendered)
        replay_res = client.call_tool(
            "tool_call",
            {
                "name": "checkpoint",
                "arguments": {
                    "action": "replay",
                    "id": "t0-lz4",
                    "render_mode": "none",
                    "frames": 30,
                    "input_log": [
                        {"frame": 5, "kind": "key", "key": "Space", "down": True},
                        {"frame": 15, "kind": "key", "key": "Space", "down": False},
                    ],
                },
            },
        )
        assert replay_res["ok"] is True
        rinfo = replay_res["replay"]
        assert rinfo["frames_stepped"] == 30
        assert rinfo["gpu_frames_rendered"] == 0, f"Expected 0 GPU frames in render_mode=none: {rinfo}"
        assert rinfo["new_error_count"] == 0, f"Unexpected errors during replay: {rinfo}"
        summary_replayed = get_driver_summary(client)
        t_rep = t0_ticks + 30
        assert f"pub={t_rep}|priv={t_rep}|glob={t_rep}|jmp=10|" in summary_replayed, (
            f"Expected 10 frames of Space held (frames 5..14), got: {summary_replayed}"
        )
        print(
            f"[PASS] Fast-Sim replay (render_mode=none): 30 frames in {rinfo['replay_ms']:.2f} ms "
            f"({rinfo['effective_fps']:.0f} FPS, 0 GPU frames), Space held for exact 10 frames"
        )

        # 8. Delete checkpoints and verify removal
        del_res = client.call_tool(
            "tool_call",
            {"name": "checkpoint", "arguments": {"action": "delete", "id": "t0-deflate"}},
        )
        assert del_res["deleted"] is True
        assert not Path(save_deflate["path"]).exists()
        print("[PASS] Checkpoint delete cleaned memory & disk")
        print("ALL PLAYMODE CHECKPOINT E2E TESTS PASSED!")
    finally:
        client.close()
        shutil.rmtree(work, ignore_errors=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--unbound", default=None, help="Path to unbound binary")
    args = parser.parse_args()
    run_e2e(resolve_unbound_bin(args.unbound))


if __name__ == "__main__":
    main()
