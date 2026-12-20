using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class CanvasOrderTests
    {
        static Canvas Overlay(string name, float z, int order)
        {
            var parent = new GameObject(name + " screen");
            parent.transform.localPosition = new Vector3(0, 0, z);
            var go = new GameObject(name, typeof(RectTransform));
            go.transform.SetParent(parent.transform, false);
            var canvas = go.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            canvas.sortingOrder = order;
            return canvas;
        }

        [Fact]
        public void OverlayLayoutResetsInheritedDepthBeforeSorting()
        {
            // Native canvaslifecycle transformParent.0.mode resets overlay world Z to zero,
            // compensating for the ordinary parent's depth in local Z. Parent depth therefore
            // cannot decide which overlay draws last; an explicit sorting order still does.
            var near = Overlay("near", 100f, -2);
            var far = Overlay("far", 500f, -2);
            var above = Overlay("above", 900f, 0);
            try
            {
                Assert.Equal(0f, near.transform.position.z);
                Assert.Equal(0f, far.transform.position.z);
                Assert.Equal(0f, above.transform.position.z);
                Assert.Equal(-100f, near.transform.localPosition.z);
                Assert.Equal(-500f, far.transform.localPosition.z);
                Assert.Equal(-900f, above.transform.localPosition.z);
                var order = CanvasSystem.OverlayCanvases();
                Assert.True(order.IndexOf(near) < order.IndexOf(above));
                Assert.True(order.IndexOf(far) < order.IndexOf(above));
            }
            finally
            {
                foreach (var c in new[] { near, far, above })
                    Object.DestroyImmediate(c.transform.parent.gameObject);
            }
        }

        [Fact]
        public void EveryCanvasRendererHasADepthDrawnOrNot()
        {
            // The 6000.0 Editor gives each renderer of an active object its depth in hierarchy
            // order, with no mesh or material too: an invisible raycast target (a Graphic that
            // never makes its mesh) is hit by the GraphicRaycaster, which skips depth -1.
            var canvas = Overlay("depths", 0f, 0);
            var bare = new GameObject("bare", typeof(RectTransform), typeof(CanvasRenderer));
            bare.transform.SetParent(canvas.transform, false);
            var second = new GameObject("second", typeof(RectTransform), typeof(CanvasRenderer));
            second.transform.SetParent(canvas.transform, false);
            second.GetComponent<CanvasRenderer>().cull = true;
            CanvasSystem.UpdateDepths();
            int a = bare.GetComponent<CanvasRenderer>().absoluteDepth;
            int b = second.GetComponent<CanvasRenderer>().absoluteDepth;
            Assert.True(a >= 0 && b == a + 1, $"{a}, {b}");
            Object.DestroyImmediate(canvas.transform.parent.gameObject);
        }

        [Fact]
        public void ANestedCanvasReportsItsRootsModeAndCamera()
        {
            // Measured: a canvas saved as World Space, put under a Screen Space - Camera canvas,
            // answers the root's mode and camera (its GraphicRaycaster casts with them).
            var camera = new GameObject("ui camera").AddComponent<Camera>();
            var root = new GameObject("root", typeof(RectTransform)).AddComponent<Canvas>();
            root.renderMode = RenderMode.ScreenSpaceCamera;
            root.worldCamera = camera;
            root.planeDistance = 7;
            var nested = new GameObject("nested", typeof(RectTransform)).AddComponent<Canvas>();
            nested.renderMode = RenderMode.WorldSpace;
            Assert.Equal(RenderMode.WorldSpace, nested.renderMode);
            nested.transform.SetParent(root.transform, false);
            Assert.Equal(RenderMode.ScreenSpaceCamera, nested.renderMode);
            Assert.Same(camera, nested.worldCamera);
            Assert.Equal(7, nested.planeDistance);
            Object.DestroyImmediate(root.gameObject);
            Object.DestroyImmediate(camera.gameObject);
        }

        [Fact]
        public void AVertexStreamSplitsIntoATriangleList()
        {
            // Measured: indices are each vertex in order, whatever the count.
            var verts = new System.Collections.Generic.List<UIVertex>();
            for (int i = 0; i < 6; i++) verts.Add(new UIVertex { position = new Vector3(i, 0, 0) });
            var positions = new System.Collections.Generic.List<Vector3>();
            var indices = new System.Collections.Generic.List<int>();
            CanvasRenderer.SplitUIVertexStreams(verts, positions, new System.Collections.Generic.List<Color32>(),
                new System.Collections.Generic.List<Vector4>(), new System.Collections.Generic.List<Vector4>(),
                new System.Collections.Generic.List<Vector4>(), new System.Collections.Generic.List<Vector4>(),
                new System.Collections.Generic.List<Vector3>(), new System.Collections.Generic.List<Vector4>(), indices);
            Assert.Equal(new[] { 0, 1, 2, 3, 4, 5 }, indices);
            Assert.Equal(6, positions.Count);
        }

        [Fact]
        public void ANestedCanvasWithoutOverrideAnswersItsSortingSourcesOrder()
        {
            // Measured: a nested canvas that does not override sorting answers the order of the
            // canvas it draws with; its own shows once it overrides.
            var root = new GameObject("root", typeof(RectTransform)).AddComponent<Canvas>();
            root.sortingOrder = 3;
            var mid = new GameObject("mid", typeof(RectTransform)).AddComponent<Canvas>();
            mid.transform.SetParent(root.transform, false);
            mid.overrideSorting = true;
            mid.sortingOrder = 21;
            var leaf = new GameObject("leaf", typeof(RectTransform)).AddComponent<Canvas>();
            leaf.sortingOrder = 20;
            leaf.transform.SetParent(mid.transform, false);
            Assert.Equal(21, leaf.sortingOrder);
            leaf.overrideSorting = true;
            Assert.Equal(20, leaf.sortingOrder);
            Object.DestroyImmediate(root.gameObject);
        }

        [Fact]
        public void MeasuredRenderOrderFollowsModeSortingOrderAndReverseCreationOrder()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var cam = new GameObject("cro cam").AddComponent<Camera>();
            var oa = Overlay("oa", 0f, 0);
            var ob = Overlay("ob", 0f, 0);
            var oc = Overlay("oc", 0f, -3);
            var nPlain = new GameObject("nPlain", typeof(RectTransform)).AddComponent<Canvas>();
            nPlain.transform.SetParent(oa.transform, false);
            var sc = new GameObject("sc", typeof(RectTransform)).AddComponent<Canvas>();
            sc.renderMode = RenderMode.ScreenSpaceCamera;
            sc.worldCamera = cam;
            var w = new GameObject("w", typeof(RectTransform)).AddComponent<Canvas>();
            w.renderMode = RenderMode.WorldSpace;
            var dis = Overlay("dis", 0f, 0);
            dis.enabled = false;
            try
            {
                // Active sorting canvases (5): oc(0) < ob(1) < oa(2) < sc(3) < w(4); non-sorting/disabled get 5.
                Assert.Equal(0, oc.renderOrder);
                Assert.Equal(1, ob.renderOrder);
                Assert.Equal(2, oa.renderOrder);
                Assert.Equal(3, sc.renderOrder);
                Assert.Equal(4, w.renderOrder);
                Assert.Equal(5, nPlain.renderOrder);
                Assert.Equal(5, dis.renderOrder);

                // OverlayCanvases draws in renderOrder ascending (highest renderOrder drawn last, on top).
                var overlay = CanvasSystem.OverlayCanvases();
                Assert.Equal(new[] { oc, ob, oa }, overlay);

                // Disable and re-enable oa keeps its creation order above ob.
                oa.enabled = false;
                Assert.Equal(4, oa.renderOrder);
                Assert.Equal(1, ob.renderOrder);
                oa.enabled = true;
                Assert.Equal(2, oa.renderOrder);
                Assert.Equal(1, ob.renderOrder);

                // ScreenSpaceCamera sorts by planeDistance descending, then camera-space Z descending (nested offset),
                // then InstanceID ascending; WorldSpace sorts by InstanceID ascending.
                var scFar = new GameObject("scFar", typeof(RectTransform)).AddComponent<Canvas>();
                scFar.renderMode = RenderMode.ScreenSpaceCamera;
                scFar.worldCamera = cam;
                scFar.planeDistance = 200f;
                scFar.sortingOrder = 50;
                sc.planeDistance = 50f;
                sc.sortingOrder = -50;
                CanvasSystem.MarkLayoutDirty(sc);
                var w2 = new GameObject("w2", typeof(RectTransform)).AddComponent<Canvas>();
                w2.renderMode = RenderMode.WorldSpace;
                w2.sortingOrder = 50;
                w.sortingOrder = -50;
                var camB = new GameObject("camB").AddComponent<Camera>();
                camB.transform.position = new Vector3(0f, 0f, 5f);
                var scZ = new GameObject("scZ", typeof(RectTransform)).AddComponent<Canvas>();
                scZ.renderMode = RenderMode.ScreenSpaceCamera;
                scZ.worldCamera = camB;
                scZ.planeDistance = 50f;
                CanvasSystem.MarkLayoutDirty(scZ);
                var scNestFar = new GameObject("scNestFar", typeof(RectTransform)).AddComponent<Canvas>();
                scNestFar.transform.SetParent(sc.transform, false);
                scNestFar.overrideSorting = true;
                scNestFar.transform.localPosition = new Vector3(0f, 0f, 50f);
                var scNestNear = new GameObject("scNestNear", typeof(RectTransform)).AddComponent<Canvas>();
                scNestNear.transform.SetParent(sc.transform, false);
                scNestNear.overrideSorting = true;
                scNestNear.transform.localPosition = new Vector3(0f, 0f, -50f);
                try
                {
                    Assert.True(scFar.renderOrder < sc.renderOrder);
                    Assert.True(w2.renderOrder < w.renderOrder);
                    // Equal planeDistance (50) and equal camera-space depth (50): scZ (newer ID) < sc even after cam moves.
                    Assert.True(scZ.renderOrder < sc.renderOrder);
                    cam.transform.position = new Vector3(0f, 0f, 15f);
                    CanvasSystem.DriveRootRects();
                    Assert.True(scZ.renderOrder < sc.renderOrder);
                    // Nested overriding canvases break equal planeDistance by camera-space Z descending (scNestFar < sc < scNestNear).
                    Assert.True(scNestFar.renderOrder < sc.renderOrder);
                    Assert.True(sc.renderOrder < scNestNear.renderOrder);
                    // Moving scNestFar in front of scNestNear refreshes renderOrder on DriveRootRects (EarlyUpdate).
                    scNestFar.transform.localPosition = new Vector3(0f, 0f, -100f);
                    CanvasSystem.DriveRootRects();
                    Assert.True(scNestNear.renderOrder < scNestFar.renderOrder);
                    // Root planeDistance is primary over nested camera-space depth (scZ pd=60 < scNestFar under sc pd=50).
                    scNestFar.transform.localPosition = new Vector3(0f, 0f, 500f);
                    scZ.planeDistance = 60f;
                    CanvasSystem.DriveRootRects();
                    Assert.True(scZ.renderOrder < scNestFar.renderOrder);
                    cam.transform.position = Vector3.zero;
                    CanvasSystem.DriveRootRects();
                }
                finally
                {
                    Object.DestroyImmediate(scFar.gameObject);
                    Object.DestroyImmediate(w2.gameObject);
                    Object.DestroyImmediate(scZ.gameObject);
                    Object.DestroyImmediate(scNestFar.gameObject);
                    Object.DestroyImmediate(scNestNear.gameObject);
                    Object.DestroyImmediate(camB.gameObject);
                }

                // sortingLayerID setter is ignored on ScreenSpaceOverlay, ScreenSpaceCamera with null camera,
                // and non-overriding nested canvases; validates known layers on ScreenSpaceCamera; preserves stored ID across mode switches.
                SortingLayer.s_Layers.Add(("TestLayer1001", 1001, false));
                try
                {
                    oa.sortingLayerID = 1001;
                    Assert.Equal(0, oa.sortingLayerID);
                    var nCamPlain = new GameObject("nCamPlain", typeof(RectTransform)).AddComponent<Canvas>();
                    nCamPlain.transform.SetParent(sc.transform, false);
                    nCamPlain.sortingLayerID = 1001;
                    nCamPlain.overrideSorting = true;
                    Assert.Equal(0, nCamPlain.sortingLayerID);
                    Object.DestroyImmediate(nCamPlain.gameObject);
                    var scNull = new GameObject("scNull", typeof(RectTransform)).AddComponent<Canvas>();
                    scNull.renderMode = RenderMode.ScreenSpaceCamera;
                    scNull.sortingLayerID = 1001;
                    scNull.worldCamera = cam;
                    Assert.Equal(0, scNull.sortingLayerID);
                    Object.DestroyImmediate(scNull.gameObject);
                    sc.sortingLayerID = 1001;
                    Assert.Equal(1001, sc.sortingLayerID);
                    sc.sortingLayerID = 999999;
                    Assert.Equal(0, sc.sortingLayerID);
                    sc.sortingLayerID = 1001;
                    sc.renderMode = RenderMode.ScreenSpaceOverlay;
                    Assert.Equal(1001, sc.sortingLayerID);
                    sc.sortingLayerID = 0;
                    Assert.Equal(1001, sc.sortingLayerID);
                    sc.renderMode = RenderMode.ScreenSpaceCamera;
                }
                finally
                {
                    SortingLayer.s_Layers.RemoveAll(l => l.Id == 1001);
                }

                // Disabled nested canvas disconnects from its parent so overriding children inherit from it.
                var mid = new GameObject("mid", typeof(RectTransform)).AddComponent<Canvas>();
                mid.transform.SetParent(oa.transform, false);
                var child = new GameObject("child", typeof(RectTransform)).AddComponent<Canvas>();
                child.transform.SetParent(mid.transform, false);
                child.overrideSorting = true;
                mid.enabled = false;
                Assert.True(mid.isRootCanvas);
                Assert.Same(mid, mid.rootCanvas);
                Assert.Same(mid, child.rootCanvas);
                Assert.Equal(RenderMode.WorldSpace, child.renderMode);

                // Destroying a ScreenSpaceCamera canvas's camera moves it immediately into the Overlay group.
                Object.DestroyImmediate(cam.gameObject);
                Assert.Equal(RenderMode.ScreenSpaceOverlay, sc.renderMode);
                Assert.Equal(0, sc.renderOrder); // sc(so=-50) < oc(so=-3) < ob(so=0) < oa(so=0)
                Assert.Contains(sc, CanvasSystem.OverlayCanvases());
            }
            finally
            {
                Object.DestroyImmediate(oa.transform.parent.gameObject);
                Object.DestroyImmediate(ob.transform.parent.gameObject);
                Object.DestroyImmediate(oc.transform.parent.gameObject);
                Object.DestroyImmediate(dis.transform.parent.gameObject);
                Object.DestroyImmediate(sc.gameObject);
                Object.DestroyImmediate(w.gameObject);
                if (cam != null) Object.DestroyImmediate(cam.gameObject);
            }
        }

        [Fact]
        public void UnmeasuredReleaseKeepsLegacyOverlayOrderAndParentInheritance()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var oa = Overlay("oa_u", 0f, 0);
            var ob = Overlay("ob_u", 0f, 0);
            var mid = new GameObject("mid_u", typeof(RectTransform)).AddComponent<Canvas>();
            mid.transform.SetParent(oa.transform, false);
            var child = new GameObject("child_u", typeof(RectTransform)).AddComponent<Canvas>();
            child.transform.SetParent(mid.transform, false);
            child.overrideSorting = true;
            mid.enabled = false;
            try
            {
                var overlay = CanvasSystem.OverlayCanvases();
                Assert.True(overlay.IndexOf(oa) < overlay.IndexOf(ob));
                Assert.True(oa.renderOrder < ob.renderOrder);
                Assert.False(mid.isRootCanvas);
                Assert.Same(oa, child.rootCanvas);
                oa.sortingLayerID = 1001;
                Assert.Equal(1001, oa.sortingLayerID);
            }
            finally
            {
                Object.DestroyImmediate(oa.transform.parent.gameObject);
                Object.DestroyImmediate(ob.transform.parent.gameObject);
            }
        }

        [Fact]
        public void WorldSpaceCanvasQueueFilterAndFrustumCullingInvalidateOnMaterialAndTransformChanges()
        {
            var camGo = new GameObject("ws_cull_cam");
            var cam = camGo.AddComponent<Camera>();
            cam.transform.position = Vector3.zero;
            cam.transform.rotation = Quaternion.identity; // looks along +Z
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 100f;
            cam.fieldOfView = 60f;
            cam.aspect = 16f / 9f;

            var parentGo = new GameObject("ws_cull_parent");
            parentGo.transform.position = new Vector3(0f, 0f, 10f); // in front of camera
            var canvasGo = new GameObject("ws_cull_canvas", typeof(RectTransform));
            canvasGo.transform.SetParent(parentGo.transform, false);
            var canvas = canvasGo.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.WorldSpace;
            var cr = canvasGo.AddComponent<CanvasRenderer>();
            var mesh = new Mesh();
            mesh.vertices = new[]
            {
                new Vector3(-1f, -1f, 0f),
                new Vector3(1f, -1f, 0f),
                new Vector3(1f, 1f, 0f),
                new Vector3(-1f, 1f, 0f),
            };
            mesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            mesh.RecalculateBounds();
            var shader = UnityEditor.ShaderUtil.CreateShaderAsset("Shader \"Tests/WorldSpaceCullUi\" { SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { } } }");
            var mat = new Material(shader);
            mat.renderQueue = 3000;
            cr.SetMesh(mesh);
            cr.materialCount = 1;
            cr.SetMaterial(mat, 0);

            var ctx = new FrameBuilder.CameraContext
            {
                Camera = cam,
                Position = cam.transform.position,
                Forward = cam.transform.forward,
                View = cam.worldToCameraMatrix,
                Projection = cam.projectionMatrix,
                CullingMask = cam.cullingMask,
                CanvasCopies = 1,
            };
            var draws = new System.Collections.Generic.List<FrameBuilder.DrawItem>();
            try
            {
                // First collection populates the cached queue range (3000..3000) and world bounds.
                CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 2501, 5000, ~0);
                Assert.Single(draws);

                // Opaque queue range (0..2500) must skip the transparent WorldSpace canvas.
                Assert.False(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 0, 2500, ~0));
                Assert.True(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 2501, 5000, ~0));

                // Control 1: changing material.renderQueue to opaque (2000) invalidates the cache.
                mat.renderQueue = 2000;
                Assert.True(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 0, 2500, ~0));
                draws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 0, 2500, ~0);
                Assert.Single(draws);
                Assert.False(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 2501, 5000, ~0));

                // Control 1b: CopyPropertiesFromMaterial changing m_CustomRenderQueue also invalidates the cache.
                var transparentDonor = new Material(shader) { renderQueue = 3000 };
                try
                {
                    mat.CopyPropertiesFromMaterial(transparentDonor);
                    Assert.True(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 2501, 5000, ~0));
                    draws.Clear();
                    CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 2501, 5000, ~0);
                    Assert.Single(draws);
                    Assert.False(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 0, 2500, ~0));
                }
                finally
                {
                    Object.DestroyImmediate(transparentDonor);
                }

                // Move parent Transform behind the camera (-Z).

                parentGo.transform.position = new Vector3(0f, 0f, -20f);
                // After moving behind the camera, the first pass refreshes bounds and then frustum-culls it.
                draws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 2501, 5000, ~0);
                Assert.False(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 2501, 5000, ~0));
                draws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 2501, 5000, ~0);
                Assert.Empty(draws);

                // Control 2: moving the plain parent Transform back in front of the camera invalidates bounds.
                parentGo.transform.position = new Vector3(0f, 0f, 12f);
                Assert.True(CanvasSystem.Instance.HasActiveCameraDraws(ctx, 2501, 5000, ~0));
                draws.Clear();
                CanvasSystem.Instance.CollectCameraDraws(ctx, draws, 2501, 5000, ~0);
                Assert.Single(draws);
            }
            finally
            {
                Object.DestroyImmediate(parentGo);
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(mesh);
                Object.DestroyImmediate(mat);
            }
        }
    }
}
