#if UNITY_EDITOR
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.VFX;

/// <summary>
/// Measures cloning (<see cref="UnityEngine.Object.Instantiate"/>) of GameObjects carrying
/// <see cref="VisualEffect"/> and <see cref="VFXRenderer"/>: both serialized renderer properties
/// (sorting layer, sorting order, renderer priority, rendering layer mask, probes, probeAnchor
/// remapping, enabled state) and 2D URP rendering order relative to an occluder sprite.
/// </summary>
public sealed class CloneProbe : MonoBehaviour
{
    const int ObjectsSortingLayerId = 1471039481;
    const int k_Renderer2D = 2;
    const int k_LastFrame = 18;

    sealed class Stage
    {
        public string Key;
        public Vector3 Origin;
        public Camera Camera;
        public VisualEffect Effect;
        public int[] Frames;
    }

    readonly List<Stage> m_Stages = new List<Stage>();
    readonly StringBuilder m_Out = new StringBuilder();
    Texture2D m_Shot;
    Sprite m_OccluderSprite;
    int m_Frame;
    bool m_Done;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        var go = new GameObject("CloneProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<CloneProbe>();
    }

    void Start()
    {
        Time.captureFramerate = 30;
        VFXManager.fixedTimeStep = 1f / 30f;
        VFXManager.maxDeltaTime = 0.05f;
        Application.runInBackground = true;

        var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
        var px = new Color[16];
        for (int i = 0; i < px.Length; i++) px[i] = new Color(0.15f, 0.25f, 0.65f, 1f);
        tex.SetPixels(px);
        tex.Apply();
        m_OccluderSprite = Sprite.Create(tex, new Rect(0f, 0f, 4f, 4f), new Vector2(0.5f, 0.5f), 1f);

        var pooledPrefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/PooledBurst.prefab");
        var disabledPrefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/DisabledBurst.prefab");
        var vfxAsset = AssetDatabase.LoadAssetAtPath<VisualEffectAsset>("Assets/Graphs/SpriteBurst.vfx");

        // 1. Pooled prefab instantiated active, stopped, then moved and played in front of a 2D occluder.
        var activeInst = Instantiate(pooledPrefab);
        var activeVfx = activeInst.GetComponent<VisualEffect>();
        var activeRen = activeInst.GetComponent<VFXRenderer>();
        activeVfx.Stop();
        RecordRenderer("clone/prefab_active", activeVfx, activeRen, pooledPrefab.transform.Find("Anchor"), activeInst.transform.Find("Anchor"));

        var stageFront = MakeStage("prefab_front", 0, activeVfx, 8);
        AddOccluder(stageFront, ObjectsSortingLayerId, 0);
        activeInst.transform.position = stageFront.Origin;
        activeVfx.Play();

        // 2. Control: same prefab clone, explicitly reset to Default sorting layer / order 0 (behind the Objects occluder).
        var controlInst = Instantiate(pooledPrefab);
        var controlVfx = controlInst.GetComponent<VisualEffect>();
        var controlRen = controlInst.GetComponent<VFXRenderer>();
        controlVfx.Stop();
        controlRen.sortingLayerID = 0;
        controlRen.sortingOrder = 0;
        RecordRenderer("clone/control_behind", controlVfx, controlRen, pooledPrefab.transform.Find("Anchor"), controlInst.transform.Find("Anchor"));

        var stageBehind = MakeStage("control_behind", 1, controlVfx, 8);
        AddOccluder(stageBehind, ObjectsSortingLayerId, 0);
        controlInst.transform.position = stageBehind.Origin;
        controlVfx.Play();

        // 3. Inactive clone: instantiated under an inactive parent so OnEnable has not run yet.
        var inactiveHolder = new GameObject("InactiveHolder");
        inactiveHolder.SetActive(false);
        var inactiveInst = Instantiate(pooledPrefab, inactiveHolder.transform);
        var inactiveVfx = inactiveInst.GetComponent<VisualEffect>();
        var inactiveRen = inactiveInst.GetComponent<VFXRenderer>();
        RecordRenderer("clone/prefab_inactive", inactiveVfx, inactiveRen, pooledPrefab.transform.Find("Anchor"), inactiveInst.transform.Find("Anchor"));

        // 4. Disabled VisualEffect + VFXRenderer prefab clone.
        var disabledInst = Instantiate(disabledPrefab);
        var disabledVfx = disabledInst.GetComponent<VisualEffect>();
        var disabledRen = disabledInst.GetComponent<VFXRenderer>();
        RecordRenderer("clone/prefab_disabled", disabledVfx, disabledRen, null, null);

        // 5. Runtime scene object clone with custom VFXRenderer state and external probeAnchor.
        var externalAnchor = new GameObject("ExternalAnchor").transform;
        var sourceGo = new GameObject("SceneSource");
        sourceGo.transform.position = new Vector3(-200f, 0f, 0f);
        var sourceVfx = sourceGo.AddComponent<VisualEffect>();
        sourceVfx.visualEffectAsset = vfxAsset;
        sourceVfx.resetSeedOnPlay = false;
        sourceVfx.startSeed = 12345u;
        sourceVfx.Stop();
        var sourceRen = sourceGo.GetComponent<VFXRenderer>();
        sourceRen.sortingLayerID = ObjectsSortingLayerId;
        sourceRen.sortingOrder = 5;
        sourceRen.rendererPriority = -3;
        sourceRen.renderingLayerMask = 5u;
        sourceRen.lightProbeUsage = LightProbeUsage.Off;
        sourceRen.reflectionProbeUsage = ReflectionProbeUsage.BlendProbes;
        sourceRen.probeAnchor = externalAnchor;

        var sceneClone = Instantiate(sourceGo);
        var sceneCloneVfx = sceneClone.GetComponent<VisualEffect>();
        var sceneCloneRen = sceneClone.GetComponent<VFXRenderer>();
        sceneCloneVfx.Stop();
        RecordRenderer("clone/scene_clone", sceneCloneVfx, sceneCloneRen, externalAnchor, externalAnchor);

        var stageScene = MakeStage("scene_clone_front", 2, sceneCloneVfx, 8);
        AddOccluder(stageScene, ObjectsSortingLayerId, 0);
        sceneClone.transform.position = stageScene.Origin;
        sceneCloneVfx.Play();

        // 6. Active scene clone where source had VisualEffect.enabled=true and VFXRenderer.enabled=false.
        var renOffGo = new GameObject("SceneRenOff");
        renOffGo.transform.position = new Vector3(-250f, 0f, 0f);
        var renOffVfx = renOffGo.AddComponent<VisualEffect>();
        renOffVfx.visualEffectAsset = vfxAsset;
        renOffVfx.Stop();
        var renOffRen = renOffGo.GetComponent<VFXRenderer>();
        renOffRen.sortingLayerID = ObjectsSortingLayerId;
        renOffRen.sortingOrder = 11;
        renOffRen.enabled = false;
        var renOffClone = Instantiate(renOffGo);
        RecordRenderer("clone/scene_ren_off", renOffClone.GetComponent<VisualEffect>(), renOffClone.GetComponent<VFXRenderer>(), null, null);

        StartCoroutine(EndOfFrames());
    }

    Stage MakeStage(string key, int index, VisualEffect effect, params int[] frames)
    {
        var origin = new Vector3(index * 40f, 0f, 0f);
        var camGo = new GameObject("cam " + key);
        var cam = camGo.AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = 1.6f;
        cam.nearClipPlane = 0.1f;
        cam.farClipPlane = 20f;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = new Color(0.05f, 0.05f, 0.05f, 1f);
        cam.targetTexture = new RenderTexture(64, 64, 16, RenderTextureFormat.ARGB32);
        cam.GetUniversalAdditionalCameraData().SetRenderer(k_Renderer2D);
        cam.transform.position = origin + new Vector3(0f, 0f, -5f);
        cam.transform.LookAt(origin);
        var stage = new Stage { Key = key, Origin = origin, Camera = cam, Effect = effect, Frames = frames };
        m_Stages.Add(stage);
        return stage;
    }

    void AddOccluder(Stage stage, int sortingLayerId, int sortingOrder)
    {
        var go = new GameObject("occluder " + stage.Key);
        go.transform.position = stage.Origin + new Vector3(0f, 0f, 0.5f);
        var sr = go.AddComponent<SpriteRenderer>();
        sr.sprite = m_OccluderSprite;
        sr.sortingLayerID = sortingLayerId;
        sr.sortingOrder = sortingOrder;
    }

    void RecordRenderer(string key, VisualEffect vfx, VFXRenderer r, Transform sourceAnchor, Transform expectedAnchor)
    {
        string anchorState = r.probeAnchor == null ? "null"
            : expectedAnchor != null && ReferenceEquals(r.probeAnchor, expectedAnchor) ? "expected"
            : sourceAnchor != null && ReferenceEquals(r.probeAnchor, sourceAnchor) ? "source"
            : "other";
        Rec(key,
            "vfxEnabled=" + (vfx.enabled ? 1 : 0)
            + " renEnabled=" + (r.enabled ? 1 : 0)
            + " sortingLayerID=" + r.sortingLayerID
            + " sortingLayerName=" + r.sortingLayerName
            + " sortingOrder=" + r.sortingOrder
            + " renderingLayerMask=" + r.renderingLayerMask
            + " rendererPriority=" + r.rendererPriority
            + " lightProbeUsage=" + (int)r.lightProbeUsage
            + " reflectionProbeUsage=" + (int)r.reflectionProbeUsage
            + " probeAnchor=" + anchorState
            + " materials=" + r.sharedMaterials.Length);
    }

    System.Collections.IEnumerator EndOfFrames()
    {
        var wait = new WaitForEndOfFrame();
        while (!m_Done)
        {
            yield return wait;
            Shoot();
        }
    }

    void Shoot()
    {
        foreach (var stage in m_Stages)
        {
            if (Array.IndexOf(stage.Frames, m_Frame) < 0) continue;
            string frame = "f" + m_Frame.ToString("000");
            var r = stage.Effect.GetComponent<VFXRenderer>();
            Rec("draw/" + stage.Key + "/" + frame,
                "alive=" + stage.Effect.aliveParticleCount
                + " culled=" + (stage.Effect.culled ? 1 : 0)
                + " awake=" + (stage.Effect.HasAnySystemAwake() ? 1 : 0)
                + " sortingLayerID=" + r.sortingLayerID
                + " sortingOrder=" + r.sortingOrder
                + " enabled=" + (r.enabled ? 1 : 0)
                + " visible=" + (r.isVisible ? 1 : 0));
            var dir = Environment.GetEnvironmentVariable("VFX_PROBE_OUT");
            if (string.IsNullOrEmpty(dir)) continue;
            if (m_Shot == null) m_Shot = new Texture2D(64, 64, TextureFormat.RGBA32, false);
            var active = RenderTexture.active;
            RenderTexture.active = stage.Camera.targetTexture;
            m_Shot.ReadPixels(new Rect(0f, 0f, 64f, 64f), 0, 0);
            m_Shot.Apply();
            RenderTexture.active = active;
            File.WriteAllBytes(Path.Combine(dir, "draw-" + stage.Key + "-" + frame + ".png"), m_Shot.EncodeToPNG());
        }
    }

    void Update()
    {
        if (m_Done) return;
        m_Frame++;
        if (m_Frame < k_LastFrame) return;
        Finish();
    }

    void Rec(string key, string value)
    {
        m_Out.Append("{\"k\": \"").Append(Escape(key)).Append("\", \"v\": \"").Append(Escape(value)).Append("\"}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    void Finish()
    {
        m_Done = true;
        m_Out.Append("{\"k\": \"complete\", \"v\": true}\n");
        var dir = Environment.GetEnvironmentVariable("VFX_PROBE_OUT");
        if (!string.IsNullOrEmpty(dir)) File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
        EditorApplication.ExitPlaymode();
        EditorApplication.Exit(0);
    }
}
#endif
