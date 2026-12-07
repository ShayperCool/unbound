using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>The instance matrix precomputed realtime GI makes the automatic charts of a
    /// renderer with Optimize Realtime UVs from, and what it refuses before they are made
    /// (docs/REALTIME_GI.md, Automatic charts).</summary>
    public class RealtimeGIAutomaticChartsTests
    {
        static Mesh Plate(bool normals = true)
        {
            var mesh = new Mesh
            {
                vertices = new[] { new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(1f, 0f, 1f), new Vector3(0f, 0f, 1f) },
                triangles = new[] { 0, 2, 1, 0, 3, 2 },
            };
            if (normals) mesh.normals = new[] { Vector3.up, Vector3.up, Vector3.up, Vector3.up };
            return mesh;
        }

        static float F(uint bits) => BitConverter.UInt32BitsToSingle(bits);

        static Quaternion Q(uint x, uint y, uint z, uint w) => new Quaternion(F(x), F(y), F(z), F(w));

        static Vector3 V(uint x, uint y, uint z) => new Vector3(F(x), F(y), F(z));

        static GameObject Node(string name, Quaternion rotation, Vector3 scale, List<Object> made, Transform parent = null)
        {
            var go = new GameObject(name);
            made.Add(go);
            if (parent != null) go.transform.SetParent(parent, false);
            // As a scene file gives them: the serialized values, not normalized again.
            go.transform.m_LocalRotation = rotation;
            go.transform.localScale = scale;
            return go;
        }

        static MeshRenderer Make(string name, Mesh mesh, Quaternion rotation, Vector3 scale, List<Object> made)
        {
            var go = Node(name, rotation, scale, made);
            go.AddComponent<MeshFilter>().sharedMesh = mesh;
            return go.AddComponent<MeshRenderer>();
        }

        static void AssertBits(uint[] expected, float[] actual)
        {
            Assert.Equal(9, actual.Length);
            var bits = Array.ConvertAll(actual, BitConverter.SingleToUInt32Bits);
            Assert.Equal(expected, bits);
        }

        /// <summary>The transforms of tests/projects/realtimegi RoomTurned and the matrices whose
        /// positions and normals are the Editor's cached precompute input to the last bit. (A
        /// cube of 0.35 turned 25 degrees about Y has the matrix of an unturned one, and the
        /// two share their charts.)</summary>
        [Fact]
        public void TheInstanceMatrixIsTheEditorsToTheLastBit()
        {
            var made = new List<Object>();
            try
            {
                // A slab turned 30 degrees about Y: the rotation is taken out exactly.
                var slab = Node("SlabTurned", Q(0, 0x3e8483ef, 0, 0x3f7746eb), V(0x3fa66666, 0x3e4ccccd, 0x3f666666), made);
                AssertBits(new uint[] { 0x3fa66666, 0, 0, 0, 0x3e4ccccd, 0, 0, 0, 0x3f666666 }, RealtimeGI.WorldScale(slab.transform));
                // A box turned (20, 40, 10): rounding in the last digits off the diagonal.
                var box = Node("BoxTurned", Q(0x3e44845a, 0x3ea48423, 0x3cb00c30, 0x3f6d548d), V(0x3f333333, 0x3f000000, 0x3f19999a), made);
                AssertBits(new uint[] { 0x3f333333, 0x32400000, 0xb3000000, 0, 0x3f000000, 0x31c00000, 0xb3000000, 0xb1800000, 0x3f19999a },
                    RealtimeGI.WorldScale(box.transform));
                // A box turned 10 degrees about X under a parent turned 45 about Y and scaled 1.5.
                var pivot = Node("Pivot", Q(0, 0x3ec3ef16, 0, 0x3f6c835e), V(0x3fc00000, 0x3fc00000, 0x3fc00000), made);
                var child = Node("Child", Q(0x3db27eb5, 0, 0, 0x3f7f069e), V(0x3f000000, 0x3e99999a, 0x3ecccccd), made, pivot.transform);
                AssertBits(new uint[] { 0x3f400000, 0x32000000, 0, 0xb2000000, 0x3ee66667, 0x31800000, 0, 0, 0x3f19999a },
                    RealtimeGI.WorldScale(child.transform));
                // Not turned: the scale alone.
                var level = Node("Level", Quaternion.identity, new Vector3(2f, 3f, 0.5f), made);
                AssertBits(new uint[] { 0x40000000, 0, 0, 0, 0x40400000, 0, 0, 0, 0x3f000000 }, RealtimeGI.WorldScale(level.transform));
                var shared = Node("SharedTurned", Q(0, 0x3e5da259, 0, 0x3f79ee89), V(0x3eb33333, 0x3eb33333, 0x3eb33333), made);
                AssertBits(new uint[] { 0x3eb33333, 0, 0, 0, 0x3eb33333, 0, 0, 0, 0x3eb33333 }, RealtimeGI.WorldScale(shared.transform));
                // The same rotation with a scale of 0.45 leaves rounding off the diagonal.
                var unshared = Node("Turned", Q(0, 0x3e5da259, 0, 0x3f79ee89), V(0x3ee66666, 0x3ee66666, 0x3ee66666), made);
                AssertBits(new uint[] { 0x3ee66665, 0, 0x32800000, 0, 0x3ee66666, 0, 0xb2800000, 0, 0x3ee66665 }, RealtimeGI.WorldScale(unshared.transform));
            }
            finally
            {
                foreach (var o in made) Object.DestroyImmediate(o);
            }
        }

        /// <summary>Renderers of one mesh and chart settings whose instance matrices agree to
        /// thousandths share one geometry in the precompute, made from one of their matrices:
        /// such groups are found when the matrices are not the same to the last bit, and their
        /// renderers are refused only when the layouts made from the matrices differ.</summary>
        [Fact]
        public void RenderersSharingARoundedMatrixAreGrouped()
        {
            var made = new List<Object>();
            try
            {
                var plate = Plate();
                var other = Plate();
                made.Add(plate);
                made.Add(other);
                var boxScale = V(0x3f333333, 0x3f000000, 0x3f19999a);
                var boxTurned = Make("BoxTurned", plate, Q(0x3e44845a, 0x3ea48423, 0x3cb00c30, 0x3f6d548d), boxScale, made);
                var boxFlat = Make("BoxFlat", plate, Quaternion.identity, boxScale, made);
                // Turned 25 degrees with a scale of 0.35: the very matrix of an unturned one.
                var small = V(0x3eb33333, 0x3eb33333, 0x3eb33333);
                var sharedTurned = Make("SharedTurned", plate, Q(0, 0x3e5da259, 0, 0x3f79ee89), small, made);
                var sharedFlat = Make("SharedFlat", plate, Quaternion.identity, small, made);
                // A scale of 2.1, and one of 0.3 under a parent of 7: a unit in the last place apart.
                var root = Make("Root", other, Quaternion.identity, new Vector3(2.1f, 2.1f, 2.1f), made);
                var holder = Node("Holder", Quaternion.identity, new Vector3(7f, 7f, 7f), made);
                var nested = Make("Nested", other, Quaternion.identity, new Vector3(0.3f, 0.3f, 0.3f), made);
                nested.transform.SetParent(holder.transform, false);
                // Other settings make another geometry, and a renderer that keeps its mesh's charts none.
                var finer = Make("Finer", plate, Quaternion.identity, boxScale, made);
                finer.m_AutoUVMaxDistance = 0.25f;
                var kept = Make("Kept", plate, Quaternion.identity, boxScale, made);
                kept.m_PreserveUVs = true;

                var groups = RealtimeGI.SharedGroups(new Renderer[] { boxTurned, boxFlat, sharedTurned, sharedFlat, root, nested, finer, kept, null });
                Assert.Equal(2, groups.Count);
                Assert.Contains(groups, g => g.Count == 2 && g.Contains(boxTurned) && g.Contains(boxFlat));
                Assert.Contains(groups, g => g.Count == 2 && g.Contains(root) && g.Contains(nested));
                Assert.Empty(RealtimeGI.SharedGroups(new Renderer[] { boxTurned, finer }));

                // Layouts a few units in their last place apart agree; others do not.
                var a = new[] { 0.25f, 0.5f, 0.75f, 0.125f };
                var b = new[] { 0.25000003f, 0.5f, 0.75f, 0.12500001f };
                var c = new[] { 0.25f, 0.5f, 0.5f, 0.125f };
                Assert.True(RealtimeGI.LayoutsAgree(new[] { a, b }));
                Assert.False(RealtimeGI.LayoutsAgree(new[] { a, b, c }));
                Assert.False(RealtimeGI.LayoutsAgree(new[] { a, new[] { 0.25f } }));
            }
            finally
            {
                foreach (var o in made) Object.DestroyImmediate(o);
            }
        }

        [Fact]
        public void WhatIsNotMeasuredIsRefused()
        {
            var made = new List<Object>();
            var none = new Dictionary<Renderer, string>();
            try
            {
                var plate = Plate();
                var bare = Plate(normals: false);
                made.Add(plate);
                made.Add(bare);

                // Mirrored and zero scales (direct and nested) are measured (tests/projects/realtimegi
                // RoomEdge) and accepted; non-finite scale is refused.
                var mirrored = Make("Mirrored", plate, Quaternion.identity, new Vector3(-1f, 1f, 1f), made);
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(mirrored, plate, none));
                var flat = Make("Flat", plate, Quaternion.identity, new Vector3(1f, 0f, 1f), made);
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(flat, plate, none));
                var nanScale = Make("NanScale", plate, Quaternion.identity, Vector3.one, made);
                nanScale.transform.m_LocalScale = new Vector3(float.NaN, 1f, 1f);
                Assert.Contains("non-finite scale", RealtimeGI.AutomaticChartsRefusal(nanScale, plate, none));

                var mirror = Node("Mirror", Quaternion.Euler(0f, 45f, 0f), new Vector3(-1f, 1f, 1f), made);
                var twice = Make("Twice", plate, Quaternion.Euler(10f, 0f, 0f), new Vector3(-1f, 1f, 1f), made);
                twice.transform.SetParent(mirror.transform, false);
                Assert.True(twice.transform.lossyScale.x > 0f);
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(twice, plate, none));

                // A zero scale on an ancestor is accepted; a non-finite scale on an ancestor is refused.
                var zeroParent = Node("ZeroParent", Quaternion.identity, new Vector3(0f, 1f, 1f), made);
                var underZero = Make("UnderZero", plate, Quaternion.identity, Vector3.one, made);
                underZero.transform.SetParent(zeroParent.transform, false);
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(underZero, plate, none));

                var infParent = Node("InfParent", Quaternion.identity, Vector3.one, made);
                infParent.transform.m_LocalScale = new Vector3(float.PositiveInfinity, 1f, 1f);
                var underInf = Make("UnderInf", plate, Quaternion.identity, Vector3.one, made);
                underInf.transform.SetParent(infParent.transform, false);
                Assert.Contains("non-finite scale", RealtimeGI.AutomaticChartsRefusal(underInf, plate, none));

                var unlit = Make("Unlit", bare, Quaternion.identity, Vector3.one, made);
                Assert.Contains("no normals", RealtimeGI.AutomaticChartsRefusal(unlit, bare, none));

                // Finite Max Angle > 0 (including > 180) is accepted (RoomEdge: 90, 120, 200, 270, 360);
                // non-finite Max Angle is refused by AutomaticChartsRefusal (NaN/<=0 skip auto charts).
                var wide = Make("Wide", plate, Quaternion.identity, Vector3.one, made);
                wide.m_AutoUVMaxAngle = 90f;
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = 120f;
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = 180f;
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = 200f;
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = 360f;
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = float.PositiveInfinity;
                Assert.Contains("non-finite Max Angle", RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                wide.m_AutoUVMaxAngle = float.NaN;
                Assert.Contains("non-finite Max Angle", RealtimeGI.AutomaticChartsRefusal(wide, plate, none));
                Assert.False(RealtimeGI.MakesAutomaticCharts(wide));
                wide.m_AutoUVMaxAngle = -10f;
                Assert.False(RealtimeGI.MakesAutomaticCharts(wide));

                // A turned renderer is made.
                var turned = Make("Turned", plate, Quaternion.Euler(20f, 40f, 10f), new Vector3(2f, 3f, 0.5f), made);
                Assert.Null(RealtimeGI.AutomaticChartsRefusal(turned, plate, none));
                Assert.True(RealtimeGI.MakesAutomaticCharts(turned));
                // With a limit of zero the precompute keeps the mesh's charts, as with Preserve
                // UVs (RoomTurned, StepNoDistance).
                turned.m_AutoUVMaxDistance = 0f;
                Assert.False(RealtimeGI.MakesAutomaticCharts(turned));
                turned.m_AutoUVMaxDistance = 0.5f;
                turned.m_AutoUVMaxAngle = 0f;
                Assert.False(RealtimeGI.MakesAutomaticCharts(turned));
                turned.m_AutoUVMaxAngle = 89f;
                turned.m_PreserveUVs = true;
                Assert.False(RealtimeGI.MakesAutomaticCharts(turned));
            }
            finally
            {
                foreach (var o in made) Object.DestroyImmediate(o);
            }
        }

        [Fact]
        public void GIMaterialImagesRunsPointPassBeforeFilledAndWireframeOnVulkanAndRestoresFlags()
        {
            bool savedWireframe = GL.wireframe;
            bool savedPoint = GfxStream.HasGlFlag(GfxStream.CameraPointMode);
            try
            {
                // On Vulkan: vertex point pass runs first, then filled, then wireframe, and flags restore.
                GL.wireframe = true;
                GfxStream.SetGlFlag(GfxStream.CameraPointMode, false);
                var vulkanPasses = new List<(bool point, bool wireframe)>();
                GIMaterialImages.RunPasses(vertexPointPass: true, () =>
                    vulkanPasses.Add((GfxStream.HasGlFlag(GfxStream.CameraPointMode), GL.wireframe)));
                Assert.Equal(new[] { (true, false), (false, false), (false, true) }, vulkanPasses);
                Assert.False(GfxStream.HasGlFlag(GfxStream.CameraPointMode));
                Assert.True(GL.wireframe);

                // On OpenGL Core: filled then wireframe only, without setting CameraPointMode.
                GL.wireframe = false;
                var glPasses = new List<(bool point, bool wireframe)>();
                GIMaterialImages.RunPasses(vertexPointPass: false, () =>
                    glPasses.Add((GfxStream.HasGlFlag(GfxStream.CameraPointMode), GL.wireframe)));
                Assert.Equal(new[] { (false, false), (false, true) }, glPasses);
                Assert.False(GfxStream.HasGlFlag(GfxStream.CameraPointMode));
                Assert.False(GL.wireframe);

                // If the point pass throws, finally clears CameraPointMode and restores GL.wireframe.
                GL.wireframe = true;
                Assert.Throws<InvalidOperationException>(() =>
                    GIMaterialImages.RunPasses(vertexPointPass: true, () => throw new InvalidOperationException("boom")));
                Assert.False(GfxStream.HasGlFlag(GfxStream.CameraPointMode));
                Assert.True(GL.wireframe);
            }
            finally
            {
                GfxStream.SetGlFlag(GfxStream.CameraPointMode, savedPoint);
                GL.wireframe = savedWireframe;
            }
        }
    }
}
