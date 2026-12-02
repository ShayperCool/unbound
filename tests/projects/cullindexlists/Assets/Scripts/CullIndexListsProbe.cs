using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Rendering;

public sealed class CullIndexListsPipelineAsset : RenderPipelineAsset<CullIndexListsPipeline>
{
    protected override RenderPipeline CreatePipeline() => new CullIndexListsPipeline();
}

public sealed class CullIndexListsPipeline : RenderPipeline
{
    public static Action<ScriptableRenderContext, Camera> OnRender;

    protected override void Render(ScriptableRenderContext context, Camera[] cameras)
    {
        for (int i = 0; i < cameras.Length; i++)
            OnRender?.Invoke(context, cameras[i]);
    }

    protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
    {
        for (int i = 0; i < cameras.Count; i++)
            OnRender?.Invoke(context, cameras[i]);
    }
}

public sealed class CullIndexListsProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<GameObject> m_Objects = new List<GameObject>();
    string m_OutDir;
    Camera m_Cam;
    RenderTexture m_FloatRt;
    Material m_Mat;
    Mesh m_Quad;
    Cubemap m_Cubemap;
    RenderPipelineAsset m_PrevRp;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("CULL_INDEX_LISTS_OUT")))
            return;
        var go = new GameObject("CullIndexListsProbeRunner");
        go.AddComponent<CullIndexListsProbe>();
    }

    IEnumerator Start()
    {
        m_OutDir = Environment.GetEnvironmentVariable("CULL_INDEX_LISTS_OUT");
        if (string.IsNullOrEmpty(m_OutDir)) yield break;
        Directory.CreateDirectory(m_OutDir);

        m_PrevRp = GraphicsSettings.defaultRenderPipeline;
        var rpAsset = ScriptableObject.CreateInstance<CullIndexListsPipelineAsset>();
        GraphicsSettings.defaultRenderPipeline = rpAsset;

        foreach (var l in FindObjectsByType<Light>(FindObjectsSortMode.None)) DestroyImmediate(l.gameObject);
        foreach (var r in FindObjectsByType<MeshRenderer>(FindObjectsSortMode.None)) DestroyImmediate(r.gameObject);
        foreach (var p in FindObjectsByType<ReflectionProbe>(FindObjectsSortMode.None)) DestroyImmediate(p.gameObject);

        var camGo = new GameObject("ProbeCam");
        camGo.transform.position = new Vector3(0f, 0f, -10f);
        camGo.transform.rotation = Quaternion.identity;
        m_Cam = camGo.AddComponent<Camera>();
        m_Cam.enabled = false;
        m_Cam.orthographic = true;
        m_Cam.orthographicSize = 5f;
        m_Cam.nearClipPlane = 0.1f;
        m_Cam.farClipPlane = 100f;
        m_Cam.clearFlags = CameraClearFlags.SolidColor;
        m_Cam.backgroundColor = new Color(-99f, -99f, -99f, -99f);
        m_FloatRt = new RenderTexture(64, 64, 16, RenderTextureFormat.ARGBFloat);
        m_Cam.targetTexture = m_FloatRt;

        var shader = Shader.Find("Hidden/InspectPerObjectLight");
        m_Mat = new Material(shader);
        m_Quad = MakeQuad();
        m_Cubemap = new Cubemap(4, TextureFormat.RGBA32, false);
        m_Cubemap.Apply();

        yield return null;

        // 1. Empty scene (0 renderers, 0 lights, 0 probes) + zero-count Fill calls
        RunCull((ctx, cam, cull) =>
        {
            RecCounts("empty", cull);
            RecordExOrErr("empty.nullCompute", () => cull.FillLightAndReflectionProbeIndices((ComputeBuffer)null));
            RecordExOrErr("empty.nullGraphics", () => cull.FillLightAndReflectionProbeIndices((GraphicsBuffer)null));
            using (var cb = new ComputeBuffer(2, 4))
            {
                var d = new[] { -777, -777 };
                cb.SetData(d);
                RecordExOrErr("empty.validCompute", () => cull.FillLightAndReflectionProbeIndices(cb));
                cb.GetData(d);
                Rec("empty.validComputeData", string.Join(",", d));
            }
        });

        // 2. Single renderer: in-range vs out-of-range light & probe, oversized buffer, PerObjectData flags
        {
            AddRenderer("R0", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            AddLight("Dir0", LightType.Directional, Vector3.zero, 0f, 1f);
            AddLight("PtNear", LightType.Point, new Vector3(0.5f, 0f, 0f), 5f, 2f);
            AddLight("PtFar", LightType.Point, new Vector3(50f, 0f, 0f), 2f, 2f);
            AddProbe("ProbeNear", new Vector3(0f, 0f, 0f), new Vector3(6f, 6f, 6f), 1);
            AddProbe("ProbeFar", new Vector3(50f, 0f, 0f), new Vector3(2f, 2f, 2f), 1);
            yield return null;

            RunCull((ctx, cam, cull) =>
            {
                RecCounts("single", cull);
                RecVisible("single", cull);
                RecBuffers("single", cull, extraInts: 2);
                DrawAndRead("single.draw", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, 0, new[] { (32, 32) });
                DrawAndRead("single.drawLightDataOnly", ctx, cam, cull, PerObjectData.LightData, 0, new[] { (32, 32) });
                DrawAndRead("single.drawDefaultMain", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
            });
            ClearScene();
            yield return null;
        }

        // 3. Two renderers, default + mapped + all-dropped + error/size checks
        {
            AddRenderer("R0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            AddRenderer("R1", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            AddLight("Dir0", LightType.Directional, Vector3.zero, 0f, 1f);
            AddLight("PtShared", LightType.Point, new Vector3(0f, 0f, 0f), 5f, 1.5f);
            AddLight("PtRight", LightType.Point, new Vector3(3f, 0f, 0f), 2.5f, 3f);
            AddProbe("ProbeShared", new Vector3(0f, 0f, 0f), new Vector3(10f, 6f, 6f), 1);
            AddProbe("ProbeRight", new Vector3(2.5f, 0f, 0f), new Vector3(3f, 6f, 6f), 2);
            yield return null;

            // Sample pixels: orthoSize=5, 64x64 => x=-2.5 -> px=16, x=+2.5 -> px=48
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("two.default", cull);
                RecBuffersNamed("two.default", cull);
                DrawAndReadNamed("two.default.draw", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, 0, new[] { (16, 32), (48, 32) });
            });

            RunCull((ctx, cam, cull) =>
            {
                var lmap = cull.GetLightIndexMap(Allocator.Temp);
                try
                {
                    for (int i = 0; i < lmap.Length; i++)
                    {
                        var l = cull.visibleLights[i].light;
                        if (l.name == "Dir0") lmap[i] = -1;
                        else if (l.name == "PtShared") lmap[i] = 10;
                        else if (l.name == "PtRight") lmap[i] = 20;
                    }
                    cull.SetLightIndexMap(lmap);
                }
                finally { lmap.Dispose(); }

                var pmap = cull.GetReflectionProbeIndexMap(Allocator.Temp);
                try
                {
                    for (int i = 0; i < pmap.Length; i++)
                    {
                        var p = cull.visibleReflectionProbes[i].reflectionProbe;
                        if (p.name == "ProbeShared") pmap[i] = -1;
                        else if (p.name == "ProbeRight") pmap[i] = 7;
                    }
                    cull.SetReflectionProbeIndexMap(pmap);
                }
                finally { pmap.Dispose(); }

                RecCounts("two.mapped", cull);
                RecBuffers("two.mapped", cull, extraInts: 1);
                DrawAndRead("two.mapped.draw", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, 0, new[] { (16, 32), (48, 32) });

                // Error/size checks when totalIndexCount == 4 (16 bytes required)
                RecordExOrErr("err.nullCompute", () => cull.FillLightAndReflectionProbeIndices((ComputeBuffer)null));
                RecordExOrErr("err.nullGraphics", () => cull.FillLightAndReflectionProbeIndices((GraphicsBuffer)null));
                using (var tiny = new ComputeBuffer(1, 4))
                    RecordExOrErr("err.tinyCompute", () => cull.FillLightAndReflectionProbeIndices(tiny));
                using (var tinyG = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 3, 4))
                    RecordExOrErr("err.tinyGraphics", () => cull.FillLightAndReflectionProbeIndices(tinyG));
                using (var exactStride8 = new ComputeBuffer(2, 8))
                    RecordExOrErr("err.exactStride8", () => cull.FillLightAndReflectionProbeIndices(exactStride8));
                var dispCb = new ComputeBuffer(8, 4);
                dispCb.Dispose();
                RecordExOrErr("err.disposedCompute", () => cull.FillLightAndReflectionProbeIndices(dispCb));
                var dispGb = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 8, 4);
                dispGb.Dispose();
                RecordExOrErr("err.disposedGraphics", () => cull.FillLightAndReflectionProbeIndices(dispGb));
            });

            // Fresh cull where all lights and probes are mapped to -1
            RunCull((ctx, cam, cull) =>
            {
                var lmap = cull.GetLightIndexMap(Allocator.Temp);
                try
                {
                    for (int i = 0; i < lmap.Length; i++) lmap[i] = -1;
                    cull.SetLightIndexMap(lmap);
                }
                finally { lmap.Dispose(); }
                var pmap = cull.GetReflectionProbeIndexMap(Allocator.Temp);
                try
                {
                    for (int i = 0; i < pmap.Length; i++) pmap[i] = -1;
                    cull.SetReflectionProbeIndexMap(pmap);
                }
                finally { pmap.Dispose(); }
                RecCounts("two.allDropped", cull);
                RecBuffers("two.allDropped", cull);
            });
            ClearScene();
            yield return null;
        }

        // 4. Probe ordering: ProbeHigh (imp 5) created before ProbeLow (imp 1), under ImportanceThenSize vs None
        {
            AddRenderer("R0", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            AddProbe("ProbeHigh", new Vector3(0f, 0f, 0f), new Vector3(6f, 6f, 6f), 5);
            AddProbe("ProbeLow", new Vector3(0f, 0f, 0f), new Vector3(8f, 8f, 8f), 1);
            yield return null;

            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeOrder.default", cull);
                RecVisible("probeOrder.default", cull);
                RecBuffersNamed("probeOrder.default", cull);
            }, (ref ScriptableCullingParameters p) => p.reflectionProbeSortingCriteria = ReflectionProbeSortingCriteria.ImportanceThenSize);

            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeOrder.none", cull);
                RecVisible("probeOrder.none", cull);
                RecBuffersNamed("probeOrder.none", cull);
            }, (ref ScriptableCullingParameters p) => p.reflectionProbeSortingCriteria = ReflectionProbeSortingCriteria.None);

            ClearScene();
            yield return null;
        }

        // 5. Probe usage modes: Off, Simple (with 2 overlapping probes), unbaked probe (no texture), probeAnchor
        {
            AddRenderer("R_Off", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.Off);
            AddProbe("ProbeA", new Vector3(0f, 0f, 0f), new Vector3(6f, 6f, 6f), 1);
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeOff", cull);
                RecBuffers("probeOff", cull);
            });
            ClearScene();
            yield return null;

            AddRenderer("R_Simple", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.Simple);
            AddProbe("ProbeLow", new Vector3(0f, 0f, 0f), new Vector3(8f, 8f, 8f), 1);
            AddProbe("ProbeHigh", new Vector3(0f, 0f, 0f), new Vector3(6f, 6f, 6f), 5);
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeSimple", cull);
                RecBuffersNamed("probeSimple", cull);
            });
            ClearScene();
            yield return null;

            AddRenderer("R_NoTex", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            AddProbe("ProbeNoTex", new Vector3(0f, 0f, 0f), new Vector3(6f, 6f, 6f), 1, withTexture: false);
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeNoTex", cull);
                RecBuffersNamed("probeNoTex", cull);
            });
            ClearScene();
            yield return null;

            var rAnchor = AddRenderer("R_Anchor", new Vector3(-3f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            var anchorGo = new GameObject("AnchorPos");
            anchorGo.transform.position = new Vector3(3f, 0f, 0f);
            m_Objects.Add(anchorGo);
            rAnchor.probeAnchor = anchorGo.transform;
            AddProbe("ProbeLeft", new Vector3(-3f, 0f, 0f), new Vector3(3f, 6f, 6f), 1);
            AddProbe("ProbeRight", new Vector3(3f, 0f, 0f), new Vector3(3f, 6f, 6f), 2);
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeAnchor", cull);
                RecBuffersNamed("probeAnchor", cull);
            });
            anchorGo.transform.position = new Vector3(40f, 0f, 0f);
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("probeAnchorOutside", cull);
                RecBuffersNamed("probeAnchorOutside", cull);
            });
            ClearScene();
            yield return null;
        }

        // 6. Layer culling mask & ShadowsOnly & >8 lights per object
        {
            var r0 = AddRenderer("R_Layer0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            r0.gameObject.layer = 0;
            var r1 = AddRenderer("R_Layer8", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            r1.gameObject.layer = 8;
            var rShadow = AddRenderer("R_ShadowOnly", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.BlendProbes);
            rShadow.shadowCastingMode = ShadowCastingMode.ShadowsOnly;

            var lAll = AddLight("PtAll", LightType.Point, new Vector3(0f, 0f, 0f), 10f, 1f);
            lAll.cullingMask = ~0;
            var l8 = AddLight("PtL8", LightType.Point, new Vector3(0f, 0f, 0f), 10f, 2f);
            l8.cullingMask = 1 << 8;
            AddProbe("ProbeCenter", new Vector3(0f, 0f, 0f), new Vector3(2f, 2f, 2f), 1);
            yield return null;

            RunCull((ctx, cam, cull) =>
            {
                RecCounts("maskAndShadow", cull);
                RecBuffersNamed("maskAndShadow", cull);
                DrawAndReadNamed("maskAndShadow.draw", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (16, 32), (48, 32) });
            });
            ClearScene();
            yield return null;

            // >8 lights (10 point lights reaching R0 at x=-2.5, plus 1 reaching R1 at x=+2.5)
            AddRenderer("R_Many0", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            AddRenderer("R_Many1", new Vector3(2.5f, 0f, 0f), ReflectionProbeUsage.Off);
            for (int i = 0; i < 10; i++)
                AddLight("PtM" + i, LightType.Point, new Vector3(-2.5f, (i - 4.5f) * 0.1f, 0f), 2f, 1f + i * 0.2f);
            AddLight("PtR1", LightType.Point, new Vector3(2.5f, 0f, 0f), 2f, 1f);
            yield return null;

            RunCull((ctx, cam, cull) =>
            {
                RecCounts("manyLights", cull);
                DrawAndReadNamed("manyLights.draw", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (16, 32), (48, 32) });
            });
            ClearScene();
            yield return null;

            // Default mainLightIndex (-1) with a directional light masked out from R0
            var rMask0 = AddRenderer("R_DirMask0", new Vector3(0f, 0f, 0f), ReflectionProbeUsage.Off);
            rMask0.gameObject.layer = 0;
            var dirMask = AddLight("DirL8", LightType.Directional, Vector3.zero, 0f, 1f);
            dirMask.cullingMask = 1 << 8;
            yield return null;
            RunCull((ctx, cam, cull) =>
            {
                RecCounts("dirMasked", cull);
                DrawAndRead("dirMasked.defaultMain", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
                DrawAndRead("dirMasked.explicitMain", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, 0, new[] { (32, 32) });
            });
            ClearScene();
            yield return null;

            // 7. Two-directional-light controls for default mainLightIndex == -1
            // 7a. Brighter unshadowed masked (layer 8) vs dimmer shadowed unmasked
            {
                AddRenderer("R_Dir0", Vector3.zero, ReflectionProbeUsage.Off).gameObject.layer = 0;
                var lBright = AddLight("DirBright", LightType.Directional, Vector3.zero, 0f, 2f);
                lBright.shadows = LightShadows.None;
                lBright.cullingMask = 1 << 8;
                var lShadow = AddLight("DirShadow", LightType.Directional, Vector3.zero, 0f, 1f);
                lShadow.shadows = LightShadows.Soft;
                lShadow.cullingMask = ~0;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    DrawAndReadNamed("twoDirShadow", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
                });
                ClearScene();
                yield return null;
            }

            // 7b. Luminance weights: Red (1.965) masked vs Green (1.0) unmasked
            {
                AddRenderer("R_Dir1", Vector3.zero, ReflectionProbeUsage.Off).gameObject.layer = 0;
                var lRed = AddLight("DirRed", LightType.Directional, Vector3.zero, 0f, 1.965f);
                lRed.color = new Color(1f, 0f, 0f);
                lRed.shadows = LightShadows.None;
                lRed.cullingMask = 1 << 8;
                var lGreen = AddLight("DirGreen", LightType.Directional, Vector3.zero, 0f, 1.0f);
                lGreen.color = new Color(0f, 1f, 0f);
                lGreen.shadows = LightShadows.None;
                lGreen.cullingMask = ~0;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    DrawAndReadNamed("twoDirLuma", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
                });
                ClearScene();
                yield return null;
            }

            // 7c. RenderSettings.sun dimmer unmasked vs brighter masked
            {
                var prevSun = RenderSettings.sun;
                AddRenderer("R_Dir2", Vector3.zero, ReflectionProbeUsage.Off).gameObject.layer = 0;
                var lBright = AddLight("DirBright", LightType.Directional, Vector3.zero, 0f, 3f);
                lBright.shadows = LightShadows.None;
                lBright.cullingMask = 1 << 8;
                var lSun = AddLight("DirSun", LightType.Directional, Vector3.zero, 0f, 0.5f);
                lSun.shadows = LightShadows.None;
                lSun.cullingMask = ~0;
                RenderSettings.sun = lSun;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    DrawAndReadNamed("twoDirSun", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
                });
                RenderSettings.sun = prevSun;
                ClearScene();
                yield return null;
            }

            // 7d. ForceVertex directional light (higher intensity, masked) vs Auto directional light (lower intensity, unmasked)
            {
                AddRenderer("R_Dir3", Vector3.zero, ReflectionProbeUsage.Off).gameObject.layer = 0;
                var lFv = AddLight("DirFV", LightType.Directional, Vector3.zero, 0f, 5f);
                lFv.shadows = LightShadows.None;
                lFv.renderMode = LightRenderMode.ForceVertex;
                lFv.cullingMask = 1 << 8;
                var lAuto = AddLight("DirAuto", LightType.Directional, Vector3.zero, 0f, 1f);
                lAuto.shadows = LightShadows.None;
                lAuto.renderMode = LightRenderMode.Auto;
                lAuto.cullingMask = ~0;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    DrawAndReadNamed("twoDirForceVertex", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (32, 32) });
                });
                ClearScene();
                yield return null;
            }

            // 8. Rotated reflection probe: OBB vs AABB (probe size (1,4,6) rotated 45 deg around Y)
            {
                var probe = AddProbe("ProbeRot", Vector3.zero, new Vector3(1f, 4f, 6f), 1);
                probe.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
                var rInObb = AddRenderer("R_InObb", new Vector3(2f, 0f, 2f), ReflectionProbeUsage.BlendProbes);
                rInObb.transform.localScale = Vector3.one * 0.1f;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("probeRot.inObb", cull);
                    RecBuffersNamed("probeRot.inObb", cull);
                });
                var inObbGo = rInObb.gameObject;
                m_Objects.Remove(inObbGo);
                DestroyImmediate(inObbGo);

                var rOutObbInAabb = AddRenderer("R_OutObb", new Vector3(-1.5f, 0f, 1.5f), ReflectionProbeUsage.BlendProbes);
                rOutObbInAabb.transform.localScale = Vector3.one * 0.1f;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("probeRot.outObbInAabb", cull);
                    RecBuffersNamed("probeRot.outObbInAabb", cull);
                });
                var outObbGo = rOutObbInAabb.gameObject;
                m_Objects.Remove(outObbGo);
                DestroyImmediate(outObbGo);

                // Positive control inside unrotated AABB [-0.5,0.5]x[-2,2]x[-3,3] and outside 45-deg OBB
                var rInUnrotAabb = AddRenderer("R_InUnrotAabb", new Vector3(0f, 0f, 2.5f), ReflectionProbeUsage.BlendProbes);
                rInUnrotAabb.transform.localScale = Vector3.one * 0.1f;
                yield return null;
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("probeRot.inUnrotAabb", cull);
                    RecBuffersNamed("probeRot.inUnrotAabb", cull);
                });
                ClearScene();
                yield return null;
            }

            // 9. Queued Graphics.DrawMesh with 0 scene renderers, 1 point light, 1 probe
            {
                AddLight("PtQ", LightType.Point, Vector3.zero, 5f, 1f);
                AddProbe("ProbeQ", Vector3.zero, new Vector3(6f, 6f, 6f), 1);
                yield return null;
                Graphics.DrawMesh(m_Quad, Matrix4x4.identity, m_Mat, 0, m_Cam);
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("queuedDraw", cull);
                    RecBuffersNamed("queuedDraw", cull);
                });
                ClearScene();
                yield return null;
            }

            // 9b. Queued Graphics.DrawMesh alongside a scene MeshRenderer: ordering and unity_LightData.x
            {
                AddRenderer("R_SceneQ", new Vector3(-2.5f, 0f, 0f), ReflectionProbeUsage.Off);
                AddLight("PtScene", LightType.Point, new Vector3(-2.5f, 0f, 0f), 2f, 1f);
                AddLight("PtQ1", LightType.Point, new Vector3(2.5f, 0f, 0f), 2f, 2f);
                AddLight("PtQ2", LightType.Point, new Vector3(2.5f, 0f, 0f), 2f, 1f);
                yield return null;
                Graphics.DrawMesh(m_Quad, Matrix4x4.Translate(new Vector3(2.5f, 0f, 0f)), m_Mat, 0, m_Cam);
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("queuedAndScene", cull);
                    RecBuffersNamed("queuedAndScene", cull);
                    DrawAndReadNamed("queuedAndScene", ctx, cam, cull, PerObjectData.LightData | PerObjectData.LightIndices, -1, new[] { (16, 32), (48, 32) });
                });
                ClearScene();
                yield return null;
            }

            // 9c. Queued Graphics.DrawMeshInstanced with 3 instances under 2 point lights
            {
                AddLight("PtI1", LightType.Point, Vector3.zero, 10f, 2f);
                AddLight("PtI2", LightType.Point, Vector3.zero, 10f, 1f);
                var instMat = new Material(m_Mat) { enableInstancing = true };
                var mats = new[]
                {
                    Matrix4x4.Translate(new Vector3(-1f, 0f, 0f)),
                    Matrix4x4.identity,
                    Matrix4x4.Translate(new Vector3(1f, 0f, 0f)),
                };
                yield return null;
                Graphics.DrawMeshInstanced(m_Quad, 0, instMat, mats, mats.Length, null, ShadowCastingMode.Off, false, 0, m_Cam);
                RunCull((ctx, cam, cull) =>
                {
                    RecCounts("queuedInstanced", cull);
                    RecBuffersNamed("queuedInstanced", cull);
                });
                DestroyImmediate(instMat);
                ClearScene();
                yield return null;
            }
        }

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), m_Out.ToString());

        CullIndexListsPipeline.OnRender = null;
        GraphicsSettings.defaultRenderPipeline = m_PrevRp;
        DestroyImmediate(rpAsset);
        DestroyImmediate(m_Mat);
        DestroyImmediate(m_Quad);
        DestroyImmediate(m_Cubemap);
        DestroyImmediate(m_FloatRt);
        DestroyImmediate(camGo);

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    delegate void ConfigureCullParams(ref ScriptableCullingParameters p);

    void RunCull(Action<ScriptableRenderContext, Camera, CullingResults> body, ConfigureCullParams configure = null)
    {
        CullIndexListsPipeline.OnRender = (ctx, cam) =>
        {
            if (cam != m_Cam) return;
            if (!cam.TryGetCullingParameters(out var p)) return;
            configure?.Invoke(ref p);
            var cull = ctx.Cull(ref p);
            body(ctx, cam, cull);
            ctx.Submit();
        };
        m_Cam.Render();
        CullIndexListsPipeline.OnRender = null;
    }

    void RecCounts(string prefix, CullingResults cull)
    {
        Rec(prefix + ".lightIndexCount", cull.lightIndexCount);
        Rec(prefix + ".reflectionProbeIndexCount", cull.reflectionProbeIndexCount);
        Rec(prefix + ".totalIndexCount", cull.lightAndReflectionProbeIndexCount);
        Rec(prefix + ".visibleLights", cull.visibleLights.Length);
        Rec(prefix + ".visibleProbes", cull.visibleReflectionProbes.Length);
    }

    void RecVisible(string prefix, CullingResults cull)
    {
        var ls = new List<string>();
        for (int i = 0; i < cull.visibleLights.Length; i++)
            ls.Add(cull.visibleLights[i].light != null ? cull.visibleLights[i].light.name : "null");
        Rec(prefix + ".lightNames", string.Join(",", ls));
        var ps = new List<string>();
        for (int i = 0; i < cull.visibleReflectionProbes.Length; i++)
            ps.Add(cull.visibleReflectionProbes[i].reflectionProbe != null ? cull.visibleReflectionProbes[i].reflectionProbe.name : "null");
        Rec(prefix + ".probeNames", string.Join(",", ps));
    }

    void RecBuffers(string prefix, CullingResults cull, int extraInts = 0)
    {
        int total = cull.lightAndReflectionProbeIndexCount;
        int alloc = Math.Max(total + extraInts, 1);
        using (var cb = new ComputeBuffer(alloc, sizeof(int)))
        {
            var data = new int[alloc];
            for (int i = 0; i < alloc; i++) data[i] = -777;
            cb.SetData(data);
            if (total > 0) cull.FillLightAndReflectionProbeIndices(cb);
            cb.GetData(data);
            Rec(prefix + ".computeBuf", string.Join(",", data));
        }
        using (var gb = new GraphicsBuffer(GraphicsBuffer.Target.Structured, alloc, sizeof(int)))
        {
            var data = new int[alloc];
            for (int i = 0; i < alloc; i++) data[i] = -777;
            gb.SetData(data);
            if (total > 0) cull.FillLightAndReflectionProbeIndices(gb);
            gb.GetData(data);
            Rec(prefix + ".graphicsBuf", string.Join(",", data));
        }
    }

    void RecBuffersNamed(string prefix, CullingResults cull)
    {
        int total = cull.lightAndReflectionProbeIndexCount;
        int lc = cull.lightIndexCount;
        int alloc = Math.Max(total, 1);
        using (var cb = new ComputeBuffer(alloc, sizeof(int)))
        {
            var data = new int[alloc];
            if (total > 0) cull.FillLightAndReflectionProbeIndices(cb);
            cb.GetData(data);
            var names = new List<string>();
            for (int i = 0; i < total; i++)
            {
                int idx = data[i];
                if (i < lc)
                    names.Add("L:" + (idx >= 0 && idx < cull.visibleLights.Length ? cull.visibleLights[idx].light.name : idx.ToString()));
                else
                    names.Add("P:" + (idx >= 0 && idx < cull.visibleReflectionProbes.Length ? cull.visibleReflectionProbes[idx].reflectionProbe.name : idx.ToString()));
            }
            Rec(prefix + ".namedBuf", string.Join(",", names));
        }
    }

    void DrawAndReadNamed(string prefix, ScriptableRenderContext ctx, Camera cam, CullingResults cull, PerObjectData perObject, int mainLightIndex, (int x, int y)[] samples)
    {
        var counts = new int[samples.Length];
        for (int mode = 0; mode < 2; mode++)
        {
            var cmd = new CommandBuffer();
            cmd.SetRenderTarget(m_FloatRt);
            cmd.ClearRenderTarget(true, true, new Color(-99f, -99f, -99f, -99f));
            cmd.SetGlobalInt("_Mode", mode);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();

            ctx.SetupCameraProperties(cam);
            var sorting = new SortingSettings(cam);
            var draw = new DrawingSettings(new ShaderTagId("SRPDefaultUnlit"), sorting) { perObjectData = perObject, mainLightIndex = mainLightIndex };
            var filter = new FilteringSettings(RenderQueueRange.all);
            ctx.DrawRenderers(cull, ref draw, ref filter);
            ctx.Submit();

            var tex = new Texture2D(64, 64, TextureFormat.RGBAFloat, false);
            var prev = RenderTexture.active;
            RenderTexture.active = m_FloatRt;
            tex.ReadPixels(new Rect(0, 0, 64, 64), 0, 0);
            tex.Apply();
            RenderTexture.active = prev;

            for (int s = 0; s < samples.Length; s++)
            {
                var c = tex.GetPixel(samples[s].x, samples[s].y);
                int r = Mathf.RoundToInt(c.r), g = Mathf.RoundToInt(c.g), b = Mathf.RoundToInt(c.b), a = Mathf.RoundToInt(c.a);
                if (mode == 0)
                {
                    counts[s] = g;
                    Rec($"{prefix}.m0.s{s}", $"{r},{g},{b},{a}");
                }
                else
                {
                    int n = counts[s];
                    string Name(int slot, int idx) => slot < n && idx >= 0 && idx < cull.visibleLights.Length ? cull.visibleLights[idx].light.name : "-";
                    Rec($"{prefix}.m1.s{s}", $"{Name(0, r)},{Name(1, g)},{Name(2, b)},{Name(3, a)}");
                }
            }
            DestroyImmediate(tex);
        }
    }

    void DrawAndRead(string prefix, ScriptableRenderContext ctx, Camera cam, CullingResults cull, PerObjectData perObject, int mainLightIndex, (int x, int y)[] samples)
    {
        for (int mode = 0; mode < 2; mode++)
        {
            var cmd = new CommandBuffer();
            cmd.SetRenderTarget(m_FloatRt);
            cmd.ClearRenderTarget(true, true, new Color(-99f, -99f, -99f, -99f));
            cmd.SetGlobalInt("_Mode", mode);
            ctx.ExecuteCommandBuffer(cmd);
            cmd.Release();

            ctx.SetupCameraProperties(cam);
            var sorting = new SortingSettings(cam);
            var draw = new DrawingSettings(new ShaderTagId("SRPDefaultUnlit"), sorting) { perObjectData = perObject, mainLightIndex = mainLightIndex };
            var filter = new FilteringSettings(RenderQueueRange.all);
            ctx.DrawRenderers(cull, ref draw, ref filter);
            ctx.Submit();

            var tex = new Texture2D(64, 64, TextureFormat.RGBAFloat, false);
            var prev = RenderTexture.active;
            RenderTexture.active = m_FloatRt;
            tex.ReadPixels(new Rect(0, 0, 64, 64), 0, 0);
            tex.Apply();
            RenderTexture.active = prev;

            for (int s = 0; s < samples.Length; s++)
            {
                var c = tex.GetPixel(samples[s].x, samples[s].y);
                Rec($"{prefix}.m{mode}.s{s}", $"{Mathf.RoundToInt(c.r)},{Mathf.RoundToInt(c.g)},{Mathf.RoundToInt(c.b)},{Mathf.RoundToInt(c.a)}");
            }
            DestroyImmediate(tex);
        }
    }

    MeshRenderer AddRenderer(string name, Vector3 pos, ReflectionProbeUsage probeUsage)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        var mf = go.AddComponent<MeshFilter>();
        mf.sharedMesh = m_Quad;
        var mr = go.AddComponent<MeshRenderer>();
        mr.sharedMaterial = m_Mat;
        mr.reflectionProbeUsage = probeUsage;
        m_Objects.Add(go);
        return mr;
    }

    Light AddLight(string name, LightType type, Vector3 pos, float range, float intensity)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        var l = go.AddComponent<Light>();
        l.type = type;
        l.range = range;
        l.intensity = intensity;
        m_Objects.Add(go);
        return l;
    }

    ReflectionProbe AddProbe(string name, Vector3 pos, Vector3 size, int importance, bool withTexture = true)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        var p = go.AddComponent<ReflectionProbe>();
        p.size = size;
        p.importance = importance;
        p.mode = ReflectionProbeMode.Custom;
        if (withTexture) p.customBakedTexture = m_Cubemap;
        m_Objects.Add(go);
        return p;
    }

    void ClearScene()
    {
        foreach (var go in m_Objects)
            if (go != null) DestroyImmediate(go);
        m_Objects.Clear();
    }

    static Mesh MakeQuad()
    {
        var m = new Mesh();
        m.vertices = new[]
        {
            new Vector3(-1f, -1f, 0f),
            new Vector3(1f, -1f, 0f),
            new Vector3(1f, 1f, 0f),
            new Vector3(-1f, 1f, 0f),
        };
        m.triangles = new[] { 0, 1, 2, 0, 2, 3 };
        m.RecalculateBounds();
        return m;
    }

    void RecordExOrErr(string key, Action action)
    {
        var errs = new List<string>();
        Application.LogCallback cb = (cond, stack, type) => { if (type == LogType.Error || type == LogType.Assert || type == LogType.Exception) errs.Add(type + ":" + cond); };
        Application.logMessageReceived += cb;
        try
        {
            action();
            Rec(key, errs.Count > 0 ? "log:" + string.Join("|", errs) : "ok");
        }
        catch (Exception e) { Rec(key, "ex:" + e.GetType().Name); }
        finally { Application.logMessageReceived -= cb; }
    }

    void Rec(string key, int v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(v).Append("}\n");

    void Rec(string key, string v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(v.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");
}
