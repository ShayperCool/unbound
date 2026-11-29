using System.Collections.Generic;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Forward draws take a reflection probe's changes from the next frame on, while
    /// Renderer.GetClosestReflectionProbes answers with them at once (tests/projects/reflectionprobes
    /// lag.*, forward_lag_same, forward_lag_next).</summary>
    [Collection("RenderSettings state")]
    public class ReflectionProbeFrameTests
    {
        static ReflectionProbe Probe(string name, Vector3 position, List<GameObject> made)
        {
            var go = new GameObject(name);
            go.transform.position = position;
            made.Add(go);
            var probe = go.AddComponent<ReflectionProbe>();
            probe.mode = ReflectionProbeMode.Realtime;
            probe.refreshMode = ReflectionProbeRefreshMode.ViaScripting;
            probe.size = new Vector3(4f, 4f, 4f);
            return probe;
        }

        [Fact]
        public void ForwardDrawsSeeAProbeChangeFromTheNextFrame()
        {
            var made = new List<GameObject>();
            try
            {
                var a = Probe("A", Vector3.zero, made);
                var b = Probe("B", new Vector3(2f, 0f, 0f), made);
                // A holds more of the bounds: first while the importances are equal.
                var bounds = new Bounds(new Vector3(0.9f, 0f, 0f), Vector3.one);
                var live = new List<ReflectionProbeBlendInfo>();
                var drawn = new List<ReflectionProbeBlendInfo>();
                ReflectionProbe.BeginFrame();
                b.importance = 2;
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, live, drawn: false);
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(b, live[0].probe);
                Assert.Same(a, drawn[0].probe);
                ReflectionProbe.BeginFrame();
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(b, drawn[0].probe);
                // A probe enabled during the frame counts with its live placement.
                var c = Probe("C", new Vector3(1f, 0f, 0f), made);
                c.importance = 3;
                ReflectionProbe.Closest(bounds, ReflectionProbeUsage.BlendProbes, drawn, drawn: true);
                Assert.Same(c, drawn[0].probe);
                // Moved during the frame: rendering keeps the box it began with.
                var start = b.Drawn.Bounds;
                b.transform.position += new Vector3(5f, 0f, 0f);
                Assert.Equal(start, b.Drawn.Bounds);
                Assert.NotEqual(start, b.bounds);
                // A render pipeline's culled probe data keeps it too.
                var visible = new VisibleReflectionProbe(b);
                Assert.Equal(start, visible.bounds);
                Assert.Equal(start.center - b.center, (Vector3)visible.localToWorldMatrix.GetColumn(3));
                // Disabled and enabled again during the frame: its live placement.
                b.enabled = false;
                b.enabled = true;
                Assert.Equal(b.bounds, b.Drawn.Bounds);
            }
            finally
            {
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void CurrentlyRenderingProbeReflectsBlackDuringCaptureWithoutAffectingScriptQueries()
        {
            var made = new List<GameObject>();
            var prevRendering = ReflectionProbe.s_Rendering;
            RenderTexture rt = null;
            try
            {
                var a = Probe("Solo", Vector3.zero, made);
                rt = new RenderTexture(16, 16, 0, RenderTextureFormat.ARGB32) { dimension = TextureDimension.Cube };
                a.realtimeTexture = rt;
                var bounds = new Bounds(Vector3.zero, Vector3.one);
                var meshGo = new GameObject("Box");
                made.Add(meshGo);
                using (new BuiltinPathTable().Default(10202, "Cube.fbx", "Cube", 43))
                    meshGo.AddComponent<MeshFilter>().sharedMesh = Resources.GetBuiltinResource<Mesh>("Cube.fbx");
                var renderer = meshGo.AddComponent<MeshRenderer>();
                renderer.reflectionProbeUsage = ReflectionProbeUsage.BlendProbes;

                var camGo = new GameObject("Cam");
                made.Add(camGo);
                camGo.transform.position = new Vector3(0f, 0f, -5f);
                var cam = camGo.AddComponent<Camera>();
                cam.pixelRect = new Rect(0f, 0f, 64f, 64f);
                Assert.True(cam.TryGetCullingParameters(out var cullParams));

                int specCube0 = Shader.PropertyToID("unity_SpecCube0");
                ReflectionProbe.BeginFrame();

                var beforeProps = ReflectionProbe.Apply(renderer, null, srp: true);
                Assert.NotNull(beforeProps);
                Assert.Same(rt, beforeProps[specCube0]);
                var ctx = ScriptableRenderContext.Begin(new List<Camera> { cam });
                try
                {
                    var beforeCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, beforeCull.visibleReflectionProbes.Length);
                    Assert.Same(rt, beforeCull.visibleReflectionProbes[0].texture);

                    // While capturing its own faces, the probe still owns its box (so draws do not
                    // fall back to the skybox reflection), but draws and SRP culling bind
                    // ReflectionProbe.Black instead of the probe's previous cube.
                    ReflectionProbe.s_Rendering = a;
                    Assert.Same(rt, a.texture);
                    var duringBounds = ReflectionProbe.Apply(bounds, ReflectionProbeUsage.BlendProbes, null, srp: true);
                    Assert.NotNull(duringBounds);
                    Assert.Same(ReflectionProbe.Black, duringBounds[specCube0]);
                    var duringRenderer = ReflectionProbe.Apply(renderer, null, srp: true);
                    Assert.NotNull(duringRenderer);
                    Assert.Same(ReflectionProbe.Black, duringRenderer[specCube0]);
                    var duringCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, duringCull.visibleReflectionProbes.Length);
                    Assert.Same(ReflectionProbe.Black, duringCull.visibleReflectionProbes[0].texture);

                    ReflectionProbe.s_Rendering = null;
                    var afterRenderer = ReflectionProbe.Apply(renderer, null, srp: true);
                    Assert.NotNull(afterRenderer);
                    Assert.Same(rt, afterRenderer[specCube0]);
                    var afterCull = ctx.Cull(ref cullParams);
                    Assert.Equal(1, afterCull.visibleReflectionProbes.Length);
                    Assert.Same(rt, afterCull.visibleReflectionProbes[0].texture);
                }
                finally
                {
                    Unbound.Runtime.Culling.EndRender();
                }
            }
            finally
            {
                ReflectionProbe.s_Rendering = prevRendering;
                if (rt != null) Object.DestroyImmediate(rt);
                foreach (var go in made) Object.DestroyImmediate(go);
            }
        }
    }
}
