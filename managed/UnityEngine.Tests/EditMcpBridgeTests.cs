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
                EditModeView.ShowGrid = true;
                EditModeView.ShowGizmos = true;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }
    }
}
