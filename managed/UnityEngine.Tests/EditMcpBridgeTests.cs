using System;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class EditMcpBridgeTests
    {
        static JsonDocument Exec(string tool, object arguments = null)
        {
            var payload = JsonSerializer.Serialize(new { tool, arguments = arguments ?? new { } });
            var raw = EditMcpBridge.Execute(Encoding.UTF8.GetBytes(payload));
            return JsonDocument.Parse(raw);
        }

        static void CleanupOpenScenes()
        {
            foreach (var scene in SceneRegistry.Loaded.ToArray())
            {
                if (scene == null || SceneRegistry.IsDontDestroyOnLoad(scene)) continue;
                foreach (var root in scene.Roots.ToArray())
                    if (root != null && !root.m_Destroyed) UnityEngine.Object.DestroyImmediate(root);
            }
            Selection.objects = Array.Empty<UnityEngine.Object>();
        }

        [Fact]
        public void HandlesDetectGenerationBumpAndDestruction()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var sceneDoc = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });
                Assert.True(sceneDoc.RootElement.GetProperty("ok").GetBoolean());

                using var created = Exec("gameobject_create", new { name = "HandleProbe", position = new[] { 1f, 2f, 3f } });
                Assert.True(created.RootElement.GetProperty("ok").GetBoolean());
                string handle = created.RootElement.GetProperty("result").GetProperty("id").GetString();
                Assert.StartsWith("go:", handle);

                using var tr = Exec("transform_get", new { id = handle });
                Assert.True(tr.RootElement.GetProperty("ok").GetBoolean());

                // Bump generation (as Play transition / domain reload / Single scene load does).
                EditorSession.BumpSessionGeneration();
                using var staleAfterBump = Exec("transform_get", new { id = handle });
                Assert.False(staleAfterBump.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("stale_object_handle", staleAfterBump.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Fresh object destroyed -> stale_object_handle.
                using var created2 = Exec("gameobject_create", new { name = "TempDelete" });
                string handle2 = created2.RootElement.GetProperty("result").GetProperty("id").GetString();
                using var deleted = Exec("gameobject_delete", new { id = handle2 });
                Assert.True(deleted.RootElement.GetProperty("ok").GetBoolean());

                using var staleAfterDelete = Exec("transform_get", new { id = handle2 });
                Assert.False(staleAfterDelete.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("stale_object_handle", staleAfterDelete.RootElement.GetProperty("error").GetProperty("code").GetString());
            }
            finally
            {
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void ComponentReorderAndValidationRejectBadPropertyWithoutPartialMutation()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var _ = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });
                using var go = Exec("gameobject_create", new { name = "OrderTarget" });
                string goId = go.RootElement.GetProperty("result").GetProperty("id").GetString();

                using var c1 = Exec("component_add", new { gameObjectId = goId, type = "BoxCollider" });
                using var c2 = Exec("component_add", new { gameObjectId = goId, type = "Rigidbody" });
                string c1Id = c1.RootElement.GetProperty("result").GetProperty("id").GetString();
                string c2Id = c2.RootElement.GetProperty("result").GetProperty("id").GetString();
                int idx2 = c2.RootElement.GetProperty("result").GetProperty("index").GetInt32();
                Assert.Equal(2, idx2);

                using var moved = Exec("component_reorder", new { id = c2Id, direction = "up" });
                Assert.True(moved.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, moved.RootElement.GetProperty("result").GetProperty("newIndex").GetInt32());

                // Undo restores original order.
                using var undone = Exec("undo", new { steps = 1 });
                Assert.True(undone.RootElement.GetProperty("ok").GetBoolean());

                // Invalid property path & type mismatch return structured errors without altering state.
                using var setGood = Exec("property_set", new { targetId = c1Id, propertyPath = "m_IsTrigger", value = true });
                Assert.True(setGood.RootElement.GetProperty("ok").GetBoolean());

                using var badPath = Exec("property_set", new { targetId = c1Id, propertyPath = "m_NonExistentField", value = 123 });
                Assert.False(badPath.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badPath.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badType = Exec("property_set", new { targetId = c1Id, propertyPath = "m_IsTrigger", value = "not_a_bool" });
                Assert.False(badType.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("type_mismatch", badType.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var readBack = Exec("property_get", new { targetId = c1Id, propertyPath = "m_IsTrigger" });
                Assert.True(readBack.RootElement.GetProperty("result").GetProperty("value").GetBoolean());
            }
            finally
            {
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void EditorCameraStateAndSessionCloseDirtyGuardWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var _ = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });
                using var setCam = Exec("editor_camera_set", new
                {
                    position = new[] { 3f, 6f, -9f },
                    fov = 50f,
                    orthographic = true,
                    orthographicSize = 7.5f,
                    showGrid = false,
                    showGizmos = true,
                });
                Assert.True(setCam.RootElement.GetProperty("ok").GetBoolean());
                var camRes = setCam.RootElement.GetProperty("result");
                Assert.Equal(50f, camRes.GetProperty("fov").GetSingle(), 3);
                Assert.True(camRes.GetProperty("orthographic").GetBoolean());
                Assert.False(camRes.GetProperty("showGrid").GetBoolean());

                // Dirty the open scene and verify session_close refuses without save/discard.
                using var created = Exec("gameobject_create", new { name = "DirtyObj" });
                Assert.True(created.RootElement.GetProperty("ok").GetBoolean());

                using var refused = Exec("session_close", new { });
                Assert.True(refused.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(refused.RootElement.GetProperty("result").GetProperty("closed").GetBoolean());
                Assert.True(refused.RootElement.GetProperty("result").GetProperty("refused").GetBoolean());
            }
            finally
            {
                CleanupOpenScenes();
                EditModeView.ShowGrid = true;
                EditModeView.ShowGizmos = true;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void PrimitiveMeshesAndCanvasComponentsSerializeCleanlyWithBuiltinReferences()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var _ = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });
                var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
                cube.name = "PrimCube";
                var sphere = GameObject.CreatePrimitive(PrimitiveType.Sphere);
                sphere.name = "PrimSphere";

                var uiRoot = new GameObject("HudCanvas");
                var canvas = uiRoot.AddComponent<Canvas>();
                canvas.renderMode = RenderMode.ScreenSpaceOverlay;
                canvas.sortingOrder = 12;
                var group = uiRoot.AddComponent<CanvasGroup>();
                group.alpha = 0.75f;
                var cr = uiRoot.AddComponent<CanvasRenderer>();
                cr.cullTransparentMesh = false;

                using (TestRelease.Pin(TestRelease.Measured))
                {
                    string yaml = SceneFiles.Write(SceneRegistry.Active);
                    Assert.NotNull(yaml);
                    Assert.Null(SceneFiles.LastWriteError);
                    // Built-in Cube (10202) and Sphere (10207) serialize with DefaultGuid, never {fileID: 0}.
                    Assert.Contains("fileID: 10202, guid: 0000000000000000e000000000000000, type: 0", yaml);
                    Assert.Contains("fileID: 10207, guid: 0000000000000000e000000000000000, type: 0", yaml);
                    // Canvas, CanvasGroup, and CanvasRenderer fields are persisted.
                    Assert.Contains("m_SortingOrder: 12", yaml);
                    Assert.Contains("m_Alpha: 0.75", yaml);
                    Assert.Contains("m_CullTransparentMesh: 0", yaml);
                }
            }
            finally
            {
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void BuiltinComponentsExposeCoreSerializedPropertiesViaMcp()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var _ = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });

                // RectTransform + Canvas
                var uiGo = new GameObject("UiNode");
                var rt = uiGo.AddComponent<RectTransform>();
                var canvas = uiGo.AddComponent<Canvas>();
                string rtId = EditMcpBridge.MakeHandle(rt);
                string canvasId = EditMcpBridge.MakeHandle(canvas);

                using var setPos = Exec("property_set", new { targetId = rtId, propertyPath = "m_AnchoredPosition", value = new[] { 24f, -18f } });
                Assert.True(setPos.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(24f, rt.anchoredPosition.x, 3);
                Assert.Equal(-18f, rt.anchoredPosition.y, 3);

                using var setOrder = Exec("property_set", new { targetId = canvasId, propertyPath = "m_SortingOrder", value = 7 });
                Assert.True(setOrder.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(7, canvas.sortingOrder);

                // Rigidbody + SphereCollider + MeshFilter + MeshRenderer
                var sphere = GameObject.CreatePrimitive(PrimitiveType.Sphere);
                var rb = sphere.AddComponent<Rigidbody>();
                var sc = sphere.GetComponent<SphereCollider>();
                var mf = sphere.GetComponent<MeshFilter>();
                var mr = sphere.GetComponent<MeshRenderer>();

                using var setMass = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_Mass", value = 3.5f });
                Assert.True(setMass.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(3.5f, rb.mass, 3);

                using var setGrav = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_UseGravity", value = false });
                Assert.True(setGrav.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(rb.useGravity);

                using var setRad = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(sc), propertyPath = "m_Radius", value = 1.25f });
                Assert.True(setRad.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1.25f, sc.radius, 3);

                using var getMesh = Exec("property_get", new { targetId = EditMcpBridge.MakeHandle(mf), propertyPath = "m_Mesh" });
                Assert.True(getMesh.RootElement.GetProperty("ok").GetBoolean());

                using var setRecv = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(mr), propertyPath = "m_ReceiveShadows", value = false });
                Assert.True(setRecv.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(mr.receiveShadows);

                // Camera + Light
                var camGo = new GameObject("Cam");
                var cam = camGo.AddComponent<Camera>();
                using var setFov = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(cam), propertyPath = "field of view", value = 48f });
                Assert.True(setFov.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(48f, cam.fieldOfView, 3);

                var lightGo = new GameObject("Sun");
                var light = lightGo.AddComponent<Light>();
                using var setInt = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(light), propertyPath = "m_Intensity", value = 2.2f });
                Assert.True(setInt.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2.2f, light.intensity, 3);
            }
            finally
            {
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }
    }
}
