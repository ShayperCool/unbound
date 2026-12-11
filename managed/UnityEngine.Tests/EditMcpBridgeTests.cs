using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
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

                // RectTransform + Canvas + CanvasGroup + CanvasRenderer
                var uiGo = new GameObject("UiNode");
                var rt = uiGo.AddComponent<RectTransform>();
                var canvas = uiGo.AddComponent<Canvas>();
                var group = uiGo.AddComponent<CanvasGroup>();
                var cr = uiGo.AddComponent<CanvasRenderer>();
                string rtId = EditMcpBridge.MakeHandle(rt);
                string canvasId = EditMcpBridge.MakeHandle(canvas);

                using var setPos = Exec("property_set", new { targetId = rtId, propertyPath = "m_AnchoredPosition", value = new[] { 24f, -18f } });
                Assert.True(setPos.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(24f, rt.anchoredPosition.x, 3);
                Assert.Equal(-18f, rt.anchoredPosition.y, 3);

                using var setOrder = Exec("property_set", new { targetId = canvasId, propertyPath = "m_SortingOrder", value = 7 });
                Assert.True(setOrder.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(7, canvas.sortingOrder);

                using var setRenderMode = Exec("property_set", new { targetId = canvasId, propertyPath = "m_RenderMode", value = (int)RenderMode.WorldSpace });
                Assert.True(setRenderMode.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(RenderMode.WorldSpace, canvas.renderMode);

                using var setAlpha = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(group), propertyPath = "m_Alpha", value = 0.4f });
                Assert.True(setAlpha.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0.4f, group.alpha, 3);

                using var setCull = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(cr), propertyPath = "m_CullTransparentMesh", value = false });
                Assert.True(setCull.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(cr.cullTransparentMesh);

                // Rigidbody + SphereCollider + CapsuleCollider + MeshCollider + MeshFilter + MeshRenderer
                var sphere = GameObject.CreatePrimitive(PrimitiveType.Sphere);
                var rb = sphere.AddComponent<Rigidbody>();
                var sc = sphere.GetComponent<SphereCollider>();
                var cc = sphere.AddComponent<CapsuleCollider>();
                var mc = sphere.AddComponent<MeshCollider>();
                var mf = sphere.GetComponent<MeshFilter>();
                var mr = sphere.GetComponent<MeshRenderer>();

                using var setMass = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_Mass", value = 3.5f });
                Assert.True(setMass.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(3.5f, rb.mass, 3);

                using var setDrag = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_Drag", value = 1.75f });
                Assert.True(setDrag.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1.75f, rb.linearDamping, 3);

                using var setAngDrag = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_AngularDrag", value = 0.85f });
                Assert.True(setAngDrag.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0.85f, rb.angularDamping, 3);

                using var setGrav = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_UseGravity", value = false });
                Assert.True(setGrav.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(rb.useGravity);

                using var setInterp = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_Interpolate", value = (int)RigidbodyInterpolation.Interpolate });
                Assert.True(setInterp.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(RigidbodyInterpolation.Interpolate, rb.interpolation);

                using var setCcd = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(rb), propertyPath = "m_CollisionDetection", value = (int)CollisionDetectionMode.Continuous });
                Assert.True(setCcd.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(CollisionDetectionMode.Continuous, rb.collisionDetectionMode);

                using var setRad = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(sc), propertyPath = "m_Radius", value = 1.25f });
                Assert.True(setRad.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1.25f, sc.radius, 3);

                using var setHeight = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(cc), propertyPath = "m_Height", value = 3.2f });
                Assert.True(setHeight.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(3.2f, cc.height, 3);

                using var setConvex = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(mc), propertyPath = "m_Convex", value = true });
                Assert.True(setConvex.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(mc.convex);

                using var getMesh = Exec("property_get", new { targetId = EditMcpBridge.MakeHandle(mf), propertyPath = "m_Mesh" });
                Assert.True(getMesh.RootElement.GetProperty("ok").GetBoolean());

                using var setRecv = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(mr), propertyPath = "m_ReceiveShadows", value = false });
                Assert.True(setRecv.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(mr.receiveShadows);

                using var setCast = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(mr), propertyPath = "m_CastShadows", value = (int)UnityEngine.Rendering.ShadowCastingMode.TwoSided });
                Assert.True(setCast.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(UnityEngine.Rendering.ShadowCastingMode.TwoSided, mr.shadowCastingMode);

                if (Compat.SerializedPropertyArrayMeasured)
                {
                    using var getMats = Exec("property_get", new { targetId = EditMcpBridge.MakeHandle(mr), propertyPath = "m_Materials" });
                    Assert.True(getMats.RootElement.GetProperty("ok").GetBoolean());
                }

                // Camera + Light (including enum properties)
                var camGo = new GameObject("Cam");
                var cam = camGo.AddComponent<Camera>();
                using var setFov = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(cam), propertyPath = "field of view", value = 48f });
                Assert.True(setFov.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(48f, cam.fieldOfView, 3);

                using var setFlags = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(cam), propertyPath = "m_ClearFlags", value = (int)CameraClearFlags.SolidColor });
                Assert.True(setFlags.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(CameraClearFlags.SolidColor, cam.clearFlags);

                var lightGo = new GameObject("Sun");
                var light = lightGo.AddComponent<Light>();
                using var setInt = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(light), propertyPath = "m_Intensity", value = 2.2f });
                Assert.True(setInt.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2.2f, light.intensity, 3);

                using var setType = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(light), propertyPath = "m_Type", value = (int)LightType.Directional });
                Assert.True(setType.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(LightType.Directional, light.type);

                // Temporary screen size push/pop (used by offscreen overlay UI screenshots) preserves Screen state.
                int beforeW = Screen.width, beforeH = Screen.height;
                var prevScreen = Screen.PushTemporarySize(320, 180);
                try
                {
                    Assert.Equal(320, Screen.width);
                    Assert.Equal(180, Screen.height);
                }
                finally
                {
                    Screen.PopTemporarySize(prevScreen);
                }
                Assert.Equal(beforeW, Screen.width);
                Assert.Equal(beforeH, Screen.height);

                // Animator & AudioSource native serialized properties
                var animGo = new GameObject("AnimatedNode");
                var anim = animGo.AddComponent<Animator>();
                var audio = animGo.AddComponent<AudioSource>();
                using var setRootMotion = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(anim), propertyPath = "m_ApplyRootMotion", value = true });
                Assert.True(setRootMotion.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(anim.applyRootMotion);
                using var setVol = Exec("property_set", new { targetId = EditMcpBridge.MakeHandle(audio), propertyPath = "m_Volume", value = 0.42f });
                Assert.True(setVol.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0.42f, audio.volume, 3);
            }
            finally
            {
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Serializable]
        public struct InspectNestedConfig
        {
            public float speed;
            public bool enabled;
        }

        public enum InspectMode
        {
            Idle = 0,
            Patrol = 2,
            Chase = 5,
        }

        public enum InspectUlongFlags : ulong
        {
            None = 0,
            HighBit = 1UL << 63,
        }

        public sealed class InspectCallbackGuardBehaviour : MonoBehaviour
        {
            internal static int CallbackCount;
            public float speed = 3f;
            public InspectUlongFlags flags = InspectUlongFlags.HighBit;
            void Awake() => CallbackCount++;
            void OnEnable() => CallbackCount++;
            void OnValidate() => CallbackCount++;
            void OnDisable() => CallbackCount++;
            void OnDestroy() => CallbackCount++;
        }

        public sealed class InspectCallbackGuardAsset : ScriptableObject
        {
            internal static int CallbackCount;
            public int level = 7;
            void Awake() => CallbackCount++;
            void OnEnable() => CallbackCount++;
            void OnDisable() => CallbackCount++;
            void OnDestroy() => CallbackCount++;
        }

        public sealed class InspectSampleBehaviour : MonoBehaviour
        {
            [Header("Motion")]
            [Tooltip("Movement speed in m/s")]
            [Range(0.5f, 25f)]
            public float moveSpeed = 4.5f;

            [Min(1)]
            public int maxCharges = 3;

            public InspectMode mode = InspectMode.Patrol;
            public InspectNestedConfig config = new InspectNestedConfig { speed = 2.5f, enabled = true };
            public Material targetMaterial;

            [HideInInspector]
            public string internalNote = "secret";
        }

        [Fact]
        public void SuperpowerIntrospectionSpatialAndTelemetryToolsWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            EditorSession.IsPlaying = false;
            EditorSession.InteractiveEditMode = true;
            try
            {
                using var sceneNew = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });

                // 1. type_inspect by typeName on custom MonoBehaviour with attributes, enum, nested struct, hidden field.
                using var inspectCustom = Exec("type_inspect", new { typeName = typeof(InspectSampleBehaviour).FullName });
                Assert.True(inspectCustom.RootElement.GetProperty("ok").GetBoolean());
                var customProps = inspectCustom.RootElement.GetProperty("result").GetProperty("properties");
                bool foundMoveSpeed = false, foundMode = false, foundConfig = false, foundHidden = false, foundMat = false;
                foreach (var p in customProps.EnumerateArray())
                {
                    string path = p.GetProperty("propertyPath").GetString();
                    if (path == "moveSpeed")
                    {
                        foundMoveSpeed = true;
                        Assert.Equal("Float", p.GetProperty("propertyType").GetString());
                        Assert.Equal(4.5f, p.GetProperty("defaultValue").GetSingle(), 3);
                        Assert.Equal("Movement speed in m/s", p.GetProperty("tooltip").GetString());
                        Assert.Equal("Motion", p.GetProperty("header").GetString());
                        Assert.Equal(0.5f, p.GetProperty("range").GetProperty("min").GetSingle(), 3);
                        Assert.Equal(25f, p.GetProperty("range").GetProperty("max").GetSingle(), 3);
                    }
                    else if (path == "mode")
                    {
                        foundMode = true;
                        Assert.Equal("Enum", p.GetProperty("propertyType").GetString());
                        var names = p.GetProperty("enumNames");
                        var vals = p.GetProperty("enumValues");
                        Assert.Equal("Patrol", names[1].GetString());
                        Assert.Equal(2, vals[1].GetInt64());
                        Assert.Equal(5, vals[2].GetInt64());
                    }
                    else if (path == "config")
                    {
                        foundConfig = true;
                        Assert.True(p.TryGetProperty("children", out var children));
                        Assert.Equal(2, children.GetArrayLength());
                    }
                    else if (path == "targetMaterial")
                    {
                        foundMat = true;
                        Assert.Equal("ObjectReference", p.GetProperty("propertyType").GetString());
                        Assert.Contains("Material", p.GetProperty("objectReferenceType").GetString());
                    }
                    else if (path == "internalNote")
                    {
                        foundHidden = true;
                    }
                }
                Assert.True(foundMoveSpeed && foundMode && foundConfig && foundMat);
                Assert.False(foundHidden);

                // includeHidden: true surfaces [HideInInspector] fields.
                using var inspectHidden = Exec("type_inspect", new { typeName = typeof(InspectSampleBehaviour).FullName, includeHidden = true });
                Assert.True(inspectHidden.RootElement.GetProperty("ok").GetBoolean());
                bool sawHiddenNow = false;
                foreach (var p in inspectHidden.RootElement.GetProperty("result").GetProperty("properties").EnumerateArray())
                    if (p.GetProperty("propertyPath").GetString() == "internalNote") sawHiddenNow = true;
                Assert.True(sawHiddenNow);

                // type_inspect on built-in Animator surfaces m_Controller.
                using var inspectAnim = Exec("type_inspect", new { typeName = "Animator" });
                Assert.True(inspectAnim.RootElement.GetProperty("ok").GetBoolean());
                bool sawController = false;
                foreach (var p in inspectAnim.RootElement.GetProperty("result").GetProperty("properties").EnumerateArray())
                    if (p.GetProperty("propertyPath").GetString() == "m_Controller") sawController = true;
                Assert.True(sawController);

                // P1-1 & P3-3 controls: type_inspect must NOT invoke user callbacks on MonoBehaviour/ScriptableObject,
                // must handle ulong-backed enums (> long.MaxValue), and must not log errors on base/abstract Unity types.
                InspectCallbackGuardBehaviour.CallbackCount = 0;
                InspectCallbackGuardAsset.CallbackCount = 0;
                var loggedErrors = new System.Collections.Generic.List<string>();
                Application.LogCallback onLog = (msg, _, lt) => { if (lt == LogType.Error || lt == LogType.Exception) loggedErrors.Add(msg); };
                Application.logMessageReceived += onLog;
                try
                {
                    using var guardMb = Exec("type_inspect", new { typeName = typeof(InspectCallbackGuardBehaviour).FullName });
                    Assert.True(guardMb.RootElement.GetProperty("ok").GetBoolean(), guardMb.RootElement.ToString());
                    using var guardSo = Exec("type_inspect", new { typeName = typeof(InspectCallbackGuardAsset).FullName });
                    Assert.True(guardSo.RootElement.GetProperty("ok").GetBoolean(), guardSo.RootElement.ToString());
                    Assert.Equal(0, InspectCallbackGuardBehaviour.CallbackCount);
                    Assert.Equal(0, InspectCallbackGuardAsset.CallbackCount);

                    foreach (var baseTypeName in new[] { "MonoBehaviour", "Behaviour", "Component", "Collider", "Renderer" })
                    {
                        using var baseDoc = Exec("type_inspect", new { typeName = baseTypeName });
                        Assert.True(baseDoc.RootElement.GetProperty("ok").GetBoolean(), $"{baseTypeName}: {baseDoc.RootElement}");
                    }
                    Assert.Empty(loggedErrors);
                }
                finally { Application.logMessageReceived -= onLog; }

                // 2. shader_properties_list by shader name & live material handle (including Range, Texture, Int, and hidden).
                const string sampleShaderSrc = @"Shader ""Custom/McpInspectTest"" {
                    Properties {
                        _MainTex (""Albedo (RGB)"", 2D) = ""white"" {}
                        _Color (""Tint Color"", Color) = (1, 1, 1, 1)
                        _Metallic (""Metallic"", Range(0, 1)) = 0.25
                        _Count (""Count"", Int) = 4
                        [HideInInspector] _HiddenFlag (""Hidden"", Float) = 1
                    }
                    SubShader { Pass {} }
                }";
                var customShader = ShaderUtil.CreateShaderAsset(sampleShaderSrc);
                var mat = new Material(customShader);
                mat.SetColor("_Color", new Color(0.2f, 0.8f, 0.4f, 1f));
                try
                {
                    using var shaderProps = Exec("shader_properties_list", new { shader = "Custom/McpInspectTest" });
                    Assert.True(shaderProps.RootElement.GetProperty("ok").GetBoolean(), shaderProps.RootElement.ToString());
                    var sList = shaderProps.RootElement.GetProperty("result").GetProperty("properties");
                    bool sawColor = false, sawMetallic = false, sawMainTex = false, sawHidden = false;
                    foreach (var sp in sList.EnumerateArray())
                    {
                        string n = sp.GetProperty("name").GetString();
                        if (n == "_Color") sawColor = true;
                        if (n == "_Metallic")
                        {
                            sawMetallic = true;
                            Assert.Equal("Range", sp.GetProperty("type").GetString());
                            Assert.Equal(0f, sp.GetProperty("range")[0].GetSingle(), 3);
                            Assert.Equal(1f, sp.GetProperty("range")[1].GetSingle(), 3);
                        }
                        if (n == "_MainTex") sawMainTex = true;
                        if (n == "_HiddenFlag") { sawHidden = true; Assert.True(sp.GetProperty("hidden").GetBoolean()); }
                    }
                    Assert.True(sawColor && sawMetallic && sawMainTex && sawHidden);

                    using var shaderVisibleOnly = Exec("shader_properties_list", new { shader = "Custom/McpInspectTest", includeHidden = false });
                    Assert.True(shaderVisibleOnly.RootElement.GetProperty("ok").GetBoolean());
                    foreach (var sp in shaderVisibleOnly.RootElement.GetProperty("result").GetProperty("properties").EnumerateArray())
                        Assert.NotEqual("_HiddenFlag", sp.GetProperty("name").GetString());

                    using var matProps = Exec("shader_properties_list", new { materialId = EditMcpBridge.MakeHandle(mat) });
                    Assert.True(matProps.RootElement.GetProperty("ok").GetBoolean(), matProps.RootElement.ToString());
                    bool checkedColor = false;
                    foreach (var sp in matProps.RootElement.GetProperty("result").GetProperty("properties").EnumerateArray())
                    {
                        if (sp.GetProperty("name").GetString() == "_Color")
                        {
                            var cv = sp.GetProperty("currentValue");
                            Assert.Equal(0.2f, cv[0].GetSingle(), 3);
                            Assert.Equal(0.8f, cv[1].GetSingle(), 3);
                            checkedColor = true;
                        }
                    }
                    Assert.True(checkedColor);
                }
                finally
                {
                    Object.DestroyImmediate(mat);
                    Shader.Unregister(customShader);
                    Object.DestroyImmediate(customShader);
                }

                // 3. bounds_get on compound hierarchy & empty fallback.
                var floor = GameObject.CreatePrimitive(PrimitiveType.Cube);
                floor.name = "Floor";
                floor.transform.position = new Vector3(0f, -0.5f, 0f);
                floor.transform.localScale = new Vector3(10f, 1f, 10f);

                var propRoot = new GameObject("CompoundProp");
                propRoot.transform.position = new Vector3(0f, 2f, 0f);
                var propChild = GameObject.CreatePrimitive(PrimitiveType.Cube);
                propChild.name = "ChildBox";
                propChild.transform.SetParent(propRoot.transform, worldPositionStays: false);
                propChild.transform.localPosition = new Vector3(0f, 0.5f, 0f);

                using var bCompound = Exec("bounds_get", new { id = EditMcpBridge.MakeHandle(propRoot) });
                Assert.True(bCompound.RootElement.GetProperty("ok").GetBoolean());
                var bRes = bCompound.RootElement.GetProperty("result");
                Assert.True(bRes.GetProperty("hasBounds").GetBoolean());
                Assert.Equal(2.0f, bRes.GetProperty("min")[1].GetSingle(), 2);
                Assert.Equal(3.0f, bRes.GetProperty("max")[1].GetSingle(), 2);

                using var bNoChildren = Exec("bounds_get", new { id = EditMcpBridge.MakeHandle(propRoot), includeChildren = false });
                Assert.False(bNoChildren.RootElement.GetProperty("result").GetProperty("hasBounds").GetBoolean());
                Assert.True(bNoChildren.RootElement.GetProperty("result").GetProperty("fallbackToTransform").GetBoolean());

                // P2-5 control: active child under inactive parent returns hasBounds: false when includeInactive is false.
                var inactiveParent = new GameObject("InactiveParent");
                var activeChild = GameObject.CreatePrimitive(PrimitiveType.Cube);
                activeChild.transform.SetParent(inactiveParent.transform, worldPositionStays: false);
                inactiveParent.SetActive(false);
                using var bInactiveAncestor = Exec("bounds_get", new { id = EditMcpBridge.MakeHandle(activeChild), includeInactive = false });
                Assert.False(bInactiveAncestor.RootElement.GetProperty("result").GetProperty("hasBounds").GetBoolean());
                Object.DestroyImmediate(inactiveParent);

                // 4. scene_raycast: top-down ray hits CompoundProp's ChildBox first, then Floor; ignoreIds skips CompoundProp subtree!
                using var rcAll = Exec("scene_raycast", new { origin = new[] { 0f, 10f, 0f }, direction = new[] { 0f, -1f, 0f } });
                Assert.True(rcAll.RootElement.GetProperty("ok").GetBoolean());
                var hits = rcAll.RootElement.GetProperty("result").GetProperty("hits");
                Assert.Equal(2, hits.GetArrayLength());
                Assert.Equal("ChildBox", hits[0].GetProperty("name").GetString());
                Assert.Equal(3f, hits[0].GetProperty("point")[1].GetSingle(), 2);
                Assert.Equal(1f, hits[0].GetProperty("normal")[1].GetSingle(), 2);
                Assert.Equal("Floor", hits[1].GetProperty("name").GetString());
                Assert.Equal(0f, hits[1].GetProperty("point")[1].GetSingle(), 2);
                Assert.Equal(1f, hits[1].GetProperty("normal")[1].GetSingle(), 2);

                using var rcIgnore = Exec("scene_raycast", new
                {
                    origin = new[] { 0f, 10f, 0f },
                    direction = new[] { 0f, -1f, 0f },
                    ignoreIds = new[] { EditMcpBridge.MakeHandle(propRoot) },
                });
                Assert.True(rcIgnore.RootElement.GetProperty("ok").GetBoolean());
                var igHits = rcIgnore.RootElement.GetProperty("result").GetProperty("hits");
                Assert.Equal(1, igHits.GetArrayLength());
                Assert.Equal("Floor", igHits[0].GetProperty("name").GetString());

                // screenUv raycast from editor_camera centered on ChildBox.
                var cam = EditModeView.EnsureCamera();
                cam.transform.position = new Vector3(0f, 2.5f, -5f);
                cam.transform.rotation = Quaternion.identity;
                EditModeView.SyncFromCameraTransform();
                using var rcUv = Exec("scene_raycast", new { screenUv = new[] { 0.5f, 0.5f } });
                Assert.True(rcUv.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("ChildBox", rcUv.RootElement.GetProperty("result").GetProperty("hits")[0].GetProperty("name").GetString());

                // P2-6 & P2-9 raycast controls: SphereCollider (outside & inside), rotated BoxCollider, non-uniform/negative scale, layerMask, maxDistance.
                var sphereOnly = new GameObject("SphereColOnly");
                sphereOnly.layer = 5;
                sphereOnly.transform.position = new Vector3(20f, 0f, 0f);
                var scOnly = sphereOnly.AddComponent<SphereCollider>();
                scOnly.radius = 2f;

                using var rcSphereOut = Exec("scene_raycast", new { origin = new[] { 20f, 5f, 0f }, direction = new[] { 0f, -1f, 0f }, layerMask = 1 << 5 });
                Assert.True(rcSphereOut.RootElement.GetProperty("ok").GetBoolean());
                var sOutHit = rcSphereOut.RootElement.GetProperty("result").GetProperty("hits")[0];
                Assert.Equal("SphereColOnly", sOutHit.GetProperty("name").GetString());
                Assert.Equal(3f, sOutHit.GetProperty("distance").GetSingle(), 2);
                Assert.Equal(1f, sOutHit.GetProperty("normal")[1].GetSingle(), 2);

                // Starting inside SphereCollider returns distance == 0 and normal facing against ray direction.
                using var rcSphereIn = Exec("scene_raycast", new { origin = new[] { 20f, 0.5f, 0f }, direction = new[] { 0f, -1f, 0f }, layerMask = 1 << 5 });
                var sInHit = rcSphereIn.RootElement.GetProperty("result").GetProperty("hits")[0];
                Assert.Equal(0f, sInHit.GetProperty("distance").GetSingle(), 3);
                Assert.Equal(1f, sInHit.GetProperty("normal")[1].GetSingle(), 2);

                // maxDistance filters out distant hits.
                using var rcTooShort = Exec("scene_raycast", new { origin = new[] { 20f, 5f, 0f }, direction = new[] { 0f, -1f, 0f }, maxDistance = 1f, layerMask = 1 << 5 });
                Assert.Equal(0, rcTooShort.RootElement.GetProperty("result").GetProperty("hitCount").GetInt32());

                // Non-uniformly & negatively scaled cube still produces a unit normal facing against the ray.
                var negCube = GameObject.CreatePrimitive(PrimitiveType.Cube);
                negCube.name = "NegScaledCube";
                negCube.layer = 6;
                negCube.transform.position = new Vector3(-20f, 0f, 0f);
                negCube.transform.localScale = new Vector3(-2f, 4f, 1f);
                using var rcNeg = Exec("scene_raycast", new { origin = new[] { -20f, 10f, 0f }, direction = new[] { 0f, -1f, 0f }, layerMask = 1 << 6 });
                var negHit = rcNeg.RootElement.GetProperty("result").GetProperty("hits")[0];
                Assert.Equal("NegScaledCube", negHit.GetProperty("name").GetString());
                Assert.Equal(1f, negHit.GetProperty("normal")[1].GetSingle(), 2);

                // 5. runtime_stats reports live camera/audio/rigidbody/heap telemetry (including DontDestroyOnLoad).
                var camObj = new GameObject("SceneCam");
                camObj.AddComponent<Camera>();
                var audioObj = new GameObject("Sfx");
                audioObj.AddComponent<AudioSource>();
                floor.AddComponent<Rigidbody>();
                var ddolObj = new GameObject("PersistentAudio");
                ddolObj.AddComponent<AudioSource>();
                Object.DontDestroyOnLoad(ddolObj);

                try
                {
                    using var statsDoc = Exec("runtime_stats", new { });
                    Assert.True(statsDoc.RootElement.GetProperty("ok").GetBoolean());
                    var stats = statsDoc.RootElement.GetProperty("result");
                    Assert.Equal("edit", stats.GetProperty("phase").GetString());
                    Assert.Equal(1, stats.GetProperty("activeCameraCount").GetInt32());
                    Assert.Equal(2, stats.GetProperty("activeAudioSourceCount").GetInt32());
                    Assert.Equal(1, stats.GetProperty("rigidbodyCount").GetInt32());
                    Assert.True(stats.GetProperty("managedHeapMb").GetDouble() > 0.0);
                }
                finally { Object.DestroyImmediate(ddolObj); }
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
        public void BatchExecuteInterpolatesGroupsUndoAndEnforcesGuards()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = false;
                Undo.ClearAll();
                using var _newScene = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });

                // 1. Guards: recursive batch_execute and disallowed lifecycle tools fail BEFORE mutating anything.
                using var recErr = Exec("batch_execute", new
                {
                    operations = new object[]
                    {
                        new { tool = "gameobject_create", arguments = new { name = "ShouldNotExist" } },
                        new { tool = "batch_execute", arguments = new { operations = Array.Empty<object>() } },
                    },
                });
                Assert.False(recErr.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("recursive_batch", recErr.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Null(GameObject.Find("ShouldNotExist"));

                using var closeErr = Exec("batch_execute", new
                {
                    operations = new object[]
                    {
                        new { tool = "gameobject_create", arguments = new { name = "ShouldNotExist2" } },
                        new { tool = "session_close", arguments = new { discard = true } },
                    },
                });
                Assert.False(closeErr.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("disallowed_in_batch", closeErr.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Null(GameObject.Find("ShouldNotExist2"));

                using var undoGuardErr = Exec("batch_execute", new
                {
                    undoGroupName = "GuardedGroup",
                    operations = new object[]
                    {
                        new { tool = "undo", arguments = new { } },
                    },
                });
                Assert.False(undoGuardErr.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("disallowed_in_batch", undoGuardErr.RootElement.GetProperty("error").GetProperty("code").GetString());

                // 2. Successful grouped batch with $0.id and $prev.id interpolation + single Undo reverts all created objects.
                using var batchOk = Exec("batch_execute", new
                {
                    undoGroupName = "BuildRig",
                    operations = new object[]
                    {
                        new { tool = "gameobject_create", arguments = new { name = "BatchRoot" } },
                        new { tool = "gameobject_create", arguments = new { name = "BatchChild", parentId = "$0.id" } },
                        new { tool = "transform_set", arguments = new { id = "$prev.id", localPosition = new[] { 1f, 2f, 3f } } },
                    },
                });
                Assert.True(batchOk.RootElement.GetProperty("ok").GetBoolean());
                var bRes = batchOk.RootElement.GetProperty("result");
                Assert.True(bRes.GetProperty("ok").GetBoolean());
                Assert.Equal(3, bRes.GetProperty("succeeded").GetInt32());
                Assert.Equal(0, bRes.GetProperty("failed").GetInt32());
                Assert.Equal("BuildRig", bRes.GetProperty("undoGroupName").GetString());

                var childGo = GameObject.Find("BatchChild");
                Assert.NotNull(childGo);
                Assert.Equal("BatchRoot", childGo.transform.parent?.name);
                Assert.Equal(new Vector3(1f, 2f, 3f), childGo.transform.localPosition);

                // Single Undo collapses the entire batch!
                using var undoRes = Exec("undo", new { });
                Assert.True(undoRes.RootElement.GetProperty("ok").GetBoolean());
                Assert.Null(GameObject.Find("BatchRoot"));
                Assert.Null(GameObject.Find("BatchChild"));

                // 3. stopOnError: true halts at first error and reports failedIndex; stopOnError: false runs all steps.
                using var stopBatch = Exec("batch_execute", new
                {
                    stopOnError = true,
                    operations = new object[]
                    {
                        new { tool = "gameobject_create", arguments = new { name = "BeforeFail" } },
                        new { tool = "transform_get", arguments = new { id = "go:999999:1" } },
                        new { tool = "gameobject_create", arguments = new { name = "AfterFailSkipped" } },
                    },
                });
                var sRes = stopBatch.RootElement.GetProperty("result");
                Assert.False(sRes.GetProperty("ok").GetBoolean());
                Assert.True(sRes.GetProperty("stoppedOnError").GetBoolean());
                Assert.Equal(1, sRes.GetProperty("failedIndex").GetInt32());
                Assert.Equal(2, sRes.GetProperty("completed").GetInt32());
                Assert.NotNull(GameObject.Find("BeforeFail"));
                Assert.Null(GameObject.Find("AfterFailSkipped"));

                using var contBatch = Exec("batch_execute", new
                {
                    stopOnError = false,
                    operations = new object[]
                    {
                        new { tool = "transform_get", arguments = new { id = "go:999999:1" } },
                        new { tool = "gameobject_create", arguments = new { name = "AfterFailRan" } },
                    },
                });
                var cRes = contBatch.RootElement.GetProperty("result");
                Assert.False(cRes.GetProperty("ok").GetBoolean());
                Assert.False(cRes.GetProperty("stoppedOnError").GetBoolean());
                Assert.Equal(0, cRes.GetProperty("failedIndex").GetInt32());
                Assert.Equal(1, cRes.GetProperty("succeeded").GetInt32());
                Assert.Equal(1, cRes.GetProperty("failed").GetInt32());
                Assert.NotNull(GameObject.Find("AfterFailRan"));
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
        public void UiCanvasRectTransformRenderSettingsAndTilemapRoundTrip()
        {
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevFog = RenderSettings.fog;
            Color prevFogColor = RenderSettings.fogColor;
            var prevAmbientMode = RenderSettings.ambientMode;
            Color prevAmbientSky = RenderSettings.ambientSkyColor;
            Light prevSun = RenderSettings.NamedSun;
            try
            {
                EditorSession.InteractiveEditMode = true;
                EditorSession.IsPlaying = false;
                Undo.ClearAll();
                using var _newScene = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });

                // 1. ui_create(canvas) + rect_transform_get/set presets & Undo.
                using var canvasDoc = Exec("ui_create", new
                {
                    kind = "canvas",
                    name = "HudCanvas",
                    renderMode = "ScreenSpaceOverlay",
                    sortingOrder = 5,
                });
                Assert.True(canvasDoc.RootElement.GetProperty("ok").GetBoolean());
                string canvasId = canvasDoc.RootElement.GetProperty("result").GetProperty("id").GetString();
                var canvasGo = GameObject.Find("HudCanvas");
                Assert.NotNull(canvasGo);
                Assert.Equal(5, canvasGo.layer);
                Assert.Equal(5, canvasGo.GetComponent<Canvas>().sortingOrder);

                var childRtGo = new GameObject("PanelNode", typeof(RectTransform));
                childRtGo.transform.SetParent(canvasGo.transform, worldPositionStays: false);
                string rtHandle = EditMcpBridge.MakeHandle(childRtGo);

                using var rtSet1 = Exec("rect_transform_set", new
                {
                    id = rtHandle,
                    preset = "top_center",
                    anchoredPosition = new[] { 0f, -24f },
                    sizeDelta = new[] { 320f, 64f },
                });
                Assert.True(rtSet1.RootElement.GetProperty("ok").GetBoolean());
                var rt1 = rtSet1.RootElement.GetProperty("result");
                Assert.Equal(0.5f, rt1.GetProperty("anchorMin")[0].GetSingle(), 3);
                Assert.Equal(1f, rt1.GetProperty("anchorMin")[1].GetSingle(), 3);
                Assert.Equal(-24f, rt1.GetProperty("anchoredPosition")[1].GetSingle(), 3);
                Assert.Equal(320f, rt1.GetProperty("sizeDelta")[0].GetSingle(), 3);

                using var rtSet2 = Exec("rect_transform_set", new
                {
                    id = rtHandle,
                    preset = "stretch",
                });
                var rt2 = rtSet2.RootElement.GetProperty("result");
                Assert.Equal(0f, rt2.GetProperty("anchorMin")[0].GetSingle(), 3);
                Assert.Equal(1f, rt2.GetProperty("anchorMax")[1].GetSingle(), 3);
                Assert.Equal(0f, rt2.GetProperty("offsetMin")[0].GetSingle(), 3);
                Assert.Equal(0f, rt2.GetProperty("offsetMax")[1].GetSingle(), 3);

                // Undo restores previous RectTransform layout.
                using var _undoRt = Exec("undo", new { });
                using var rtAfterUndo = Exec("rect_transform_get", new { id = rtHandle });
                Assert.Equal(0.5f, rtAfterUndo.RootElement.GetProperty("result").GetProperty("anchorMin")[0].GetSingle(), 3);

                // 2. render_settings_set / get + YAML persistence (including m_Sun on a new scene!).
                var sunGo = new GameObject("MainSun", typeof(Light));
                var sunLight = sunGo.GetComponent<Light>();
                sunLight.type = LightType.Directional;

                using var rsSet = Exec("render_settings_set", new
                {
                    ambientMode = "Trilight",
                    ambientSkyColor = new[] { 0.3f, 0.4f, 0.6f, 1f },
                    ambientEquatorColor = new[] { 0.2f, 0.25f, 0.3f, 1f },
                    ambientGroundColor = new[] { 0.1f, 0.08f, 0.06f, 1f },
                    ambientIntensity = 1.25f,
                    fog = true,
                    fogMode = "Linear",
                    fogColor = new[] { 0.7f, 0.8f, 0.9f, 1f },
                    fogStartDistance = 10f,
                    fogEndDistance = 120f,
                    sun = EditMcpBridge.MakeHandle(sunGo),
                });
                Assert.True(rsSet.RootElement.GetProperty("ok").GetBoolean());
                var rs = rsSet.RootElement.GetProperty("result");
                Assert.Equal("Trilight", rs.GetProperty("ambientMode").GetString());
                Assert.True(rs.GetProperty("fog").GetBoolean());
                Assert.Equal("Linear", rs.GetProperty("fogMode").GetString());
                Assert.Equal("MainSun", rs.GetProperty("sun").GetProperty("name").GetString());
                Assert.True(rs.GetProperty("sun").GetProperty("isExplicit").GetBoolean());

                // Conflicting ambientLight + ambientSkyColor is rejected cleanly.
                using var rsConflict = Exec("render_settings_set", new
                {
                    ambientLight = new[] { 1f, 0f, 0f, 1f },
                    ambientSkyColor = new[] { 0f, 1f, 0f, 1f },
                });
                Assert.False(rsConflict.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", rsConflict.RootElement.GetProperty("error").GetProperty("code").GetString());

                // 3. Tilemap create, paint/clear, get, Tile m_Script serialization, and scene YAML round-trip!
                using var tmCreate = Exec("tilemap_create", new
                {
                    name = "Ground",
                    gridName = "WorldGrid",
                    cellSize = new[] { 2f, 2f, 0f },
                    sortingOrder = 3,
                    addCollider = true,
                });
                Assert.True(tmCreate.RootElement.GetProperty("ok").GetBoolean());
                var tmInfo = tmCreate.RootElement.GetProperty("result");
                string tmId = tmInfo.GetProperty("tilemapId").GetString();
                var tmComp = GameObject.Find("Ground").GetComponent<UnityEngine.Tilemaps.Tilemap>();
                var gridComp = GameObject.Find("WorldGrid").GetComponent<Grid>();
                var tmRend = GameObject.Find("Ground").GetComponent<UnityEngine.Tilemaps.TilemapRenderer>();
                Assert.Equal(new Vector3(2f, 2f, 0f), gridComp.cellSize);
                Assert.Equal(3, tmRend.sortingOrder);
                Assert.NotNull(GameObject.Find("Ground").GetComponent<UnityEngine.Tilemaps.TilemapCollider2D>());

                // Verify Tile built-in script reference serializes with Unity's built-in Tile fileID 13312.
                var tileObj = ScriptableObject.CreateInstance<UnityEngine.Tilemaps.Tile>();
                tileObj.name = "TestTile";
                tileObj.color = new Color(0.2f, 0.8f, 0.3f, 1f);
                string tileYaml = UnityYamlWriter.Write(new Object[] { tileObj });
                Assert.Contains("m_Script: {fileID: 13312, guid: 0000000000000000e000000000000000, type: 0}", tileYaml);
                // Mark as persistent asset for in-memory SceneFiles.Write verification (real tilemap_set_tiles saves .asset files).
                tileObj.IsPersistentAsset = true;

                // Paint directly via Tilemap API and verify tilemap_get_tiles + SceneFiles.Write YAML!
                tmComp.SetTile(new Vector3Int(0, 0, 0), tileObj);
                tmComp.SetTile(new Vector3Int(2, 1, 0), tileObj);
                tmComp.CompressBounds();

                using var getTiles = Exec("tilemap_get_tiles", new { id = tmId });
                Assert.True(getTiles.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2, getTiles.RootElement.GetProperty("result").GetProperty("totalTiles").GetInt32());

                using var getFiltered = Exec("tilemap_get_tiles", new
                {
                    id = tmId,
                    bounds = new { min = new[] { 1, 0, 0 }, max = new[] { 3, 2, 0 } },
                });
                Assert.Equal(1, getFiltered.RootElement.GetProperty("result").GetProperty("totalTiles").GetInt32());
                Assert.Equal(2, getFiltered.RootElement.GetProperty("result").GetProperty("tiles")[0].GetProperty("position")[0].GetInt32());

                // Clear one tile via tilemap_set_tiles.
                using var clearTile = Exec("tilemap_set_tiles", new
                {
                    id = tmId,
                    tiles = new object[]
                    {
                        new { position = new[] { 0, 0, 0 }, clear = true },
                    },
                });
                Assert.True(clearTile.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, clearTile.RootElement.GetProperty("result").GetProperty("clearedCount").GetInt32());
                Assert.Equal(1, clearTile.RootElement.GetProperty("result").GetProperty("totalTiles").GetInt32());

                // Verify SpriteRenderer property_get / property_set works via SerializedPropertyTree!
                var srGo = new GameObject("SpriteObj", typeof(SpriteRenderer));
                string srCompId = EditMcpBridge.MakeHandle(srGo.GetComponent<SpriteRenderer>());
                using var srSet1 = Exec("property_set", new { targetId = srCompId, propertyPath = "m_FlipX", value = true });
                Assert.True(srSet1.RootElement.GetProperty("ok").GetBoolean());
                using var srSet2 = Exec("property_set", new { targetId = srCompId, propertyPath = "m_SortingOrder", value = 7 });
                Assert.True(srSet2.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(srGo.GetComponent<SpriteRenderer>().flipX);
                Assert.Equal(7, srGo.GetComponent<SpriteRenderer>().sortingOrder);

                // Verify property_set rejects incompatible ObjectReference types cleanly instead of silently ignoring.
                using var srBadRef = Exec("property_set", new { targetId = srCompId, propertyPath = "m_Sprite", value = EditMcpBridge.MakeHandle(sunGo) });
                Assert.False(srBadRef.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("type_mismatch", srBadRef.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Verify property_set auto-resolves a GameObject handle for a Component-typed ObjectReference (Canvas.worldCamera).
                var camGo = new GameObject("UiCam", typeof(Camera));
                string canvasCompId = EditMcpBridge.MakeHandle(canvasGo.GetComponent<Canvas>());
                using var camRefOk = Exec("property_set", new { targetId = canvasCompId, propertyPath = "m_Camera", value = EditMcpBridge.MakeHandle(camGo) });
                Assert.True(camRefOk.RootElement.GetProperty("ok").GetBoolean());
                Assert.Same(camGo.GetComponent<Camera>(), canvasGo.GetComponent<Canvas>().worldCamera);

                // Verify tilemap_create exposes both 'id' and 'tilemapId'.
                Assert.Equal(tmId, tmInfo.GetProperty("id").GetString());

                // Verify SceneFiles.Write writes RenderSettings (including m_Sun), Grid, Tilemap, and TilemapRenderer cleanly!
                string sceneYaml = SceneFiles.Write(SceneRegistry.Active);
                Assert.NotNull(sceneYaml);
                Assert.Contains("m_Fog: 1", sceneYaml);
                Assert.Contains("m_LinearFogEnd: 120", sceneYaml);
                Assert.DoesNotContain("m_Sun: {fileID: 0}", sceneYaml);
                Assert.Contains("m_CellSize: {x: 2, y: 2, z: 0}", sceneYaml);
                Assert.Contains("m_SortingOrder: 3", sceneYaml);
                Assert.Contains("first: {x: 2, y: 1, z: 0}", sceneYaml);

                Object.DestroyImmediate(tileObj);
            }
            finally
            {
                RenderSettings.fog = prevFog;
                RenderSettings.fogColor = prevFogColor;
                RenderSettings.ambientMode = prevAmbientMode;
                RenderSettings.ambientSkyColor = prevAmbientSky;
                RenderSettings.sun = prevSun;
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void ReviewRegressionsBatchRefsUndoAndGuardsWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            bool prevFog = RenderSettings.fog;
            UnityEngine.Rendering.AmbientMode prevAmbientMode = RenderSettings.ambientMode;
            Color prevAmbientSky = RenderSettings.ambientSkyColor;
            Light prevSun = RenderSettings.sun;
            try
            {
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                Undo.ClearAll();
                CleanupOpenScenes();
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

                // 1. P1-8: currency strings like "$9.99" and "$0.50" stay literal in batch_execute,
                // while real step references ($0.id, $prev.id) and explicit null fields (P2-2) interpolate cleanly.
                RenderSettings.sun = null;
                using var currencyAndNullBatch = Exec("batch_execute", new
                {
                    operations = new object[]
                    {
                        new { tool = "render_settings_get", arguments = new { } },
                        new { tool = "gameobject_create", arguments = new { name = "$9.99" } },
                        new { tool = "gameobject_create", arguments = new { name = "$0.50" } },
                        new { tool = "render_settings_set", arguments = new { sun = "$0.sun", fog = true } },
                    },
                });
                Assert.True(currencyAndNullBatch.RootElement.GetProperty("ok").GetBoolean());
                var batchRes = currencyAndNullBatch.RootElement.GetProperty("result");
                Assert.Equal(4, batchRes.GetProperty("succeeded").GetInt32());
                Assert.NotNull(GameObject.Find("$9.99"));
                Assert.NotNull(GameObject.Find("$0.50"));
                Assert.True(RenderSettings.fog);
                Assert.Null(RenderSettings.sun);

                // 2. P2-2: batch_execute rejects undoGroupName while an explicit undo_begin_group is open.
                using var beginGrp = Exec("undo_begin_group", new { name = "OuterGroup" });
                Assert.True(beginGrp.RootElement.GetProperty("ok").GetBoolean());
                try
                {
                    using var nestedBatchErr = Exec("batch_execute", new
                    {
                        undoGroupName = "InnerGroup",
                        operations = new object[]
                        {
                            new { tool = "gameobject_create", arguments = new { name = "ShouldNotExist" } },
                        },
                    });
                    Assert.False(nestedBatchErr.RootElement.GetProperty("ok").GetBoolean());
                    Assert.Equal("invalid_operation", nestedBatchErr.RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Null(GameObject.Find("ShouldNotExist"));
                }
                finally
                {
                    using var endGrp = Exec("undo_end_group", new { });
                    Assert.True(endGrp.RootElement.GetProperty("ok").GetBoolean());
                }

                // 3. P2-1: render_settings_set supports full Undo and Redo.
                var sunGo = new GameObject("UndoSun", typeof(Light));
                sunGo.GetComponent<Light>().type = LightType.Directional;
                RenderSettings.fog = false;
                RenderSettings.ambientMode = UnityEngine.Rendering.AmbientMode.Skybox;
                RenderSettings.sun = null;

                using var rsUndoSet = Exec("render_settings_set", new
                {
                    fog = true,
                    ambientMode = "Flat",
                    ambientSkyColor = new[] { 0.4f, 0.5f, 0.6f, 1f },
                    sun = EditMcpBridge.MakeHandle(sunGo),
                });
                Assert.True(rsUndoSet.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(RenderSettings.fog);
                Assert.Equal(UnityEngine.Rendering.AmbientMode.Flat, RenderSettings.ambientMode);
                Assert.Same(sunGo.GetComponent<Light>(), RenderSettings.NamedSun);

                using var undoRs = Exec("undo", new { });
                Assert.True(undoRs.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(RenderSettings.fog);
                Assert.Equal(UnityEngine.Rendering.AmbientMode.Skybox, RenderSettings.ambientMode);
                Assert.Null(RenderSettings.NamedSun);

                using var redoRs = Exec("redo", new { });
                Assert.True(redoRs.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(RenderSettings.fog);
                Assert.Equal(UnityEngine.Rendering.AmbientMode.Flat, RenderSettings.ambientMode);
                Assert.Same(sunGo.GetComponent<Light>(), RenderSettings.NamedSun);

                // 4. P1-6: RenderSettings.BindToScene on a newly created additive scene does not leak s_Sun.
                var sceneA = UnityEngine.SceneManagement.SceneManager.GetActiveScene();
                var sceneB = UnityEngine.SceneManagement.SceneManager.CreateScene("RenderSettingsSceneB");
                UnityEngine.SceneManagement.SceneManager.SetActiveScene(sceneB);
                using var rsOnB = Exec("render_settings_set", new { fog = false });
                Assert.True(rsOnB.RootElement.GetProperty("ok").GetBoolean());
                Assert.Null(RenderSettings.NamedSun);
                UnityEngine.SceneManagement.SceneManager.SetActiveScene(sceneA);
                EditorSceneManager.CloseScene(sceneB, true);

                // 5. P1-2: Tilemap cell edits and existing Grid cellSize edits undo and redo cleanly.
                using var tmCreate = Exec("tilemap_create", new
                {
                    name = "UndoMap",
                    gridName = "UndoGrid",
                    cellSize = new[] { 1f, 1f, 0f },
                });
                Assert.True(tmCreate.RootElement.GetProperty("ok").GetBoolean());
                string gridId = tmCreate.RootElement.GetProperty("result").GetProperty("gridId").GetString();
                string tmId = tmCreate.RootElement.GetProperty("result").GetProperty("tilemapId").GetString();
                var gridComp = GameObject.Find("UndoGrid").GetComponent<Grid>();
                var tmComp = GameObject.Find("UndoMap").GetComponent<UnityEngine.Tilemaps.Tilemap>();

                using var tmResize = Exec("tilemap_create", new
                {
                    name = "UndoMap2",
                    gridId = gridId,
                    cellSize = new[] { 3f, 3f, 0f },
                });
                Assert.True(tmResize.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(new Vector3(3f, 3f, 0f), gridComp.cellSize);

                using var undoGrid = Exec("undo", new { });
                Assert.Equal(new Vector3(1f, 1f, 0f), gridComp.cellSize);

                var tile = ScriptableObject.CreateInstance<UnityEngine.Tilemaps.Tile>();
                tile.name = "UndoTile";
                tmComp.SetTile(new Vector3Int(1, 2, 0), tile);
                Assert.Same(tile, tmComp.GetTile(new Vector3Int(1, 2, 0)));

                using var clearTile = Exec("tilemap_set_tiles", new
                {
                    id = tmId,
                    tiles = new object[]
                    {
                        new { position = new[] { 1, 2, 0 }, clear = true },
                    },
                });
                Assert.True(clearTile.RootElement.GetProperty("ok").GetBoolean());
                Assert.Null(tmComp.GetTile(new Vector3Int(1, 2, 0)));

                using var undoClear = Exec("undo", new { });
                Assert.Same(tile, tmComp.GetTile(new Vector3Int(1, 2, 0)));

                using var redoClear = Exec("redo", new { });
                Assert.Null(tmComp.GetTile(new Vector3Int(1, 2, 0)));
                Object.DestroyImmediate(tile);

                // 6. P1-3 & P1-7: ui_create validates options upfront (zero orphan objects)
                // and records EventSystem creation for Undo even when reusing an existing Canvas.
                CleanupOpenScenes();
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
                Undo.ClearAll();

                using var badCanvas = Exec("ui_create", new { kind = "canvas", name = "BadCanvas", scaleMode = "InvalidScaleMode" });
                Assert.False(badCanvas.RootElement.GetProperty("ok").GetBoolean());
                Assert.Null(GameObject.Find("BadCanvas"));
                Assert.Null(GameObject.Find("EventSystem"));

                using var badGrid = Exec("ui_create", new { kind = "grid_layout", name = "BadGrid", constraint = "BogusConstraint" });
                Assert.False(badGrid.RootElement.GetProperty("ok").GetBoolean());
                Assert.Null(GameObject.Find("BadGrid"));
                Assert.Null(Object.FindAnyObjectByType<Canvas>());

                // Creating a Canvas and undoing removes both the Canvas and any auto-created EventSystem.
                using var undoCanvasCreate = Exec("ui_create", new
                {
                    kind = "canvas",
                    name = "UndoCanvas",
                });
                Assert.True(undoCanvasCreate.RootElement.GetProperty("ok").GetBoolean());
                Assert.NotNull(GameObject.Find("UndoCanvas"));
                bool createdEs = GameObject.Find("EventSystem") != null;

                using var undoCanvas = Exec("undo", new { });
                Assert.Null(GameObject.Find("UndoCanvas"));
                if (createdEs)
                    Assert.Null(GameObject.Find("EventSystem"));

                // 7. P1-5: sprite_slice_set rejects Multiple mode on unmeasured release and validates mode upfront.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    using var unmeasuredMultiple = Exec("sprite_slice_set", new
                    {
                        path = "Assets/NonExistent.png",
                        mode = "Multiple",
                        grid = new { cellWidth = 16, cellHeight = 16 },
                    });
                    Assert.False(unmeasuredMultiple.RootElement.GetProperty("ok").GetBoolean());
                    Assert.Equal("unsupported_release", unmeasuredMultiple.RootElement.GetProperty("error").GetProperty("code").GetString());
                }

                using var badMode = Exec("sprite_slice_set", new
                {
                    path = "Assets/NonExistent.png",
                    mode = "Polygon",
                });
                Assert.False(badMode.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badMode.RootElement.GetProperty("error").GetProperty("code").GetString());

                // 8. P1-1: Physics2D ReadSerialized syncs BoxCollider2D shape in-place without tearing down IgnoreCollision.
                var colA = new GameObject("ColA", typeof(BoxCollider2D)).GetComponent<BoxCollider2D>();
                var colB = new GameObject("ColB", typeof(BoxCollider2D)).GetComponent<BoxCollider2D>();
                colA.size = new Vector2(1f, 1f);
                colB.size = new Vector2(1f, 1f);
                Physics2D.IgnoreCollision(colA, colB, true);
                Assert.True(Physics2D.GetIgnoreCollision(colA, colB));

                colA.ReadSerialized(TestYaml.DocumentBody("BoxCollider2D:\n  m_Size: {x: 4, y: 2}\n"), null);
                Assert.Equal(new Vector2(4f, 2f), colA.size);
                Assert.True(Physics2D.GetIgnoreCollision(colA, colB));
            }
            finally
            {
                RenderSettings.fog = prevFog;
                RenderSettings.ambientMode = prevAmbientMode;
                RenderSettings.ambientSkyColor = prevAmbientSky;
                RenderSettings.sun = prevSun;
                CleanupOpenScenes();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
            }
        }

        [Fact]
        public void ParticleSystemAuthoringPreviewUndoAndYamlWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            try
            {
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                Undo.ClearAll();
                CleanupOpenScenes();
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

                var go = new GameObject("SparkVfx");
                var ps = go.AddComponent<ParticleSystem>();
                var psr = go.GetComponent<ParticleSystemRenderer>();
                Assert.NotNull(psr);
                string psHandle = EditMcpBridge.MakeHandle(go);

                using var initialGet = Exec("particle_system_get", new { id = psHandle });
                Assert.True(initialGet.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(5f, initialGet.RootElement.GetProperty("result").GetProperty("main").GetProperty("duration").GetSingle(), 3);

                // Invalid argument must fail up front with zero partial mutations.
                using var badSet = Exec("particle_system_set", new
                {
                    id = psHandle,
                    main = new { duration = 2.5f, maxParticles = -5 },
                });
                Assert.False(badSet.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badSet.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Equal(5f, ps.main.duration, 3);

                // Explicit null color field must return type_mismatch cleanly (not unhandled exception).
                using var nullColorErr = Exec("particle_system_set", new
                {
                    id = psHandle,
                    main = new { startColor = new { color = (object)null } },
                });
                Assert.False(nullColorErr.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("type_mismatch", nullColorErr.RootElement.GetProperty("error").GetProperty("code").GetString());

                // In Play mode, changing main.duration while playing must fail up front with zero partial mutations.
                EditorSession.IsPlaying = true;
                try
                {
                    ps.Play();
                    using var playDurErr = Exec("particle_system_set", new
                    {
                        id = psHandle,
                        main = new { duration = 3.5f, maxParticles = 999 },
                    });
                    Assert.False(playDurErr.RootElement.GetProperty("ok").GetBoolean());
                    Assert.Equal("invalid_operation", playDurErr.RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal(5f, ps.main.duration, 3);
                    Assert.Equal(1000, ps.main.maxParticles);
                }
                finally
                {
                    EditorSession.IsPlaying = false;
                }

                // Configure main, emission (rate + bursts), shape, colorOverLifetime, sizeOverLifetime, renderer.
                using var setRes = Exec("particle_system_set", new
                {
                    id = psHandle,
                    main = new
                    {
                        duration = 2.0f,
                        loop = true,
                        startLifetime = new[] { 0.4f, 0.8f },
                        startSpeed = 6.5f,
                        startSize = 0.35f,
                        startColor = new[] { 1f, 0.7f, 0.1f, 1f },
                        gravityModifier = 0.5f,
                        maxParticles = 250,
                        simulationSpace = "World",
                        playOnAwake = true,
                    },
                    emission = new
                    {
                        enabled = true,
                        rateOverTime = 40f,
                        bursts = new object[]
                        {
                            new { time = 0.0f, count = 12, cycleCount = 2, repeatInterval = 0.25f, probability = 1.0f },
                        },
                    },
                    shape = new
                    {
                        enabled = true,
                        shapeType = "Box",
                        radius = 1.5f,
                        angle = 35f,
                        boxThickness = new[] { 0.2f, 0.3f, 0.4f },
                        scale = new[] { 2f, 1f, 2f },
                    },
                    colorOverLifetime = new
                    {
                        enabled = true,
                        gradient = new
                        {
                            colorKeys = new object[]
                            {
                                new { color = new[] { 1f, 0.9f, 0.2f, 1f }, time = 0f },
                                new { color = new[] { 1f, 0.2f, 0.0f, 0f }, time = 1f },
                            },
                        },
                    },
                    sizeOverLifetime = new
                    {
                        enabled = true,
                        curve = new object[]
                        {
                            new { time = 0f, value = 1f },
                            new { time = 1f, value = 0.1f },
                        },
                    },
                    renderer = new
                    {
                        renderMode = "Billboard",
                        sortingOrder = 5,
                        minParticleSize = 0.02f,
                        maxParticleSize = 0.8f,
                    },
                    undoGroupName = "ConfigureSparkVfx",
                });
                Assert.True(setRes.RootElement.GetProperty("ok").GetBoolean(), setRes.RootElement.ToString());
                var r = setRes.RootElement.GetProperty("result");
                Assert.Equal(2.0f, r.GetProperty("main").GetProperty("duration").GetSingle(), 3);
                Assert.Equal("TwoConstants", r.GetProperty("main").GetProperty("startLifetime").GetProperty("mode").GetString());
                Assert.Equal(250, r.GetProperty("main").GetProperty("maxParticles").GetInt32());
                Assert.Equal("World", r.GetProperty("main").GetProperty("simulationSpace").GetString());
                Assert.Equal(1, r.GetProperty("emission").GetProperty("bursts").GetArrayLength());
                Assert.Equal("Box", r.GetProperty("shape").GetProperty("shapeType").GetString());
                Assert.True(r.GetProperty("colorOverLifetime").GetProperty("enabled").GetBoolean());
                Assert.True(r.GetProperty("sizeOverLifetime").GetProperty("enabled").GetBoolean());
                Assert.Equal(5, r.GetProperty("renderer").GetProperty("sortingOrder").GetInt32());

                // Verify constant burst count reports minCount == maxCount == 12.
                var burst0 = r.GetProperty("emission").GetProperty("bursts")[0];
                Assert.Equal(12, burst0.GetProperty("minCount").GetInt32());
                Assert.Equal(12, burst0.GetProperty("maxCount").GetInt32());

                // Verify Undo restores defaults and Redo re-applies all authored values.
                using var undoPs = Exec("undo", new { });
                Assert.True(undoPs.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(5f, ps.main.duration, 3);
                Assert.Equal(1000, ps.main.maxParticles);
                Assert.Equal(0, ps.emission.burstCount);
                Assert.False(ps.colorOverLifetime.enabled);
                Assert.False(ps.sizeOverLifetime.enabled);
                Assert.Equal(0, psr.sortingOrder);

                using var redoPs = Exec("redo", new { });
                Assert.True(redoPs.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2.0f, ps.main.duration, 3);
                Assert.Equal(250, ps.main.maxParticles);
                Assert.Equal(1, ps.emission.burstCount);
                Assert.True(ps.colorOverLifetime.enabled);
                Assert.True(ps.sizeOverLifetime.enabled);
                Assert.Equal(5, psr.sortingOrder);

                // Verify playOnAwake: false stops Edit-mode playback when no preview particles exist.
                var stoppedGo = new GameObject("NoAutoPlayVfx");
                stoppedGo.AddComponent<ParticleSystem>();
                using var stopSet = Exec("particle_system_set", new
                {
                    id = EditMcpBridge.MakeHandle(stoppedGo),
                    main = new { playOnAwake = false },
                });
                Assert.True(stopSet.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(stopSet.RootElement.GetProperty("result").GetProperty("state").GetProperty("isPlaying").GetBoolean());
                Object.DestroyImmediate(stoppedGo);

                // Edit-mode preview simulates particles without Play mode, and clear=true resets them.
                using var prevRes = Exec("particle_system_preview", new { id = psHandle, time = 0.4f, restart = true });
                Assert.True(prevRes.RootElement.GetProperty("ok").GetBoolean());
                Assert.True(prevRes.RootElement.GetProperty("result").GetProperty("particleCount").GetInt32() > 0);
                Assert.True(prevRes.RootElement.GetProperty("result").GetProperty("isPaused").GetBoolean());

                using var clearRes = Exec("particle_system_preview", new { id = psHandle, clear = true });
                Assert.True(clearRes.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0, clearRes.RootElement.GetProperty("result").GetProperty("particleCount").GetInt32());
                Assert.Equal(0f, clearRes.RootElement.GetProperty("result").GetProperty("time").GetSingle(), 3);

                // Standard Unity scene YAML persistence round-trip for ParticleSystem & ParticleSystemRenderer.
                string sceneYaml;
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    sceneYaml = SceneFiles.Write(SceneRegistry.Active);
                }
                Assert.NotNull(sceneYaml);
                Assert.Contains("ParticleSystem:", sceneYaml);
                Assert.Contains("lengthInSec: 2", sceneYaml);
                Assert.Contains("maxNumParticles: 250", sceneYaml);
                Assert.Contains("m_BurstCount: 1", sceneYaml);
                Assert.Contains("minScalar: 12", sceneYaml);
                Assert.Contains("ParticleSystemRenderer:", sceneYaml);
                Assert.Contains("m_SortingOrder: 5", sceneYaml);

                var reloadedDocs = UnityYamlText.Parse(sceneYaml);
                var psDoc = reloadedDocs.First(d => d.ClassId == 198);
                var psrDoc = reloadedDocs.First(d => d.ClassId == 199);
                var cloneGo = new GameObject("ReloadedVfx");
                var clonePs = cloneGo.AddComponent<ParticleSystem>();
                var clonePsr = cloneGo.GetComponent<ParticleSystemRenderer>();
                clonePs.ReadSerialized(psDoc.Body.ToNode(), null);
                clonePsr.ReadSerialized(psrDoc.Body.ToNode(), null);
                Assert.Equal(2.0f, clonePs.main.duration, 3);
                Assert.Equal(250, clonePs.main.maxParticles);
                Assert.Equal(ParticleSystemSimulationSpace.World, clonePs.main.simulationSpace);
                Assert.Equal(1, clonePs.emission.burstCount);
                Assert.Equal(ParticleSystemShapeType.Box, clonePs.shape.shapeType);
                Assert.Equal(new Vector3(2f, 1f, 2f), clonePs.shape.scale);
                Assert.True(clonePs.colorOverLifetime.enabled);
                Assert.True(clonePs.sizeOverLifetime.enabled);
                Assert.Equal(5, clonePsr.sortingOrder);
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
        public void PhysicsSettingsPackagesAndAsmdefToolsWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevReadOnly = ProjectInfo.ReadOnly;
            Vector3 prevGravity3d = Physics.gravity;
            int prevSolverIter = Physics.defaultSolverIterations;
            int prevSolverVelIter = Physics.defaultSolverVelocityIterations;
            float prevContactOffset3d = Physics.defaultContactOffset;
            bool prevReuse3d = Physics.reuseCollisionCallbacks;
            bool prevAutoSync3d = Physics.autoSyncTransforms;
            int[] prevMatrix3d = (int[])Physics.s_LayerCollisionMatrix.Clone();
            Vector2 prevGravity2d = Physics2D.gravity;
            int prevVel2d = Physics2D.velocityIterations;
            int prevPos2d = Physics2D.positionIterations;
            float prevContactOffset2d = Physics2D.defaultContactOffset;
            bool prevReuse2d = Physics2D.reuseCollisionCallbacks;
            bool prevAutoSync2d = Physics2D.autoSyncTransforms;
            int[] prevMatrix2d = (int[])Physics2D.s_LayerCollisionMatrix.Clone();

            string tempDir = Path.Combine(Path.GetTempPath(), "unbound_mcp_phys_pkg_" + Guid.NewGuid().ToString("N"));
            try
            {
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Scripts", "Gameplay"));
                Directory.CreateDirectory(Path.Combine(tempDir, "Packages"));
                Directory.CreateDirectory(Path.Combine(tempDir, "ProjectSettings"));

                File.WriteAllText(
                    Path.Combine(tempDir, "Packages", "manifest.json"),
                    "{\n" +
                    "  \"dependencies\": {\n" +
                    "    \"com.unity.ugui\": \"2.0.0\",\n" +
                    "    \"com.unity.modules.physics\": \"1.0.0\"\n" +
                    "  }\n" +
                    "}\n");
                File.WriteAllText(
                    Path.Combine(tempDir, "Packages", "packages-lock.json"),
                    "{\n" +
                    "  \"dependencies\": {\n" +
                    "    \"com.unity.ugui\": { \"version\": \"2.0.0\", \"depth\": 0, \"source\": \"builtin\", \"dependencies\": {} },\n" +
                    "    \"com.unity.modules.physics\": { \"version\": \"1.0.0\", \"depth\": 0, \"source\": \"builtin\", \"dependencies\": {} },\n" +
                    "    \"com.unity.ext.nunit\": { \"version\": \"2.0.5\", \"depth\": 1, \"source\": \"registry\", \"dependencies\": {} }\n" +
                    "  }\n" +
                    "}\n");
                File.WriteAllText(
                    Path.Combine(tempDir, "Assets", "Scripts", "Gameplay", "PlayerController.cs"),
                    "public class PlayerController {}\n");

                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.ReadOnly = false;
                SettingsAssets.Reset();
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;

                // 1. packages_list (full + filtered).
                using var pkgsAll = Exec("packages_list", new { });
                Assert.True(pkgsAll.RootElement.GetProperty("ok").GetBoolean());
                var pRes = pkgsAll.RootElement.GetProperty("result");
                Assert.True(pRes.GetProperty("hasManifest").GetBoolean());
                Assert.True(pRes.GetProperty("hasLockFile").GetBoolean());
                Assert.Equal(3, pRes.GetProperty("count").GetInt32());

                using var pkgsDirectNoBuiltin = Exec("packages_list", new { includeBuiltInModules = false, includeIndirect = false });
                Assert.Equal(1, pkgsDirectNoBuiltin.RootElement.GetProperty("result").GetProperty("count").GetInt32());
                Assert.Equal("com.unity.ugui", pkgsDirectNoBuiltin.RootElement.GetProperty("result").GetProperty("packages")[0].GetProperty("name").GetString());

                // Regression: when ProjectRootPath has no embedded package directory but ProjectPath (ProjectView) does,
                // packages_list must NOT mark built-in packages with embeddedPath!
                string fakeViewDir = Path.Combine(tempDir, "_FakeProjectView");
                Directory.CreateDirectory(Path.Combine(fakeViewDir, "Packages", "com.unity.ugui"));
                File.Copy(Path.Combine(tempDir, "Packages", "manifest.json"), Path.Combine(fakeViewDir, "Packages", "manifest.json"));
                File.Copy(Path.Combine(tempDir, "Packages", "packages-lock.json"), Path.Combine(fakeViewDir, "Packages", "packages-lock.json"));
                File.WriteAllText(
                    Path.Combine(fakeViewDir, "Packages", "com.unity.ugui", "package.json"),
                    "{\"name\":\"com.unity.ugui\",\"version\":\"2.0.0\"}\n");
                string prevRootPath = ProjectInfo.ProjectRootPath;
                ProjectInfo.ProjectPath = fakeViewDir;
                ProjectInfo.ProjectRootPath = tempDir;
                try
                {
                    using var viewPkgs = Exec("packages_list", new { search = "ugui" });
                    Assert.True(viewPkgs.RootElement.GetProperty("ok").GetBoolean());
                    var uguiPkg = viewPkgs.RootElement.GetProperty("result").GetProperty("packages")[0];
                    Assert.False(uguiPkg.TryGetProperty("embeddedPath", out _));
                }
                finally
                {
                    ProjectInfo.ProjectPath = tempDir;
                    ProjectInfo.ProjectRootPath = prevRootPath;
                }

                // 2. asmdef_create + asmdef_list + validation guards.
                using var badAsmdef = Exec("asmdef_create", new
                {
                    path = "Assets/Scripts/Gameplay/Bad.asmdef",
                    includePlatforms = new[] { "Editor" },
                    excludePlatforms = new[] { "Android" },
                });
                Assert.False(badAsmdef.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badAsmdef.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Dotfile '.asmdef' path must be rejected cleanly.
                using var dotAsmdef = Exec("asmdef_create", new { path = "Assets/.asmdef", name = "Hidden" });
                Assert.False(dotAsmdef.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", dotAsmdef.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var createdAsm = Exec("asmdef_create", new
                {
                    path = "Assets/Scripts/Gameplay/Gameplay.asmdef",
                    rootNamespace = "MyGame.Gameplay",
                    references = new[] { "UnityEngine.UI" },
                    autoReferenced = true,
                });
                Assert.True(createdAsm.RootElement.GetProperty("ok").GetBoolean(), createdAsm.RootElement.ToString());
                var asmObj = createdAsm.RootElement.GetProperty("result");
                Assert.Equal("Gameplay", asmObj.GetProperty("name").GetString());
                Assert.Equal("MyGame.Gameplay", asmObj.GetProperty("rootNamespace").GetString());
                Assert.Equal(1, asmObj.GetProperty("scriptCount").GetInt32());
                Assert.False(string.IsNullOrEmpty(asmObj.GetProperty("guid").GetString()));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Scripts", "Gameplay", "Gameplay.asmdef")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Scripts", "Gameplay", "Gameplay.asmdef.meta")));

                // Creating a parent .asmdef above an existing child .asmdef must NOT count child assembly scripts.
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Scripts", "RootScript.cs"), "public class RootScript {}\n");
                using var parentAsm = Exec("asmdef_create", new { path = "Assets/Scripts/ScriptsRoot.asmdef" });
                Assert.True(parentAsm.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, parentAsm.RootElement.GetProperty("result").GetProperty("scriptCount").GetInt32());

                // Second distinct .asmdef in the same folder is rejected per Unity rules.
                using var dupFolderAsm = Exec("asmdef_create", new { path = "Assets/Scripts/Gameplay/Other.asmdef" });
                Assert.False(dupFolderAsm.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_operation", dupFolderAsm.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var listedAsm = Exec("asmdef_list", new { });
                Assert.True(listedAsm.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2, listedAsm.RootElement.GetProperty("result").GetProperty("count").GetInt32());
                Assert.Equal("Gameplay", listedAsm.RootElement.GetProperty("result").GetProperty("assemblies")[0].GetProperty("name").GetString());

                // Read-only project guard: physics_settings_set must fail without mutating live Physics state.
                ProjectInfo.ReadOnly = true;
                try
                {
                    var gravityBefore = Physics.gravity;
                    using var roPhys = Exec("physics_settings_set", new { physics3d = new { gravity = new[] { 0f, -99f, 0f } } });
                    Assert.False(roPhys.RootElement.GetProperty("ok").GetBoolean());
                    Assert.Equal("invalid_operation", roPhys.RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal(gravityBefore, Physics.gravity);
                }
                finally
                {
                    ProjectInfo.ReadOnly = false;
                }

                // 3. Define custom layers + physics_settings_set / physics_settings_get + YAML persistence!
                using var layerSet = Exec("project_settings_set", new
                {
                    section = "layers",
                    values = new Dictionary<string, string> { ["8"] = "Player", ["9"] = "Enemy" },
                });
                Assert.True(layerSet.RootElement.GetProperty("ok").GetBoolean());

                // Unknown layer name fails up front with no partial mutations.
                using var badPhys = Exec("physics_settings_set", new
                {
                    physics3d = new
                    {
                        gravity = new[] { 0f, -20f, 0f },
                        layerCollisions = new object[] { new { layerA = "Player", layerB = "NoSuchLayer", collide = false } },
                    },
                });
                Assert.False(badPhys.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badPhys.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var physSet = Exec("physics_settings_set", new
                {
                    physics3d = new
                    {
                        gravity = new[] { 0f, -15f, 0f },
                        defaultSolverIterations = 10,
                        defaultSolverVelocityIterations = 2,
                        defaultContactOffset = 0.02f,
                        layerCollisions = new object[]
                        {
                            new { layerA = "Player", layerB = "Enemy", collide = false },
                        },
                    },
                    physics2d = new
                    {
                        gravity = new[] { 0f, -12f },
                        velocityIterations = 10,
                        positionIterations = 4,
                        defaultContactOffset = 0.015f,
                        layerCollisions = new object[]
                        {
                            new { layerA = 8, layerB = "Enemy", collide = false },
                        },
                    },
                });
                Assert.True(physSet.RootElement.GetProperty("ok").GetBoolean(), physSet.RootElement.ToString());
                // Regression: response reuseCollisionCallbacks matches newly created DynamicsManager.asset (0 = false).
                Assert.False(physSet.RootElement.GetProperty("result").GetProperty("physics3d").GetProperty("reuseCollisionCallbacks").GetBoolean());
                Assert.False(Physics.reuseCollisionCallbacks);
                Assert.True(Physics.GetIgnoreLayerCollision(8, 9));
                Assert.True(Physics.GetIgnoreLayerCollision(9, 8));
                Assert.True(Physics2D.GetIgnoreLayerCollision(8, 9));
                Assert.Equal(-15f, Physics.gravity.y, 3);
                Assert.Equal(10, Physics.defaultSolverIterations);
                Assert.Equal(-12f, Physics2D.gravity.y, 3);
                Assert.Equal(10, Physics2D.velocityIterations);
                Assert.Equal(4, Physics2D.positionIterations);

                using var physGet = Exec("physics_settings_get", new { mode = "both" });
                Assert.True(physGet.RootElement.GetProperty("ok").GetBoolean());
                var p3 = physGet.RootElement.GetProperty("result").GetProperty("physics3d");
                var p2 = physGet.RootElement.GetProperty("result").GetProperty("physics2d");
                Assert.Equal(-15f, p3.GetProperty("gravity")[1].GetSingle(), 3);
                Assert.Equal(10, p3.GetProperty("defaultSolverIterations").GetInt32());
                Assert.Equal(1, p3.GetProperty("ignoredLayerPairs").GetArrayLength());
                Assert.Equal("Player", p3.GetProperty("ignoredLayerPairs")[0].GetProperty("layerAName").GetString());
                Assert.Equal("Enemy", p3.GetProperty("ignoredLayerPairs")[0].GetProperty("layerBName").GetString());
                Assert.Equal(-12f, p2.GetProperty("gravity")[1].GetSingle(), 3);
                Assert.Equal(1, p2.GetProperty("ignoredLayerPairs").GetArrayLength());

                // Verify YAML files on disk round-trip cleanly through Physics.ReadSettings & Physics2D.ReadSettings!
                string dynPath = Path.Combine(tempDir, "ProjectSettings", "DynamicsManager.asset");
                string p2dPath = Path.Combine(tempDir, "ProjectSettings", "Physics2DSettings.asset");
                Assert.True(File.Exists(dynPath));
                Assert.True(File.Exists(p2dPath));
                string dynYaml = File.ReadAllText(dynPath);
                string p2dYaml = File.ReadAllText(p2dPath);
                Assert.Contains("m_Gravity: {x: 0, y: -15, z: 0}", dynYaml);
                Assert.Contains("m_DefaultSolverIterations: 10", dynYaml);
                Assert.Contains("m_Gravity: {x: 0, y: -12}", p2dYaml);
                Assert.Contains("m_VelocityIterations: 10", p2dYaml);

                // Reset live statics and verify YAML reloads the exact collision matrix & settings!
                Physics.gravity = Vector3.zero;
                Physics.IgnoreLayerCollision(8, 9, false);
                Assert.False(Physics.GetIgnoreLayerCollision(8, 9));
                Physics.ReadSettings(UnityYamlText.Parse(dynYaml)[0].Body.ToNode());
                Assert.Equal(-15f, Physics.gravity.y, 3);
                Assert.True(Physics.GetIgnoreLayerCollision(8, 9));

                Physics2D.gravity = Vector2.zero;
                Physics2D.IgnoreLayerCollision(8, 9, false);
                Assert.False(Physics2D.GetIgnoreLayerCollision(8, 9));
                Physics2D.ReadSettings(UnityYamlText.Parse(p2dYaml)[0].Body.ToNode());
                Assert.Equal(-12f, Physics2D.gravity.y, 3);
                Assert.True(Physics2D.GetIgnoreLayerCollision(8, 9));
            }
            finally
            {
                Array.Copy(prevMatrix3d, Physics.s_LayerCollisionMatrix, 32);
                Physics.gravity = prevGravity3d;
                Physics.defaultSolverIterations = prevSolverIter;
                Physics.defaultSolverVelocityIterations = prevSolverVelIter;
                Physics.defaultContactOffset = prevContactOffset3d;
                Physics.reuseCollisionCallbacks = prevReuse3d;
                Physics.autoSyncTransforms = prevAutoSync3d;
                Array.Copy(prevMatrix2d, Physics2D.s_LayerCollisionMatrix, 32);
                Physics2D.gravity = prevGravity2d;
                Physics2D.velocityIterations = prevVel2d;
                Physics2D.positionIterations = prevPos2d;
                Physics2D.defaultContactOffset = prevContactOffset2d;
                Physics2D.reuseCollisionCallbacks = prevReuse2d;
                Physics2D.autoSyncTransforms = prevAutoSync2d;
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ReadOnly = prevReadOnly;
                SettingsAssets.Reset();
                AssetDatabase.Invalidate();
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                try { if (Directory.Exists(tempDir)) Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void DedicatedSettingsAudioPrefabGuardsAndValidationToolsWork()
        {
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevReadOnly = ProjectInfo.ReadOnly;
            string prevProductName = ProjectInfo.ProductName;
            string prevCompanyName = ProjectInfo.CompanyName;
            string prevBundleVersion = ProjectInfo.BundleVersion;
            var prevTags = Unbound.Runtime.TagManager.Snapshot();
            var prevLayers = (string[])Unbound.Runtime.TagManager.Layers.Clone();
            var prevSorting = SortingLayer.s_Layers.ToArray();
            var prevBuildScenes = EditorBuildSettings.scenes;
            int prevQualityLevel = QualitySettings.GetQualityLevel();
            string[] prevQualityNames = QualitySettings.names;
            var prevQualitySettings = QualitySettings.s_LevelSettings;
            int prevVsync = QualitySettings.vSyncCount;
            ShadowQuality prevShadows = QualitySettings.shadows;
            ShadowResolution prevShadowRes = QualitySettings.shadowResolution;
            float prevShadowDist = QualitySettings.shadowDistance;
            int prevShadowCascades = QualitySettings.shadowCascades;
            int prevAa = QualitySettings.antiAliasing;
            int prevPixelLights = QualitySettings.pixelLightCount;
            AnisotropicFiltering prevAniso = QualitySettings.anisotropicFiltering;
            ColorSpace prevColorSpace = QualitySettings.s_ColorSpace;

            string tempDir = Path.Combine(Path.GetTempPath(), "unbound_mcp_m026_" + Guid.NewGuid().ToString("N"));
            try
            {
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Scenes"));
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Audio"));
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Materials"));
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Prefabs"));
                Directory.CreateDirectory(Path.Combine(tempDir, "ProjectSettings"));

                // Seed two scene files + metas, a material, a texture, a prefab, and a WAV file.
                string sceneAGuid = "11111111111111111111111111111101";
                string sceneBGuid = "11111111111111111111111111111102";
                string matGuid = "22222222222222222222222222222201";
                string texGuid = "33333333333333333333333333333301";
                string audioGuid = "44444444444444444444444444444401";
                string missingGuid = "deadbeefdeadbeefdeadbeefdeadbeef";

                File.WriteAllText(Path.Combine(tempDir, "Assets", "Scenes", "LevelA.unity"), "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Scenes", "LevelA.unity.meta"), $"fileFormatVersion: 2\nguid: {sceneAGuid}\nDefaultImporter:\n  userData: \n");
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Scenes", "LevelB.unity"), "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Scenes", "LevelB.unity.meta"), $"fileFormatVersion: 2\nguid: {sceneBGuid}\nDefaultImporter:\n  userData: \n");
                File.WriteAllBytes(Path.Combine(tempDir, "Assets", "Materials", "Albedo.png"), new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 });
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Materials", "Albedo.png.meta"), $"fileFormatVersion: 2\nguid: {texGuid}\nTextureImporter:\n  userData: \n");
                File.WriteAllText(
                    Path.Combine(tempDir, "Assets", "Materials", "Hero.mat"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: Hero\n" +
                    $"  m_SavedProperties:\n    m_TexEnvs:\n    - _MainTex:\n        m_Texture: {{fileID: 2800000, guid: {texGuid}, type: 3}}\n");
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Materials", "Hero.mat.meta"), $"fileFormatVersion: 2\nguid: {matGuid}\nNativeFormatImporter:\n  userData: \n");
                File.WriteAllText(
                    Path.Combine(tempDir, "Assets", "Prefabs", "BrokenProp.prefab"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n" +
                    "--- !u!1 &100\nGameObject:\n  m_Name: BrokenProp\n  m_IsActive: 1\n" +
                    "--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n  m_Father: {fileID: 0}\n  m_LocalScale: {x: 0, y: 1, z: 1}\n" +
                    $"--- !u!23 &102\nMeshRenderer:\n  m_GameObject: {{fileID: 100}}\n  m_Materials:\n  - {{fileID: 2100000, guid: {matGuid}, type: 2}}\n  - {{fileID: 2100000, guid: {missingGuid}, type: 2}}\n" +
                    $"--- !u!114 &103\nMonoBehaviour:\n  m_GameObject: {{fileID: 100}}\n  m_Script: {{fileID: 11500000, guid: {missingGuid}, type: 3}}\n" +
                    "--- !u!64 &104\nMeshCollider:\n  m_GameObject: {fileID: 100}\n  m_Mesh: {fileID: 0}\n");
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Prefabs", "BrokenProp.prefab.meta"), "fileFormatVersion: 2\nguid: 55555555555555555555555555555501\nPrefabImporter:\n  userData: \n");
                File.WriteAllBytes(Path.Combine(tempDir, "Assets", "Audio", "Ping.wav"), new byte[44]);
                File.WriteAllText(
                    Path.Combine(tempDir, "Assets", "Audio", "Ping.wav.meta"),
                    $"fileFormatVersion: 2\nguid: {audioGuid}\nAudioImporter:\n  externalObjects: {{}}\n  serializedVersion: 8\n" +
                    "  defaultSettings:\n    serializedVersion: 2\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 1\n    conversionMode: 0\n    preloadAudioData: 1\n" +
                    "  platformSettingOverrides: {}\n  forceToMono: 0\n  normalize: 1\n  loadInBackground: 0\n  ambisonic: 0\n  3D: 1\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n");

                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.ReadOnly = false;
                SettingsAssets.Reset();
                AssetDatabase.List(
                    "[{\"guid\":\"" + sceneAGuid + "\",\"path\":\"Assets/Scenes/LevelA.unity\",\"kind\":\"scene\"}," +
                    "{\"guid\":\"" + sceneBGuid + "\",\"path\":\"Assets/Scenes/LevelB.unity\",\"kind\":\"scene\"}," +
                    "{\"guid\":\"" + matGuid + "\",\"path\":\"Assets/Materials/Hero.mat\",\"kind\":\"material\"}," +
                    "{\"guid\":\"" + texGuid + "\",\"path\":\"Assets/Materials/Albedo.png\",\"kind\":\"texture\"}," +
                    "{\"guid\":\"" + audioGuid + "\",\"path\":\"Assets/Audio/Ping.wav\",\"kind\":\"audio\"}," +
                    "{\"guid\":\"55555555555555555555555555555501\",\"path\":\"Assets/Prefabs/BrokenProp.prefab\",\"kind\":\"prefab\"}]");
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                Undo.ClearAll();
                CleanupOpenScenes();

                // ── 1. tags_layers_get / tags_layers_set ──────────────────────────────────────
                // Regression (P2-4): invalid tags_layers_set must NOT materialize TagManager.asset on disk.
                string tagMgrPath = Path.Combine(tempDir, "ProjectSettings", "TagManager.asset");
                Assert.False(File.Exists(tagMgrPath));
                using var tlInvalidBeforeCreate = Exec("tags_layers_set", new
                {
                    layers = new { set = new object[] { new { index = 5, name = "Illegal" } } },
                });
                Assert.False(tlInvalidBeforeCreate.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(File.Exists(tagMgrPath));

                using var tlSet = Exec("tags_layers_set", new
                {
                    tags = new { add = new[] { "Hazard", "Pickup" } },
                    layers = new
                    {
                        set = new object[] { new { index = 8, name = "Hero" }, new { index = 9, name = "Foe" } },
                        add = new[] { "TriggerZone" },
                    },
                    sortingLayers = new
                    {
                        add = new object[] { "Background", new { name = "Characters", locked = true }, "Foreground" },
                    },
                });
                Assert.True(tlSet.RootElement.GetProperty("ok").GetBoolean(), tlSet.RootElement.ToString());
                var tlRes = tlSet.RootElement.GetProperty("result");
                Assert.True(tlRes.GetProperty("saved").GetBoolean());
                Assert.Equal(2, tlRes.GetProperty("tags").GetProperty("custom").GetArrayLength());
                Assert.Equal(4, tlRes.GetProperty("sortingLayers").GetArrayLength());

                // Rename + reorder + remove controls
                using var tlEdit = Exec("tags_layers_set", new
                {
                    tags = new
                    {
                        rename = new object[] { new { from = "Hazard", to = "Trap" } },
                        remove = new[] { "Pickup" },
                    },
                    layers = new
                    {
                        rename = new object[] { new { from = "Foe", to = "Enemy" } },
                        remove = new object[] { "TriggerZone" },
                    },
                    sortingLayers = new
                    {
                        rename = new object[] { new { from = "Characters", to = "Actors" } },
                        reorder = new[] { "Background", "Default", "Actors", "Foreground" },
                    },
                });
                Assert.True(tlEdit.RootElement.GetProperty("ok").GetBoolean(), tlEdit.RootElement.ToString());
                string tagMgrYaml = File.ReadAllText(Path.Combine(tempDir, "ProjectSettings", "TagManager.asset"));
                Assert.Contains("Trap", tagMgrYaml);
                Assert.DoesNotContain("Pickup", tagMgrYaml);
                Assert.Contains("Enemy", tagMgrYaml);
                Assert.Contains("Actors", tagMgrYaml);

                // Built-in protection controls: layer 0..7, built-in tag, and Default sorting layer MUST fail with zero mutation.
                using var badLayer = Exec("tags_layers_set", new
                {
                    layers = new { set = new object[] { new { index = 5, name = "HackedUI" } } },
                });
                Assert.False(badLayer.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badLayer.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badTag = Exec("tags_layers_set", new { tags = new { remove = new[] { "Player" } } });
                Assert.False(badTag.RootElement.GetProperty("ok").GetBoolean());

                using var badSort = Exec("tags_layers_set", new { sortingLayers = new { remove = new[] { "Default" } } });
                Assert.False(badSort.RootElement.GetProperty("ok").GetBoolean());

                // ── 2. build_settings_get / build_settings_set ────────────────────────────────
                using var bsSet = Exec("build_settings_set", new
                {
                    scenes = new object[]
                    {
                        new { path = "Assets/Scenes/LevelA.unity", enabled = true },
                        new { path = "Assets/Scenes/LevelB.unity", enabled = false },
                    },
                });
                Assert.True(bsSet.RootElement.GetProperty("ok").GetBoolean(), bsSet.RootElement.ToString());
                var bsRes = bsSet.RootElement.GetProperty("result");
                Assert.Equal(2, bsRes.GetProperty("count").GetInt32());
                Assert.Equal(1, bsRes.GetProperty("enabledCount").GetInt32());
                Assert.Equal(sceneAGuid, bsRes.GetProperty("scenes")[0].GetProperty("guid").GetString());

                using var bsToggle = Exec("build_settings_set", new
                {
                    setEnabled = new object[] { new { path = "Assets/Scenes/LevelB.unity", enabled = true } },
                    reorder = new[] { "Assets/Scenes/LevelB.unity", "Assets/Scenes/LevelA.unity" },
                });
                Assert.True(bsToggle.RootElement.GetProperty("ok").GetBoolean(), bsToggle.RootElement.ToString());
                Assert.Equal("Assets/Scenes/LevelB.unity", bsToggle.RootElement.GetProperty("result").GetProperty("scenes")[0].GetProperty("path").GetString());
                Assert.Equal(2, bsToggle.RootElement.GetProperty("result").GetProperty("enabledCount").GetInt32());
                string buildYaml = File.ReadAllText(Path.Combine(tempDir, "ProjectSettings", "EditorBuildSettings.asset"));
                Assert.Contains("Assets/Scenes/LevelB.unity", buildYaml);
                Assert.Contains(sceneBGuid, buildYaml);

                // Missing scene rejected when requireExisting=true (default)
                using var bsMissing = Exec("build_settings_set", new { add = new[] { "Assets/Scenes/DoesNotExist.unity" } });
                Assert.False(bsMissing.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", bsMissing.RootElement.GetProperty("error").GetProperty("code").GetString());

                // ── 3. quality_settings_get / quality_settings_set ────────────────────────────
                // Regression (P2-4): invalid quality_settings_set must NOT materialize QualitySettings.asset on disk.
                string qualityAssetPath = Path.Combine(tempDir, "ProjectSettings", "QualitySettings.asset");
                Assert.False(File.Exists(qualityAssetPath));
                using var qsInvalidBeforeCreate = Exec("quality_settings_set", new { currentLevel = "NonExistentLevel" });
                Assert.False(qsInvalidBeforeCreate.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(File.Exists(qualityAssetPath));

                // Regression (Battle-Test #5): quality_settings_get before QualitySettings.asset exists
                // must expose the exact 6 standard Unity levels that quality_settings_set materializes.
                using var qsInit = Exec("quality_settings_get", new { level = "High" });
                Assert.True(qsInit.RootElement.GetProperty("ok").GetBoolean(), qsInit.RootElement.ToString());
                Assert.Equal(6, qsInit.RootElement.GetProperty("result").GetProperty("levelCount").GetInt32());
                Assert.Equal("High", qsInit.RootElement.GetProperty("result").GetProperty("selectedLevelName").GetString());

                using var qsSet = Exec("quality_settings_set", new
                {
                    currentLevel = "High",
                    vSyncCount = 0,
                    shadows = "HardOnly",
                    shadowResolution = "VeryHigh",
                    shadowDistance = 120.5f,
                    shadowCascades = 2,
                    antiAliasing = 4,
                    pixelLightCount = 6,
                    anisotropicFiltering = "ForceEnable",
                });
                Assert.True(qsSet.RootElement.GetProperty("ok").GetBoolean(), qsSet.RootElement.ToString());
                var qsRes = qsSet.RootElement.GetProperty("result");
                Assert.Equal("High", qsRes.GetProperty("currentLevelName").GetString());
                var qSettings = qsRes.GetProperty("settings");
                Assert.Equal(0, qSettings.GetProperty("vSyncCount").GetInt32());
                Assert.Equal("HardOnly", qSettings.GetProperty("shadows").GetString());
                Assert.Equal("VeryHigh", qSettings.GetProperty("shadowResolution").GetString());
                Assert.Equal(120.5f, qSettings.GetProperty("shadowDistance").GetSingle(), 2);
                Assert.Equal(2, qSettings.GetProperty("shadowCascades").GetInt32());
                Assert.Equal(4, qSettings.GetProperty("antiAliasing").GetInt32());
                Assert.Equal(6, qSettings.GetProperty("pixelLightCount").GetInt32());
                Assert.Equal("ForceEnable", qSettings.GetProperty("anisotropicFiltering").GetString());
                Assert.Equal(0, QualitySettings.vSyncCount);
                Assert.Equal(4, QualitySettings.antiAliasing);
                Assert.Equal(6, QualitySettings.pixelLightCount);
                Assert.Equal(AnisotropicFiltering.ForceEnable, QualitySettings.anisotropicFiltering);
                string qualityYaml = File.ReadAllText(Path.Combine(tempDir, "ProjectSettings", "QualitySettings.asset"));
                Assert.Contains("m_CurrentQuality: 3", qualityYaml);
                Assert.Contains("shadowDistance: 120.5", qualityYaml);

                // Invalid antiAliasing value must reject cleanly without mutating
                using var qsBad = Exec("quality_settings_set", new { antiAliasing = 3, pixelLightCount = 99 });
                Assert.False(qsBad.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", qsBad.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Equal(6, QualitySettings.pixelLightCount);

                // ── 4. player_settings_get / player_settings_set ──────────────────────────────
                using var psSet = Exec("player_settings_set", new
                {
                    productName = "M026TestApp",
                    companyName = "TestOrg",
                    bundleVersion = "2.1.0",
                    defaultScreenWidth = 1280,
                    defaultScreenHeight = 720,
                    runInBackground = false,
                    fullScreenMode = "Windowed",
                    colorSpace = "Linear",
                    scriptingDefineSymbols = new[] { "FEATURE_A", "FEATURE_B" },
                });
                Assert.True(psSet.RootElement.GetProperty("ok").GetBoolean(), psSet.RootElement.ToString());
                var psRes = psSet.RootElement.GetProperty("result");
                Assert.Equal("M026TestApp", psRes.GetProperty("productName").GetString());
                Assert.Equal("TestOrg", psRes.GetProperty("companyName").GetString());
                Assert.Equal("2.1.0", psRes.GetProperty("bundleVersion").GetString());
                Assert.Equal("Linear", psRes.GetProperty("colorSpace").GetString());
                Assert.False(psRes.GetProperty("runInBackground").GetBoolean());

                // ── 5. audio_source_get / audio_source_set + Undo/Redo + YAML round-trip ──────
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
                var audioGo = new GameObject("SfxEmitter");
                var audioSrc = audioGo.AddComponent<AudioSource>();
                string audioGoHandle = EditMcpBridge.MakeHandle(audioGo);

                // Regression (Battle-Test #5): AudioSource must not report isPlaying=true in Interactive Edit mode.
                using var asInit = Exec("audio_source_get", new { id = audioGoHandle });
                Assert.True(asInit.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(asInit.RootElement.GetProperty("result").GetProperty("isPlaying").GetBoolean());

                using var asBad = Exec("audio_source_set", new { id = audioGoHandle, volume = 0.5f, priority = 999 });
                Assert.False(asBad.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", asBad.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Equal(1f, audioSrc.volume, 3); // Zero partial mutation!

                using var asSet = Exec("audio_source_set", new
                {
                    id = audioGoHandle,
                    volume = 0.65f,
                    pitch = 1.25f,
                    loop = true,
                    playOnAwake = false,
                    mute = true,
                    spatialBlend = 0.85f,
                    minDistance = 2.5f,
                    maxDistance = 75f,
                    rolloffMode = "Linear",
                    dopplerLevel = 0.4f,
                    priority = 64,
                    panStereo = -0.25f,
                    undoGroupName = "ConfigureSfx",
                });
                Assert.True(asSet.RootElement.GetProperty("ok").GetBoolean(), asSet.RootElement.ToString());
                var asRes = asSet.RootElement.GetProperty("result");
                Assert.Equal(0.65f, asRes.GetProperty("volume").GetSingle(), 3);
                Assert.Equal(1.25f, asRes.GetProperty("pitch").GetSingle(), 3);
                Assert.True(asRes.GetProperty("loop").GetBoolean());
                Assert.False(asRes.GetProperty("playOnAwake").GetBoolean());
                Assert.True(asRes.GetProperty("mute").GetBoolean());
                Assert.Equal(0.85f, asRes.GetProperty("spatialBlend").GetSingle(), 3);
                Assert.Equal("Linear", asRes.GetProperty("rolloffMode").GetString());
                Assert.Equal(64, asRes.GetProperty("priority").GetInt32());

                using var asUndo = Exec("undo", new { });
                Assert.True(asUndo.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1f, audioSrc.volume, 3);
                Assert.False(audioSrc.loop);
                Assert.Equal(0f, audioSrc.spatialBlend, 3);

                using var asRedo = Exec("redo", new { });
                Assert.True(asRedo.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0.65f, audioSrc.volume, 3);
                Assert.True(audioSrc.loop);
                Assert.Equal(0.85f, audioSrc.spatialBlend, 3);

                string audioSceneYaml;
                using (TestRelease.Pin(TestRelease.Measured))
                    audioSceneYaml = SceneFiles.Write(SceneRegistry.Active);
                Assert.Contains("AudioSource:", audioSceneYaml);
                Assert.Contains("m_Volume: 0.65", audioSceneYaml);
                Assert.Contains("m_Pitch: 1.25", audioSceneYaml);
                Assert.Contains("Loop: 1", audioSceneYaml);
                Assert.Contains("rolloffMode: 1", audioSceneYaml);
                var parsedAudioDoc = UnityYamlText.Parse(audioSceneYaml).First(d => d.ClassId == 82);
                var reloadedAudioGo = new GameObject("ReloadedAudio");
                var reloadedAudio = reloadedAudioGo.AddComponent<AudioSource>();
                reloadedAudio.ReadSerialized(parsedAudioDoc.Body.ToNode(), null);
                Assert.Equal(0.65f, reloadedAudio.volume, 3);
                Assert.Equal(1.25f, reloadedAudio.pitch, 3);
                Assert.True(reloadedAudio.loop);
                Assert.Equal(0.85f, reloadedAudio.spatialBlend, 3);
                Assert.Equal(AudioRolloffMode.Linear, reloadedAudio.rolloffMode);
                Assert.Equal(64, reloadedAudio.priority);

                // ── 6. audio_import_get / audio_import_set ────────────────────────────────────
                using var aiSet = Exec("audio_import_set", new
                {
                    path = "Assets/Audio/Ping.wav",
                    forceToMono = true,
                    loadInBackground = true,
                    ambisonic = false,
                    defaultSampleSettings = new
                    {
                        loadType = "Streaming",
                        compressionFormat = "PCM",
                        quality = 0.75f,
                        sampleRateSetting = "OptimizeSampleRate",
                    },
                });
                Assert.True(aiSet.RootElement.GetProperty("ok").GetBoolean(), aiSet.RootElement.ToString());
                var aiRes = aiSet.RootElement.GetProperty("result");
                Assert.True(aiRes.GetProperty("forceToMono").GetBoolean());
                Assert.True(aiRes.GetProperty("loadInBackground").GetBoolean());
                Assert.Equal("Streaming", aiRes.GetProperty("defaultSampleSettings").GetProperty("loadType").GetString());
                Assert.Equal("PCM", aiRes.GetProperty("defaultSampleSettings").GetProperty("compressionFormat").GetString());
                Assert.Equal("OptimizeSampleRate", aiRes.GetProperty("defaultSampleSettings").GetProperty("sampleRateSetting").GetString());
                string pingMeta = File.ReadAllText(Path.Combine(tempDir, "Assets", "Audio", "Ping.wav.meta"));
                Assert.Contains("forceToMono: 1", pingMeta);
                Assert.Contains("loadInBackground: 1", pingMeta);
                Assert.Contains("loadType: 2", pingMeta);
                Assert.Contains("compressionFormat: 0", pingMeta);

                // Conflicting top-level vs nested defaultSampleSettings must fail cleanly
                using var aiConflict = Exec("audio_import_set", new
                {
                    path = "Assets/Audio/Ping.wav",
                    loadType = "DecompressOnLoad",
                    defaultSampleSettings = new { loadType = "Streaming" },
                });
                Assert.False(aiConflict.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", aiConflict.RootElement.GetProperty("error").GetProperty("code").GetString());

                // ── 7. ReadOnly & Play-mode guards on every mutating settings/audio/prefab tool ──
                ProjectInfo.ReadOnly = true;
                try
                {
                    Assert.Equal("invalid_operation", Exec("tags_layers_set", new { tags = new { add = new[] { "RoTag" } } }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("build_settings_set", new { scenes = Array.Empty<object>() }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("quality_settings_set", new { vSyncCount = 1 }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("player_settings_set", new { productName = "Blocked" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("audio_import_set", new { path = "Assets/Audio/Ping.wav", forceToMono = false }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("prefab_override_apply", new { id = audioGoHandle }).RootElement.GetProperty("error").GetProperty("code").GetString());
                }
                finally
                {
                    ProjectInfo.ReadOnly = false;
                }

                EditorSession.IsPlaying = true;
                try
                {
                    Assert.Equal("invalid_phase", Exec("tags_layers_set", new { tags = new { add = new[] { "PlayTag" } } }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("build_settings_set", new { scenes = Array.Empty<object>() }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("quality_settings_set", new { vSyncCount = 1 }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("audio_import_set", new { path = "Assets/Audio/Ping.wav", forceToMono = false }).RootElement.GetProperty("error").GetProperty("code").GetString());
                }
                finally
                {
                    EditorSession.IsPlaying = false;
                }

                // ── 8. scene_validate (live scene + standalone broken prefab) ─────────────────
                CleanupOpenScenes();
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
                var cam1 = new GameObject("Cam1");
                cam1.AddComponent<AudioListener>();
                var cam2 = new GameObject("Cam2");
                cam2.AddComponent<AudioListener>();
                var badColGo = new GameObject("BadCollider");
                badColGo.transform.localScale = new Vector3(1f, 0f, 1f);
                badColGo.AddComponent<BoxCollider>();
                var badMeshColGo = new GameObject("EmptyMeshCol");
                badMeshColGo.AddComponent<MeshCollider>();
                // Regression (P2-3): flipped 2D sprite/collider with negative X scale must NOT be flagged as invalid_collider_scale.
                var flipped2DGo = new GameObject("FlippedSprite2D");
                flipped2DGo.transform.localScale = new Vector3(-1f, 1f, 1f);
                flipped2DGo.AddComponent<BoxCollider2D>();

                using var valLive = Exec("scene_validate", new { });
                Assert.True(valLive.RootElement.GetProperty("ok").GetBoolean());
                var vl = valLive.RootElement.GetProperty("result");
                Assert.False(vl.GetProperty("ok").GetBoolean());
                var codes = vl.GetProperty("issues").EnumerateArray().Select(i => i.GetProperty("code").GetString()).ToHashSet();
                Assert.Contains("duplicate_audio_listener", codes);
                Assert.Contains("invalid_collider_scale", codes);
                Assert.Contains("missing_mesh_collider_mesh", codes);
                Assert.Contains("scene_unsaved", codes);
                Assert.DoesNotContain(vl.GetProperty("issues").EnumerateArray(),
                    i => i.GetProperty("gameObjectPath").GetString() == "FlippedSprite2D");

                // Validate standalone broken prefab file (missing script, missing asset ref, zero scale collider, missing MeshCollider.sharedMesh)
                using var valPrefab = Exec("scene_validate", new { assetPath = "Assets/Prefabs/BrokenProp.prefab" });
                Assert.True(valPrefab.RootElement.GetProperty("ok").GetBoolean());
                var vp = valPrefab.RootElement.GetProperty("result");
                Assert.False(vp.GetProperty("ok").GetBoolean());
                var prefabCodes = vp.GetProperty("issues").EnumerateArray().Select(i => i.GetProperty("code").GetString()).ToHashSet();
                Assert.Contains("missing_script", prefabCodes);
                Assert.Contains("missing_asset_reference", prefabCodes);
                Assert.Contains("missing_mesh_collider_mesh", prefabCodes);
                Assert.Contains("invalid_collider_scale", prefabCodes);

                // ── 9. asset_dependencies (direct + recursive + missing GUID + referencers) ───
                using var depsRes = Exec("asset_dependencies", new
                {
                    path = "Assets/Prefabs/BrokenProp.prefab",
                    recursive = true,
                });
                Assert.True(depsRes.RootElement.GetProperty("ok").GetBoolean(), depsRes.RootElement.ToString());
                var dr = depsRes.RootElement.GetProperty("result");
                var directGuids = dr.GetProperty("directDependencies").EnumerateArray().ToDictionary(e => e.GetProperty("guid").GetString(), e => e.GetProperty("exists").GetBoolean());
                Assert.True(directGuids[matGuid]);
                Assert.False(directGuids[missingGuid]);
                var recGuids = dr.GetProperty("dependencies").EnumerateArray().Select(e => e.GetProperty("guid").GetString()).ToHashSet();
                Assert.Contains(texGuid, recGuids);

                using var refsRes = Exec("asset_dependencies", new
                {
                    path = "Assets/Materials/Hero.mat",
                    recursive = false,
                    includeReferencers = true,
                });
                Assert.True(refsRes.RootElement.GetProperty("ok").GetBoolean(), refsRes.RootElement.ToString());
                var refPaths = refsRes.RootElement.GetProperty("result").GetProperty("referencers").EnumerateArray().Select(e => e.GetProperty("path").GetString()).ToList();
                Assert.Contains("Assets/Prefabs/BrokenProp.prefab", refPaths);
            }
            finally
            {
                CleanupOpenScenes();
                Unbound.Runtime.TagManager.RestoreSnapshot(prevTags);
                Array.Copy(prevLayers, Unbound.Runtime.TagManager.Layers, 32);
                SortingLayer.s_Layers.Clear();
                SortingLayer.s_Layers.AddRange(prevSorting);
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ReadOnly = prevReadOnly;
                ProjectInfo.ProductName = prevProductName;
                ProjectInfo.CompanyName = prevCompanyName;
                ProjectInfo.BundleVersion = prevBundleVersion;
                SettingsAssets.Reset();
                AssetDatabase.Invalidate();
                EditorBuildSettings.scenes = prevBuildScenes;
                QualitySettings.Internal_SetNames(prevQualityNames);
                QualitySettings.s_LevelSettings = prevQualitySettings;
                QualitySettings.SetQualityLevel(prevQualityLevel, false);
                QualitySettings.vSyncCount = prevVsync;
                QualitySettings.shadows = prevShadows;
                QualitySettings.shadowResolution = prevShadowRes;
                QualitySettings.shadowDistance = prevShadowDist;
                QualitySettings.shadowCascades = prevShadowCascades;
                QualitySettings.antiAliasing = prevAa;
                QualitySettings.pixelLightCount = prevPixelLights;
                QualitySettings.anisotropicFiltering = prevAniso;
                QualitySettings.s_ColorSpace = prevColorSpace;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                Undo.ClearAll();
                try { if (Directory.Exists(tempDir)) Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        public enum Wave5Difficulty
        {
            Easy = 0,
            Normal = 1,
            Hard = 2,
        }

        [Serializable]
        public struct Wave5NestedStats
        {
            public float multiplier;
            public int maxWave;
        }

        public sealed class McpWave5TestConfig : ScriptableObject
        {
            public string title = "DefaultTitle";
            public int level = 1;
            public bool hardcore = false;
            public Wave5Difficulty difficulty = Wave5Difficulty.Normal;
            public Vector3 spawnPoint = Vector3.zero;
            public Color themeColor = Color.white;
            public string[] tags = new[] { "alpha" };
            public Wave5NestedStats nested = new Wave5NestedStats { multiplier = 1.0f, maxWave = 5 };
            public Material themeMaterial;
            [HideInInspector]
            public int hiddenSecret = 42;
        }

        [Fact]
        public void NavMeshScriptableObjectsMaterialsCameraLightAndUndoToolsEndToEnd()
        {
            string tempDir = Path.Combine(Path.GetTempPath(), "unbound_mcp_wave5_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
            Directory.CreateDirectory(Path.Combine(tempDir, "ProjectSettings"));

            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevReadOnly = ProjectInfo.ReadOnly;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;

            NavMeshAreas.Ensure();
            var prevAreaNames = (string[])NavMeshAreas.Names.Clone();
            var prevAreaCosts = (float[])NavMeshAreas.Costs.Clone();
            var prevAgents = new List<(string Name, UnityEngine.AI.NavMeshBuildSettings Settings)>(NavMeshAreas.Agents);

            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.ReadOnly = false;
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                AssetDatabase.Invalidate();
                Undo.ClearAll();

                // Seed a custom project shader file and register test shaders in standalone mode.
                Directory.CreateDirectory(Path.Combine(tempDir, "Assets", "Shaders"));
                const string wave5ShaderSrc = @"Shader ""Custom/Wave5Test"" {
                    Properties {
                        _MainTex (""Albedo (RGB)"", 2D) = ""white"" {}
                        _Color (""Color"", Color) = (1, 1, 1, 1)
                        _Metallic (""Metallic"", Range(0, 1)) = 0.0
                        _Glossiness (""Smoothness"", Range(0, 1)) = 0.5
                    }
                    SubShader { Pass { } }
                }";
                const string wave5AltSrc = @"Shader ""Custom/Wave5Unlit"" {
                    Properties { _Color (""Color"", Color) = (1, 1, 1, 1) }
                    SubShader { Pass { } }
                }";
                File.WriteAllText(Path.Combine(tempDir, "Assets", "Shaders", "Wave5Custom.shader"), wave5ShaderSrc);
                var wave5Shader = ShaderUtil.CreateShaderAsset(wave5ShaderSrc);
                var wave5AltShader = ShaderUtil.CreateShaderAsset(wave5AltSrc);
                AssetDatabase.ImportAsset("Assets/Shaders/Wave5Custom.shader", ImportAssetOptions.ForceUpdate);

                // ── 1. navmesh_settings_get / navmesh_settings_set ────────────────────────────
                using var nmGet0 = Exec("navmesh_settings_get", new { });
                Assert.True(nmGet0.RootElement.GetProperty("ok").GetBoolean(), nmGet0.RootElement.ToString());
                Assert.True(nmGet0.RootElement.GetProperty("result").GetProperty("agents").GetArrayLength() >= 1);

                using var nmSet = Exec("navmesh_settings_set", new
                {
                    areas = new object[]
                    {
                        new { index = 3, name = "Mud", cost = 3.5f },
                        new { index = 2, cost = 2.5f },
                    },
                    agents = new object[]
                    {
                        new { agentTypeID = 0, agentRadius = 0.5f, agentHeight = 2.0f, agentSlope = 45.0f, stepHeight = 0.4f },
                        new { name = "Ogre", create = true, agentRadius = 1.2f, agentHeight = 3.0f, agentSlope = 35.0f, stepHeight = 0.9f },
                    },
                });
                Assert.True(nmSet.RootElement.GetProperty("ok").GetBoolean(), nmSet.RootElement.ToString());
                var nmSetRes = nmSet.RootElement.GetProperty("result");
                Assert.True(nmSetRes.GetProperty("exists").GetBoolean());
                Assert.Contains(nmSetRes.GetProperty("areas").EnumerateArray(),
                    a => a.GetProperty("index").GetInt32() == 3
                        && a.GetProperty("name").GetString() == "Mud"
                        && MathF.Abs(a.GetProperty("cost").GetSingle() - 3.5f) < 1e-4f);
                Assert.Contains(nmSetRes.GetProperty("agents").EnumerateArray(),
                    ag => ag.GetProperty("name").GetString() == "Ogre"
                        && MathF.Abs(ag.GetProperty("agentRadius").GetSingle() - 1.2f) < 1e-4f
                        && MathF.Abs(ag.GetProperty("stepHeight").GetSingle() - 0.9f) < 1e-4f);
                string navAreasYaml = File.ReadAllText(Path.Combine(tempDir, "ProjectSettings", "NavMeshAreas.asset"));
                Assert.Contains("NavMeshProjectSettings:", navAreasYaml);
                Assert.Contains("name: Mud", navAreasYaml);
                Assert.Contains("- Ogre", navAreasYaml);

                // Edge cases: cannot rename built-in area 0 or remove agentTypeID 0.
                using var badRename = Exec("navmesh_settings_set", new { areas = new object[] { new { index = 0, name = "Renamed" } } });
                Assert.False(badRename.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badRename.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badRemove = Exec("navmesh_settings_set", new { removeAgentTypeIDs = new[] { 0 } });
                Assert.False(badRemove.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badRemove.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Regression (P2-1): create: true on existing ID rejected; create: false on unknown name rejected; empty rename rejected.
                using var badCreateExistingId = Exec("navmesh_settings_set", new
                {
                    agents = new object[] { new { agentTypeID = 0, name = "DupHumanoid", create = true } },
                });
                Assert.False(badCreateExistingId.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("already_exists", badCreateExistingId.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badUnknownName = Exec("navmesh_settings_set", new
                {
                    agents = new object[] { new { name = "TypoAgent", agentRadius = 0.7f } },
                });
                Assert.False(badUnknownName.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badUnknownName.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badEmptyName = Exec("navmesh_settings_set", new
                {
                    agents = new object[] { new { agentTypeID = 0, name = "   " } },
                });
                Assert.False(badEmptyName.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badEmptyName.RootElement.GetProperty("error").GetProperty("code").GetString());

                // ── 2. navmesh_bake / navmesh_query / navmesh_clear ───────────────────────────
                CleanupOpenScenes();
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

                using var floorRes = Exec("gameobject_create", new
                {
                    name = "WalkableFloor",
                    primitive = "Plane",
                    position = new[] { 0f, 0f, 0f },
                    localScale = new[] { 2f, 1f, 2f }, // 20x20m walkable area (-10..10 on X & Z)
                });
                Assert.True(floorRes.RootElement.GetProperty("ok").GetBoolean());

                using var wallRes = Exec("gameobject_create", new
                {
                    name = "CenterWall",
                    primitive = "Cube",
                    position = new[] { 0f, 1f, 0f },
                    localScale = new[] { 1f, 2f, 10f }, // blocks straight line X=-5..5 at Z=0, open around |Z|>5
                });
                Assert.True(wallRes.RootElement.GetProperty("ok").GetBoolean());

                using var bakeRes = Exec("navmesh_bake", new
                {
                    agentRadius = 0.5f,
                    agentHeight = 2.0f,
                    agentSlope = 45.0f,
                    stepHeight = 0.4f,
                    saveAsset = true,
                    assetPath = "Assets/Nav/Wave5NavMesh.asset",
                });
                Assert.True(bakeRes.RootElement.GetProperty("ok").GetBoolean(), bakeRes.RootElement.ToString());
                var br = bakeRes.RootElement.GetProperty("result");
                Assert.True(br.GetProperty("baked").GetBoolean());
                Assert.True(br.GetProperty("tileCount").GetInt32() >= 1);
                Assert.True(br.GetProperty("polygonCount").GetInt32() > 0);
                Assert.True(br.GetProperty("vertexCount").GetInt32() > 0);
                Assert.True(br.GetProperty("saved").GetBoolean());
                Assert.False(string.IsNullOrEmpty(br.GetProperty("assetGuid").GetString()));
                string savedNavMeshPath = Path.Combine(tempDir, "Assets", "Nav", "Wave5NavMesh.asset");
                Assert.True(File.Exists(savedNavMeshPath));
                Assert.True(File.Exists(savedNavMeshPath + ".meta"));

                // Regression (P2-7): invalid numeric collectGeometry rejected cleanly.
                using var badGeom = Exec("navmesh_bake", new { collectGeometry = "999", saveAsset = false });
                Assert.False(badGeom.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badGeom.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Regression (P2-8): reload persisted NavMesh.asset YAML via NavMeshData.ReadSerialized and verify tile + path round-trip!
                {
                    var navDocs = UnityYamlText.Parse(File.ReadAllText(savedNavMeshPath));
                    Assert.Single(navDocs);
                    var reloadedData = new UnityEngine.AI.NavMeshData();
                    reloadedData.ReadSerialized(navDocs[0].Body.ToNode(), null);
                    Assert.Equal(br.GetProperty("tileCount").GetInt32(), reloadedData.m_Tiles.Count);
                    Assert.True(reloadedData.m_Tiles.Sum(t => t.header.polyCount) > 0);
                    UnityEngine.Object.DestroyImmediate(reloadedData);
                }

                // SamplePosition hit on walkable floor vs miss far off-mesh.
                using var sampleHit = Exec("navmesh_query", new
                {
                    operation = "sample_position",
                    position = new[] { -5f, 0.2f, 0f },
                    maxDistance = 2.0f,
                });
                Assert.True(sampleHit.RootElement.GetProperty("ok").GetBoolean(), sampleHit.RootElement.ToString());
                Assert.True(sampleHit.RootElement.GetProperty("result").GetProperty("hit").GetBoolean());

                using var sampleMiss = Exec("navmesh_query", new
                {
                    operation = "sample_position",
                    position = new[] { 50f, 0f, 50f },
                    maxDistance = 1.0f,
                });
                Assert.True(sampleMiss.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(sampleMiss.RootElement.GetProperty("result").GetProperty("hit").GetBoolean());
                Assert.Equal(JsonValueKind.Null, sampleMiss.RootElement.GetProperty("result").GetProperty("position").ValueKind);

                // CalculatePath detours around the center wall (straight distance = 10.0m, detour > 10.5m).
                using var pathAround = Exec("navmesh_query", new
                {
                    operation = "calculate_path",
                    sourcePosition = new[] { -5f, 0f, 0f },
                    targetPosition = new[] { 5f, 0f, 0f },
                });
                Assert.True(pathAround.RootElement.GetProperty("ok").GetBoolean(), pathAround.RootElement.ToString());
                var pa = pathAround.RootElement.GetProperty("result");
                Assert.True(pa.GetProperty("found").GetBoolean());
                Assert.Equal("PathComplete", pa.GetProperty("status").GetString());
                Assert.True(pa.GetProperty("cornerCount").GetInt32() >= 3, pa.ToString());
                Assert.True(pa.GetProperty("totalLength").GetSingle() > 10.5f, pa.ToString());

                // Query must also work in Play mode!
                EditorSession.IsPlaying = true;
                try
                {
                    using var playQuery = Exec("navmesh_query", new
                    {
                        operation = "sample_position",
                        position = new[] { -5f, 0f, 0f },
                        maxDistance = 2.0f,
                    });
                    Assert.True(playQuery.RootElement.GetProperty("ok").GetBoolean());
                    Assert.True(playQuery.RootElement.GetProperty("result").GetProperty("hit").GetBoolean());
                }
                finally
                {
                    EditorSession.IsPlaying = false;
                }

                // Blocking wall across entire width -> unreachable side gives PathPartial/PathInvalid (not PathComplete).
                using var fullWall = Exec("gameobject_create", new
                {
                    name = "FullWall",
                    primitive = "Cube",
                    position = new[] { 0f, 1f, 0f },
                    localScale = new[] { 1f, 2f, 24f },
                });
                using var bakeBlocked = Exec("navmesh_bake", new { saveAsset = false });
                Assert.True(bakeBlocked.RootElement.GetProperty("ok").GetBoolean());
                using var blockedPath = Exec("navmesh_query", new
                {
                    operation = "calculate_path",
                    sourcePosition = new[] { -5f, 0f, 0f },
                    targetPosition = new[] { 5f, 0f, 0f },
                });
                Assert.True(blockedPath.RootElement.GetProperty("ok").GetBoolean());
                Assert.NotEqual("PathComplete", blockedPath.RootElement.GetProperty("result").GetProperty("status").GetString());

                // Regression (P1-1): navmesh_clear with invalid or non-.asset path fails atomically without clearing live NavMesh!
                using var badClearTraversal = Exec("navmesh_clear", new { deleteAsset = true, assetPath = "../escape.asset" });
                Assert.False(badClearTraversal.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badClearTraversal.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var badClearNonAsset = Exec("navmesh_clear", new { deleteAsset = true, assetPath = "Assets/Shaders/Wave5Custom.shader" });
                Assert.False(badClearNonAsset.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badClearNonAsset.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Shaders", "Wave5Custom.shader")));
                // Live NavMesh must still be intact after the rejected clear calls.
                Assert.True(Exec("navmesh_query", new { operation = "sample_position", position = new[] { -5f, 0f, 0f }, maxDistance = 2.0f })
                    .RootElement.GetProperty("result").GetProperty("hit").GetBoolean());

                // navmesh_clear clears live world & deletes asset.
                using var clearRes = Exec("navmesh_clear", new
                {
                    all = true,
                    deleteAsset = true,
                    assetPath = "Assets/Nav/Wave5NavMesh.asset",
                });
                Assert.True(clearRes.RootElement.GetProperty("ok").GetBoolean(), clearRes.RootElement.ToString());
                Assert.True(clearRes.RootElement.GetProperty("result").GetProperty("cleared").GetBoolean());
                Assert.True(clearRes.RootElement.GetProperty("result").GetProperty("deletedAsset").GetBoolean());
                Assert.False(File.Exists(Path.Combine(tempDir, "Assets", "Nav", "Wave5NavMesh.asset")));

                using var sampleAfterClear = Exec("navmesh_query", new
                {
                    operation = "sample_position",
                    position = new[] { -5f, 0f, 0f },
                    maxDistance = 2.0f,
                });
                Assert.False(sampleAfterClear.RootElement.GetProperty("result").GetProperty("hit").GetBoolean());

                // ── 3. shader_list / material_create / material_get / material_set + Undo ─────
                using var shadersAll = Exec("shader_list", new { });
                Assert.True(shadersAll.RootElement.GetProperty("ok").GetBoolean());
                var shaderNames = shadersAll.RootElement.GetProperty("result").GetProperty("shaders")
                    .EnumerateArray().Select(s => s.GetProperty("name").GetString()).ToHashSet();
                Assert.Contains("Standard", shaderNames);
                Assert.Contains("Unlit/Color", shaderNames);
                Assert.Contains("Custom/Wave5Test", shaderNames);
                Assert.DoesNotContain(shaderNames, n => n.StartsWith("Hidden/", StringComparison.OrdinalIgnoreCase));

                using var shadersFiltered = Exec("shader_list", new { filter = "Wave5Test" });
                Assert.Equal(1, shadersFiltered.RootElement.GetProperty("result").GetProperty("returned").GetInt32());

                // Invalid shader fails cleanly without creating file.
                using var badMat = Exec("material_create", new { path = "Assets/Materials/Bad.mat", shader = "No/Such/Shader" });
                Assert.False(badMat.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badMat.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.False(File.Exists(Path.Combine(tempDir, "Assets", "Materials", "Bad.mat")));

                using var matCreate = Exec("material_create", new
                {
                    path = "Assets/Materials/Wave5Hero.mat",
                    shader = "Custom/Wave5Test",
                    properties = new Dictionary<string, object>
                    {
                        ["_Color"] = new[] { 0.2f, 0.4f, 0.8f, 1.0f },
                        ["_Metallic"] = 0.75f,
                        ["_Glossiness"] = 0.6f,
                    },
                    keywords = new[] { "_EMISSION" },
                    renderQueue = 2500,
                    enableInstancing = true,
                    doubleSidedGI = true,
                });
                Assert.True(matCreate.RootElement.GetProperty("ok").GetBoolean(), matCreate.RootElement.ToString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Materials", "Wave5Hero.mat")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Materials", "Wave5Hero.mat.meta")));

                // Duplicate without overwrite rejected.
                using var dupMat = Exec("material_create", new { path = "Assets/Materials/Wave5Hero.mat", shader = "Custom/Wave5Test" });
                Assert.False(dupMat.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("already_exists", dupMat.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var matGet = Exec("material_get", new { path = "Assets/Materials/Wave5Hero.mat" });
                Assert.True(matGet.RootElement.GetProperty("ok").GetBoolean(), matGet.RootElement.ToString());
                var mg = matGet.RootElement.GetProperty("result");
                Assert.Equal("Custom/Wave5Test", mg.GetProperty("shader").GetProperty("name").GetString());
                Assert.Equal(2500, mg.GetProperty("renderQueue").GetInt32());
                Assert.True(mg.GetProperty("enableInstancing").GetBoolean());
                Assert.True(mg.GetProperty("doubleSidedGI").GetBoolean());
                Assert.Contains("_EMISSION", mg.GetProperty("enabledKeywords").EnumerateArray().Select(k => k.GetString()));
                Assert.Equal(0.75f, mg.GetProperty("properties").GetProperty("_Metallic").GetProperty("value").GetSingle(), 3);

                // material_set with shader switch, color, keywords, scale/offset + Undo rollback!
                using var matSet = Exec("material_set", new
                {
                    path = "Assets/Materials/Wave5Hero.mat",
                    properties = new Dictionary<string, object>
                    {
                        ["_Color"] = new[] { 0.9f, 0.1f, 0.1f, 1.0f },
                        ["_Metallic"] = 0.25f,
                        ["_MainTex"] = new { scale = new[] { 2f, 3f }, offset = new[] { 0.5f, 0.25f } },
                    },
                    enableKeywords = new[] { "_NORMALMAP" },
                    disableKeywords = new[] { "_EMISSION" },
                    renderQueue = 3000,
                    enableInstancing = false,
                    undoGroupName = "Edit Wave5Hero Material",
                });
                Assert.True(matSet.RootElement.GetProperty("ok").GetBoolean(), matSet.RootElement.ToString());
                var ms = matSet.RootElement.GetProperty("result");
                Assert.Equal(3000, ms.GetProperty("renderQueue").GetInt32());
                Assert.False(ms.GetProperty("enableInstancing").GetBoolean());
                Assert.Equal(0.25f, ms.GetProperty("properties").GetProperty("_Metallic").GetProperty("value").GetSingle(), 3);
                Assert.Equal(2f, ms.GetProperty("properties").GetProperty("_MainTex").GetProperty("scale")[0].GetSingle(), 3);
                Assert.Contains("_NORMALMAP", ms.GetProperty("enabledKeywords").EnumerateArray().Select(k => k.GetString()));
                Assert.DoesNotContain("_EMISSION", ms.GetProperty("enabledKeywords").EnumerateArray().Select(k => k.GetString()));

                // Undo material_set -> verifies full rollback!
                using var undoMat = Exec("undo_redo", new { action = "undo", steps = 1 });
                Assert.True(undoMat.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, undoMat.RootElement.GetProperty("result").GetProperty("performed").GetInt32());

                using var matAfterUndo = Exec("material_get", new { path = "Assets/Materials/Wave5Hero.mat" });
                var mau = matAfterUndo.RootElement.GetProperty("result");
                Assert.Equal(2500, mau.GetProperty("renderQueue").GetInt32());
                Assert.True(mau.GetProperty("enableInstancing").GetBoolean());
                Assert.Equal(0.75f, mau.GetProperty("properties").GetProperty("_Metallic").GetProperty("value").GetSingle(), 3);
                Assert.Contains("_EMISSION", mau.GetProperty("enabledKeywords").EnumerateArray().Select(k => k.GetString()));

                // Redo material_set -> restores modified values!
                using var redoMat = Exec("undo_redo", new { action = "redo", steps = 1 });
                Assert.Equal(1, redoMat.RootElement.GetProperty("result").GetProperty("performed").GetInt32());
                using var matAfterRedo = Exec("material_get", new { path = "Assets/Materials/Wave5Hero.mat" });
                Assert.Equal(3000, matAfterRedo.RootElement.GetProperty("result").GetProperty("renderQueue").GetInt32());

                // Regression (P1-3): switching shader while passing old-shader-only property must fail atomically with not_found.
                using var badSwitchWithOldProp = Exec("material_set", new
                {
                    path = "Assets/Materials/Wave5Hero.mat",
                    shader = "Custom/Wave5Unlit",
                    properties = new Dictionary<string, object> { ["_Metallic"] = 0.5f },
                });
                Assert.False(badSwitchWithOldProp.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badSwitchWithOldProp.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Equal("Custom/Wave5Test", Exec("material_get", new { path = "Assets/Materials/Wave5Hero.mat" })
                    .RootElement.GetProperty("result").GetProperty("shader").GetProperty("name").GetString());

                // Shader switch + Undo rollback.
                using var matSwitchShader = Exec("material_set", new
                {
                    path = "Assets/Materials/Wave5Hero.mat",
                    shader = "Custom/Wave5Unlit",
                    undoGroupName = "Switch Wave5 Shader",
                });
                Assert.True(matSwitchShader.RootElement.GetProperty("ok").GetBoolean(), matSwitchShader.RootElement.ToString());
                Assert.Equal("Custom/Wave5Unlit", matSwitchShader.RootElement.GetProperty("result").GetProperty("shader").GetProperty("name").GetString());
                using var undoShaderSwitch = Exec("undo_redo", new { action = "undo", steps = 1 });
                Assert.Equal("Custom/Wave5Test", Exec("material_get", new { path = "Assets/Materials/Wave5Hero.mat" })
                    .RootElement.GetProperty("result").GetProperty("shader").GetProperty("name").GetString());

                // Clean up temporary test shaders at end via local references (also unregistered in finally).
                Shader.Unregister(wave5AltShader);
                Object.DestroyImmediate(wave5AltShader);

                // ── 4. scriptable_object_create / get / set + Undo ────────────────────────────
                using var badSoType = Exec("scriptable_object_create", new { typeName = "NonExistentSOType", path = "Assets/Configs/Bad.asset" });
                Assert.False(badSoType.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", badSoType.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var soCreate = Exec("scriptable_object_create", new
                {
                    typeName = "McpWave5TestConfig",
                    path = "Assets/Configs/Wave5Config.asset",
                    fields = new Dictionary<string, object>
                    {
                        ["title"] = "Arena",
                        ["level"] = 7,
                        ["hardcore"] = true,
                        ["difficulty"] = "Hard",
                        ["spawnPoint"] = new[] { 1f, 2f, 3f },
                        ["themeColor"] = new[] { 0.1f, 0.8f, 0.3f, 1.0f },
                        ["tags"] = new[] { "boss", "pvp" },
                        ["nested"] = new { multiplier = 2.5f, maxWave = 12 },
                        ["themeMaterial"] = "Assets/Materials/Wave5Hero.mat",
                    },
                });
                Assert.True(soCreate.RootElement.GetProperty("ok").GetBoolean(), soCreate.RootElement.ToString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Configs", "Wave5Config.asset")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets", "Configs", "Wave5Config.asset.meta")));

                using var soGet = Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset" });
                Assert.True(soGet.RootElement.GetProperty("ok").GetBoolean(), soGet.RootElement.ToString());
                var soFields = soGet.RootElement.GetProperty("result").GetProperty("fields");
                Assert.Equal("Arena", soFields.GetProperty("title").GetString());
                Assert.Equal(7, soFields.GetProperty("level").GetInt32());
                Assert.True(soFields.GetProperty("hardcore").GetBoolean());
                Assert.Equal("Hard", soFields.GetProperty("difficulty").GetProperty("name").GetString());
                Assert.Equal(2.5f, soFields.GetProperty("nested").GetProperty("multiplier").GetSingle(), 3);
                Assert.Equal(2, soFields.GetProperty("tags").GetArrayLength());
                Assert.Equal("Assets/Materials/Wave5Hero.mat", soFields.GetProperty("themeMaterial").GetProperty("assetPath").GetString());
                Assert.False(soFields.TryGetProperty("hiddenSecret", out _));

                // Regression (P2-2): includeHidden: true surfaces [HideInInspector] fields.
                using var soGetHidden = Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset", includeHidden = true });
                Assert.True(soGetHidden.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(42, soGetHidden.RootElement.GetProperty("result").GetProperty("fields").GetProperty("hiddenSecret").GetInt32());

                // Regression (P2-4): m_Script cannot be mutated via scriptable_object_set.
                using var soBadScript = Exec("scriptable_object_set", new
                {
                    path = "Assets/Configs/Wave5Config.asset",
                    fields = new Dictionary<string, object> { ["m_Script"] = (object)null },
                });
                Assert.False(soBadScript.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", soBadScript.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var soSingleField = Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset", field = "nested.maxWave" });
                Assert.True(soSingleField.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(12, soSingleField.RootElement.GetProperty("result").GetProperty("value").GetInt32());

                // Atomic failure on bad field leaves existing values untouched.
                using var soBadPatch = Exec("scriptable_object_set", new
                {
                    path = "Assets/Configs/Wave5Config.asset",
                    fields = new Dictionary<string, object> { ["level"] = 99, ["doesNotExist"] = 1 },
                });
                Assert.False(soBadPatch.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("not_found", soBadPatch.RootElement.GetProperty("error").GetProperty("code").GetString());
                Assert.Equal(7, Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset", field = "level" })
                    .RootElement.GetProperty("result").GetProperty("value").GetInt32());

                using var soSet = Exec("scriptable_object_set", new
                {
                    path = "Assets/Configs/Wave5Config.asset",
                    fields = new Dictionary<string, object>
                    {
                        ["title"] = "Colosseum",
                        ["level"] = 15,
                        ["nested.multiplier"] = 4.0f,
                    },
                    undoGroupName = "Patch Wave5Config",
                });
                Assert.True(soSet.RootElement.GetProperty("ok").GetBoolean(), soSet.RootElement.ToString());
                Assert.Equal(15, soSet.RootElement.GetProperty("result").GetProperty("fields").GetProperty("level").GetInt32());
                Assert.Equal(4.0f, soSet.RootElement.GetProperty("result").GetProperty("fields").GetProperty("nested").GetProperty("multiplier").GetSingle(), 3);

                // Undo ScriptableObject patch -> rolls back cleanly!
                using var undoSo = Exec("undo_redo", new { action = "undo", steps = 1 });
                Assert.Equal(1, undoSo.RootElement.GetProperty("result").GetProperty("performed").GetInt32());
                Assert.Equal(7, Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset", field = "level" })
                    .RootElement.GetProperty("result").GetProperty("value").GetInt32());
                using var redoSo = Exec("undo_redo", new { action = "redo", steps = 1 });
                Assert.Equal(1, redoSo.RootElement.GetProperty("result").GetProperty("performed").GetInt32());
                Assert.Equal(15, Exec("scriptable_object_get", new { path = "Assets/Configs/Wave5Config.asset", field = "level" })
                    .RootElement.GetProperty("result").GetProperty("value").GetInt32());

                // ── 5. light_configure & camera_configure + undo_history_get + undo_redo ──────
                Undo.ClearAll();
                using var lightGo = Exec("gameobject_create", new { name = "KeyLight" });
                string lightGoId = lightGo.RootElement.GetProperty("result").GetProperty("id").GetString();
                using var addLight = Exec("component_add", new { gameObjectId = lightGoId, type = "Light" });
                Assert.True(addLight.RootElement.GetProperty("ok").GetBoolean());

                using var camGo = Exec("gameobject_create", new { name = "HeroCam" });
                string camGoId = camGo.RootElement.GetProperty("result").GetProperty("id").GetString();
                using var addCam = Exec("component_add", new { gameObjectId = camGoId, type = "Camera" });
                Assert.True(addCam.RootElement.GetProperty("ok").GetBoolean());

                // Read-only configure does not mutate or push Undo.
                Undo.ClearAll();
                using var lightRead = Exec("light_configure", new { id = lightGoId });
                Assert.True(lightRead.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(lightRead.RootElement.GetProperty("result").GetProperty("modified").GetBoolean());
                using var camRead = Exec("camera_configure", new { id = camGoId });
                Assert.True(camRead.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(camRead.RootElement.GetProperty("result").GetProperty("modified").GetBoolean());
                using var histEmpty = Exec("undo_history_get", new { });
                Assert.Equal(0, histEmpty.RootElement.GetProperty("result").GetProperty("undoCount").GetInt32());

                // Regression (P1-2 & P2-5): Play-mode light/camera configure must not push phantom Undo groups, and undo_redo rejects Play mode.
                EditorSession.IsPlaying = true;
                try
                {
                    using var playLight = Exec("light_configure", new { id = lightGoId, intensity = 1.5f });
                    Assert.True(playLight.RootElement.GetProperty("ok").GetBoolean());
                    using var playCam = Exec("camera_configure", new { id = camGoId, fieldOfView = 65f });
                    Assert.True(playCam.RootElement.GetProperty("ok").GetBoolean());
                    using var histAfterPlay = Exec("undo_history_get", new { });
                    Assert.Equal(0, histAfterPlay.RootElement.GetProperty("result").GetProperty("undoCount").GetInt32());
                    using var playUndoBlocked = Exec("undo_redo", new { action = "undo" });
                    Assert.False(playUndoBlocked.RootElement.GetProperty("ok").GetBoolean());
                    Assert.Equal("invalid_phase", playUndoBlocked.RootElement.GetProperty("error").GetProperty("code").GetString());
                }
                finally
                {
                    EditorSession.IsPlaying = false;
                }
                // Reset defaults for Edit-mode undo test below.
                Exec("light_configure", new { id = lightGoId, intensity = 1.0f }).Dispose();
                Exec("camera_configure", new { id = camGoId, fieldOfView = 60f }).Dispose();
                Undo.ClearAll();

                // Invalid clip planes rejected with zero mutation.
                using var badCam = Exec("camera_configure", new { id = camGoId, nearClipPlane = 50f, farClipPlane = 10f });
                Assert.False(badCam.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badCam.RootElement.GetProperty("error").GetProperty("code").GetString());

                using var lightWrite = Exec("light_configure", new
                {
                    id = lightGoId,
                    type = "Spot",
                    color = new[] { 1f, 0.8f, 0.5f, 1f },
                    intensity = 3.5f,
                    range = 25f,
                    spotAngle = 55f,
                    shadows = "Soft",
                    shadowStrength = 0.85f,
                    shadowBias = 0.08f,
                    cullingMask = new[] { "Default", "UI" },
                    lightmapBakeType = "Mixed",
                    undoGroupName = "Configure KeyLight",
                });
                Assert.True(lightWrite.RootElement.GetProperty("ok").GetBoolean(), lightWrite.RootElement.ToString());
                var lw = lightWrite.RootElement.GetProperty("result");
                Assert.True(lw.GetProperty("modified").GetBoolean());
                Assert.Equal("Spot", lw.GetProperty("type").GetString());
                Assert.Equal(3.5f, lw.GetProperty("intensity").GetSingle(), 3);
                Assert.Equal(55f, lw.GetProperty("spotAngle").GetSingle(), 3);
                Assert.Equal("Soft", lw.GetProperty("shadows").GetString());
                Assert.Equal("Mixed", lw.GetProperty("lightmapBakeType").GetString());
                Assert.Equal((1 << 0) | (1 << 5), lw.GetProperty("cullingMask").GetInt32());

                using var camWrite = Exec("camera_configure", new
                {
                    id = camGoId,
                    clearFlags = "SolidColor",
                    backgroundColor = new[] { 0.05f, 0.1f, 0.2f, 1f },
                    fieldOfView = 72f,
                    orthographic = true,
                    orthographicSize = 8.5f,
                    nearClipPlane = 0.25f,
                    farClipPlane = 500f,
                    depth = 2f,
                    cullingMask = -1,
                    rect = new { x = 0.1f, y = 0.1f, width = 0.8f, height = 0.8f },
                    allowHDR = false,
                    allowMSAA = false,
                    undoGroupName = "Configure HeroCam",
                });
                Assert.True(camWrite.RootElement.GetProperty("ok").GetBoolean(), camWrite.RootElement.ToString());
                var cw = camWrite.RootElement.GetProperty("result");
                Assert.True(cw.GetProperty("modified").GetBoolean());
                Assert.Equal("SolidColor", cw.GetProperty("clearFlags").GetString());
                Assert.Equal(72f, cw.GetProperty("fieldOfView").GetSingle(), 3);
                Assert.True(cw.GetProperty("orthographic").GetBoolean());
                Assert.Equal(8.5f, cw.GetProperty("orthographicSize").GetSingle(), 3);
                Assert.Equal(500f, cw.GetProperty("farClipPlane").GetSingle(), 3);
                Assert.False(cw.GetProperty("allowHDR").GetBoolean());
                Assert.False(cw.GetProperty("allowMSAA").GetBoolean());

                // Inspect undo history (exact 1:1 group count == 2!) and perform 2-step undo + 2-step redo!
                using var hist = Exec("undo_history_get", new { limit = 10 });
                Assert.True(hist.RootElement.GetProperty("ok").GetBoolean());
                var h = hist.RootElement.GetProperty("result");
                Assert.True(h.GetProperty("canUndo").GetBoolean());
                Assert.False(h.GetProperty("canRedo").GetBoolean());
                Assert.Equal(2, h.GetProperty("undoCount").GetInt32());
                Assert.Equal(2, h.GetProperty("undoStack").GetArrayLength());
                Assert.Equal("Configure KeyLight", h.GetProperty("undoStack")[0].GetString());
                Assert.Equal("Configure HeroCam", h.GetProperty("undoStack")[1].GetString());
                Assert.Equal("Configure HeroCam", h.GetProperty("latestUndo").GetString());

                using var undoTwo = Exec("undo_redo", new { action = "undo", steps = 2 });
                Assert.True(undoTwo.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(2, undoTwo.RootElement.GetProperty("result").GetProperty("performed").GetInt32());
                Assert.Equal(0, undoTwo.RootElement.GetProperty("result").GetProperty("undoCount").GetInt32());
                Assert.Equal(2, undoTwo.RootElement.GetProperty("result").GetProperty("redoCount").GetInt32());
                Assert.True(undoTwo.RootElement.GetProperty("result").GetProperty("canRedo").GetBoolean());

                // Verify both Camera and Light rolled back!
                using var camRolledBack = Exec("camera_configure", new { id = camGoId });
                Assert.False(camRolledBack.RootElement.GetProperty("result").GetProperty("orthographic").GetBoolean());
                Assert.Equal(60f, camRolledBack.RootElement.GetProperty("result").GetProperty("fieldOfView").GetSingle(), 2);

                using var lightRolledBack = Exec("light_configure", new { id = lightGoId });
                Assert.NotEqual("Spot", lightRolledBack.RootElement.GetProperty("result").GetProperty("type").GetString());
                Assert.Equal(1f, lightRolledBack.RootElement.GetProperty("result").GetProperty("intensity").GetSingle(), 2);

                // Redo 2 steps -> restores both!
                using var redoTwo = Exec("undo_redo", new { action = "redo", steps = 2 });
                Assert.Equal(2, redoTwo.RootElement.GetProperty("result").GetProperty("performed").GetInt32());
                Assert.Equal(2, redoTwo.RootElement.GetProperty("result").GetProperty("undoCount").GetInt32());
                Assert.Equal(0, redoTwo.RootElement.GetProperty("result").GetProperty("redoCount").GetInt32());
                Assert.Equal("Spot", Exec("light_configure", new { id = lightGoId }).RootElement.GetProperty("result").GetProperty("type").GetString());
                Assert.True(Exec("camera_configure", new { id = camGoId }).RootElement.GetProperty("result").GetProperty("orthographic").GetBoolean());

                // Regression (P2-5): undo_redo rejected while explicit undo group is open.
                using var openGrp = Exec("undo_begin_group", new { name = "ExplicitGroup" });
                Assert.True(openGrp.RootElement.GetProperty("ok").GetBoolean());
                using var blockedDuringGroup = Exec("undo_redo", new { action = "undo" });
                Assert.False(blockedDuringGroup.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_operation", blockedDuringGroup.RootElement.GetProperty("error").GetProperty("code").GetString());
                Exec("undo_end_group", new { }).Dispose();

                // batch_execute with undoGroupName must reject undo_redo cleanly.
                using var badBatchUndo = Exec("batch_execute", new
                {
                    undoGroupName = "Grouped",
                    operations = new object[] { new { tool = "undo_redo", arguments = new { action = "undo" } } },
                });
                Assert.False(badBatchUndo.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("disallowed_in_batch", badBatchUndo.RootElement.GetProperty("error").GetProperty("code").GetString());
            }
            finally
            {
                Exec("navmesh_clear", new { all = true }).Dispose();
                CleanupOpenScenes();
                foreach (var s in Resources.FindObjectsOfTypeAll<Shader>())
                {
                    if (s != null && (s.name == "Custom/Wave5Test" || s.name == "Custom/Wave5Unlit"))
                    {
                        Shader.Unregister(s);
                        Object.DestroyImmediate(s);
                    }
                }
                Array.Copy(prevAreaNames, NavMeshAreas.Names, NavMeshAreas.Names.Length);
                Array.Copy(prevAreaCosts, NavMeshAreas.Costs, NavMeshAreas.Costs.Length);
                NavMeshAreas.Agents.Clear();
                NavMeshAreas.Agents.AddRange(prevAgents);
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ReadOnly = prevReadOnly;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                AssetDatabase.Invalidate();
                Undo.ClearAll();
                try { if (Directory.Exists(tempDir)) Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }

        [Fact]
        public void Wave6_Terrain_Physics_Diagnostics_Scripts_And_SpriteAtlas_Tools()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            string prevProjectPath = ProjectInfo.ProjectPath;
            bool prevReadOnly = ProjectInfo.ReadOnly;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevInteractive = EditorSession.InteractiveEditMode;

            string tempDir = Path.Combine(Path.GetTempPath(), "unbound_mcp_wave6_" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(tempDir, "Assets"));
            Directory.CreateDirectory(Path.Combine(tempDir, "ProjectSettings"));

            try
            {
                ProjectInfo.ProjectPath = tempDir;
                ProjectInfo.ReadOnly = false;
                EditorSession.IsPlaying = false;
                EditorSession.InteractiveEditMode = true;
                AssetDatabase.Invalidate();
                Undo.ClearAll();

                using var newScene = Exec("scene_new", new { setup = "EmptyScene", mode = "Single" });
                Assert.True(newScene.RootElement.GetProperty("ok").GetBoolean());

                // ── 1. Terrain Authoring (create, heights_get, heights_set, layers_set + Undo + YAML) ──
                using var tCreate = Exec("terrain_create", new
                {
                    name = "TestTerrain",
                    assetPath = "Assets/Terrain/TestTerrainData.asset",
                    width = 80f,
                    length = 80f,
                    height = 40f,
                    heightmapResolution = 33,
                    alphamapResolution = 32,
                    baseMapResolution = 64,
                    addCollider = true,
                    position = new[] { -40f, 0f, -40f },
                });
                Assert.True(tCreate.RootElement.GetProperty("ok").GetBoolean(), tCreate.RootElement.ToString());
                var tc = tCreate.RootElement.GetProperty("result");
                string terrainGoId = tc.GetProperty("id").GetString();
                Assert.Equal(33, tc.GetProperty("heightmapResolution").GetInt32());
                Assert.Equal(32, tc.GetProperty("alphamapResolution").GetInt32());
                Assert.NotNull(tc.GetProperty("colliderId").GetString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Terrain/TestTerrainData.asset")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Terrain/TestTerrainData.asset.meta")));

                // Overwrite guard
                using var dupTerrain = Exec("terrain_create", new { name = "Dup", assetPath = "Assets/Terrain/TestTerrainData.asset" });
                Assert.False(dupTerrain.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("already_exists", dupTerrain.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Initial heights get
                using var hInit = Exec("terrain_heights_get", new { id = terrainGoId, maxGridSize = 9 });
                Assert.True(hInit.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(0f, hInit.RootElement.GetProperty("result").GetProperty("max").GetSingle(), 4);
                Assert.Equal(9, hInit.RootElement.GetProperty("result").GetProperty("gridWidth").GetInt32());
                Assert.True(hInit.RootElement.GetProperty("result").GetProperty("downsampled").GetBoolean());

                // Flat fill + brush raise + brush smooth + 2D patch + Undo/Redo!
                using var hFlat = Exec("terrain_heights_set", new { id = terrainGoId, mode = "flat", value = 0.2f });
                Assert.True(hFlat.RootElement.GetProperty("ok").GetBoolean(), hFlat.RootElement.ToString());
                Assert.Equal(0.2f, hFlat.RootElement.GetProperty("result").GetProperty("avg").GetSingle(), 2);

                using var hBrush = Exec("terrain_heights_set", new
                {
                    id = terrainGoId,
                    mode = "brush",
                    brushOp = "raise",
                    center = new[] { 0.5f, 0.5f },
                    radius = 0.3f,
                    strength = 0.4f,
                    falloff = "smooth",
                    undoGroupName = "Raise Hill",
                });
                Assert.True(hBrush.RootElement.GetProperty("ok").GetBoolean(), hBrush.RootElement.ToString());
                float peakAfterRaise = hBrush.RootElement.GetProperty("result").GetProperty("max").GetSingle();
                Assert.True(peakAfterRaise > 0.55f, $"Expected hill peak > 0.55, got {peakAfterRaise}");

                using var hSmooth = Exec("terrain_heights_set", new
                {
                    id = terrainGoId,
                    mode = "brush",
                    brushOp = "smooth",
                    center = new[] { 0.5f, 0.5f },
                    radius = 0.3f,
                    strength = 0.5f,
                });
                Assert.True(hSmooth.RootElement.GetProperty("ok").GetBoolean());

                using var hPatch = Exec("terrain_heights_set", new
                {
                    id = terrainGoId,
                    mode = "patch",
                    x = 0,
                    y = 0,
                    heights = new[]
                    {
                        new[] { 0.1f, 0.2f },
                        new[] { 0.3f, 0.4f },
                    },
                });
                Assert.True(hPatch.RootElement.GetProperty("ok").GetBoolean());

                // Undo patch -> corner (1,1) returns to 0.2f
                Exec("undo_redo", new { action = "undo", steps = 1 }).Dispose();
                using var hCheck = Exec("terrain_heights_get", new { id = terrainGoId, x = 0, y = 0, width = 2, height = 2 });
                Assert.Equal(0.2f, hCheck.RootElement.GetProperty("result").GetProperty("heights")[1][1].GetSingle(), 2);

                // Terrain layers + alphamap splat painting + Undo!
                using var tLayers = Exec("terrain_layers_set", new
                {
                    id = terrainGoId,
                    layers = new object[]
                    {
                        new { assetPath = "Assets/Terrain/Grass.terrainlayer", tileSize = new[] { 10f, 10f }, smoothness = 0.2f },
                        new { assetPath = "Assets/Terrain/Rock.terrainlayer", tileSize = new[] { 6f, 6f }, metallic = 0.1f },
                    },
                    paint = new
                    {
                        layerIndex = 1,
                        center = new[] { 0.5f, 0.5f },
                        radius = 0.35f,
                        weight = 0.9f,
                        falloff = "hard",
                    },
                    undoGroupName = "Paint Rock",
                });
                Assert.True(tLayers.RootElement.GetProperty("ok").GetBoolean(), tLayers.RootElement.ToString());
                Assert.Equal(2, tLayers.RootElement.GetProperty("result").GetProperty("layerCount").GetInt32());
                Assert.Equal(1, tLayers.RootElement.GetProperty("result").GetProperty("paintedOps").GetInt32());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Terrain/Grass.terrainlayer")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Terrain/Rock.terrainlayer")));
                string tdYaml = File.ReadAllText(Path.Combine(tempDir, "Assets/Terrain/TestTerrainData.asset"));
                Assert.Contains("TerrainData:", tdYaml);
                Assert.Contains("Texture2D:", tdYaml);

                // Undo layers_set -> layerCount reverts to 0; redo -> back to 2
                Exec("undo_redo", new { action = "undo", steps = 1 }).Dispose();
                var terrainObj = ObjectRegistry.All(typeof(Terrain)).FirstOrDefault() as Terrain;
                Assert.NotNull(terrainObj);
                Assert.Empty(terrainObj.terrainData.terrainLayers);
                Exec("undo_redo", new { action = "redo", steps = 1 }).Dispose();
                Assert.Equal(2, terrainObj.terrainData.terrainLayers.Length);

                // ── 2. Physics Materials, Colliders (3D + 2D) & Rigidbodies (3D + 2D) ─────────
                using var pm3 = Exec("physics_material_create", new
                {
                    path = "Assets/Physics/Bouncy.physicMaterial",
                    dynamicFriction = 0.25f,
                    staticFriction = 0.4f,
                    bounciness = 0.85f,
                    frictionCombine = "Minimum",
                    bounceCombine = "Maximum",
                });
                Assert.True(pm3.RootElement.GetProperty("ok").GetBoolean(), pm3.RootElement.ToString());
                Assert.Equal("3d", pm3.RootElement.GetProperty("result").GetProperty("dimension").GetString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Physics/Bouncy.physicMaterial")));

                using var pm2 = Exec("physics_material_create", new
                {
                    path = "Assets/Physics/Ice2D.physicsMaterial2D",
                    friction = 0.05f,
                    bounciness = 0.3f,
                    frictionCombine = "Minimum",
                    bounceCombine = "Average",
                });
                Assert.True(pm2.RootElement.GetProperty("ok").GetBoolean(), pm2.RootElement.ToString());
                Assert.Equal("2d", pm2.RootElement.GetProperty("result").GetProperty("dimension").GetString());
                string pm2Yaml = File.ReadAllText(Path.Combine(tempDir, "Assets/Physics/Ice2D.physicsMaterial2D"));
                Assert.Contains("PhysicsMaterial2D:", pm2Yaml);
                Assert.Contains("friction: 0.05", pm2Yaml);

                // 3D Prop with BoxCollider + MeshCollider + Rigidbody
                using var propGo = Exec("gameobject_create", new { name = "DynamicProp", position = new[] { 0f, 5f, 0f } });
                string propGoId = propGo.RootElement.GetProperty("result").GetProperty("id").GetString();
                Exec("component_add", new { gameObjectId = propGoId, type = "BoxCollider" }).Dispose();
                Exec("component_add", new { gameObjectId = propGoId, type = "MeshCollider" }).Dispose();
                Exec("component_add", new { gameObjectId = propGoId, type = "Rigidbody" }).Dispose();

                Undo.ClearAll();
                using var colRead = Exec("collider_configure", new { id = propGoId, colliderType = "BoxCollider" });
                Assert.True(colRead.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(colRead.RootElement.GetProperty("result").GetProperty("modified").GetBoolean());
                Assert.Equal(0, Exec("undo_history_get", new { }).RootElement.GetProperty("result").GetProperty("undoCount").GetInt32());

                // Concave trigger rejection
                using var badMeshCol = Exec("collider_configure", new { id = propGoId, colliderType = "MeshCollider", convex = false, isTrigger = true });
                Assert.False(badMeshCol.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badMeshCol.RootElement.GetProperty("error").GetProperty("code").GetString());

                // Configure BoxCollider + Undo/Redo
                using var colWrite = Exec("collider_configure", new
                {
                    id = propGoId,
                    colliderType = "BoxCollider",
                    isTrigger = true,
                    center = new[] { 0f, 0.5f, 0f },
                    size = new[] { 2f, 3f, 4f },
                    sharedMaterial = "Assets/Physics/Bouncy.physicMaterial",
                    undoGroupName = "Configure Prop Box",
                });
                Assert.True(colWrite.RootElement.GetProperty("ok").GetBoolean(), colWrite.RootElement.ToString());
                Assert.True(colWrite.RootElement.GetProperty("result").GetProperty("isTrigger").GetBoolean());
                Assert.Equal(3f, colWrite.RootElement.GetProperty("result").GetProperty("size")[1].GetSingle(), 3);
                Exec("undo_redo", new { action = "undo", steps = 1 }).Dispose();
                Assert.False(Exec("collider_configure", new { id = propGoId, colliderType = "BoxCollider" }).RootElement.GetProperty("result").GetProperty("isTrigger").GetBoolean());
                Exec("undo_redo", new { action = "redo", steps = 1 }).Dispose();
                Assert.True(Exec("collider_configure", new { id = propGoId, colliderType = "BoxCollider" }).RootElement.GetProperty("result").GetProperty("isTrigger").GetBoolean());

                // Configure 3D Rigidbody + conflicting drag/linearDamping rejection + Undo/Redo
                using var badDrag = Exec("rigidbody_configure", new { id = propGoId, linearDamping = 1f, drag = 2f });
                Assert.False(badDrag.RootElement.GetProperty("ok").GetBoolean());
                using var rbWrite = Exec("rigidbody_configure", new
                {
                    id = propGoId,
                    mass = 12.5f,
                    linearDamping = 0.4f,
                    angularDamping = 0.2f,
                    useGravity = true,
                    isKinematic = false,
                    interpolation = "Interpolate",
                    collisionDetectionMode = "ContinuousDynamic",
                    constraints = new[] { "FreezeRotationX", "FreezeRotationZ" },
                    undoGroupName = "Configure Prop RB",
                });
                Assert.True(rbWrite.RootElement.GetProperty("ok").GetBoolean(), rbWrite.RootElement.ToString());
                var rbr = rbWrite.RootElement.GetProperty("result");
                Assert.Equal(12.5f, rbr.GetProperty("mass").GetSingle(), 3);
                Assert.Equal("Interpolate", rbr.GetProperty("interpolation").GetString());
                Assert.Equal("ContinuousDynamic", rbr.GetProperty("collisionDetectionMode").GetString());
                Assert.Equal((int)(RigidbodyConstraints.FreezeRotationX | RigidbodyConstraints.FreezeRotationZ), rbr.GetProperty("constraintsMask").GetInt32());

                // 2D Prop with PolygonCollider2D + Rigidbody2D
                using var prop2D = Exec("gameobject_create", new { name = "Prop2D" });
                string prop2DId = prop2D.RootElement.GetProperty("result").GetProperty("id").GetString();
                Exec("component_add", new { gameObjectId = prop2DId, type = "PolygonCollider2D" }).Dispose();
                Exec("component_add", new { gameObjectId = prop2DId, type = "Rigidbody2D" }).Dispose();

                using var polyWrite = Exec("collider_configure", new
                {
                    id = prop2DId,
                    colliderType = "PolygonCollider2D",
                    offset = new[] { 0.5f, -0.25f },
                    points = new[] { new[] { 0f, 1f }, new[] { -1f, -1f }, new[] { 1f, -1f } },
                });
                Assert.True(polyWrite.RootElement.GetProperty("ok").GetBoolean(), polyWrite.RootElement.ToString());
                Assert.Equal(1, polyWrite.RootElement.GetProperty("result").GetProperty("pathCount").GetInt32());

                using var rb2Write = Exec("rigidbody_configure", new
                {
                    id = prop2DId,
                    mass = 3f,
                    gravityScale = 2.5f,
                    bodyType = "Dynamic",
                    constraints = new[] { "FreezeRotation" },
                });
                Assert.True(rb2Write.RootElement.GetProperty("ok").GetBoolean(), rb2Write.RootElement.ToString());
                Assert.Equal(2.5f, rb2Write.RootElement.GetProperty("result").GetProperty("gravityScale").GetSingle(), 3);

                // Save scene containing Terrain, TerrainCollider, PolygonCollider2D, BoxCollider, Rigidbody, Rigidbody2D!
                using var saveRes = Exec("scene_save", new { path = "Assets/Scenes/Wave6Test.unity" });
                Assert.True(saveRes.RootElement.GetProperty("ok").GetBoolean(), saveRes.RootElement.ToString());
                string savedSceneYaml = File.ReadAllText(Path.Combine(tempDir, "Assets/Scenes/Wave6Test.unity"));
                Assert.Contains("Terrain:", savedSceneYaml);
                Assert.Contains("TerrainCollider:", savedSceneYaml);
                Assert.Contains("PolygonCollider2D:", savedSceneYaml);

                // ── 3. Diagnostics (scene_dependencies, asset_references_find, mesh_info, texture_info) ──
                using var sDeps = Exec("scene_dependencies", new { scene = "Assets/Scenes/Wave6Test.unity", recursive = true });
                Assert.True(sDeps.RootElement.GetProperty("ok").GetBoolean(), sDeps.RootElement.ToString());
                var sdr = sDeps.RootElement.GetProperty("result");
                Assert.True(sdr.GetProperty("ok").GetBoolean(), sdr.ToString());

                // Inject a standalone scene with a broken GUID reference & verify scene_dependencies flags it!
                string brokenGuid = "deadbeefdeadbeefdeadbeefdeadbeef";
                File.WriteAllText(Path.Combine(tempDir, "Assets/Scenes/BrokenDeps.unity"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n" +
                    "--- !u!1 &10\nGameObject:\n  m_Name: BrokenObj\n  m_Component:\n  - component: {fileID: 11}\n" +
                    "--- !u!114 &11\nMonoBehaviour:\n  m_GameObject: {fileID: 10}\n  m_Script: {fileID: 11500000, guid: " + brokenGuid + ", type: 3}\n");
                using var brokenDeps = Exec("scene_dependencies", new { scene = "Assets/Scenes/BrokenDeps.unity" });
                Assert.True(brokenDeps.RootElement.GetProperty("ok").GetBoolean());
                Assert.False(brokenDeps.RootElement.GetProperty("result").GetProperty("ok").GetBoolean());
                Assert.True(brokenDeps.RootElement.GetProperty("result").GetProperty("missingScriptCount").GetInt32() >= 1);

                // asset_references_find: find BrokenDeps.unity referencing brokenGuid AND find Wave6Test.unity referencing Bouncy.physicMaterial!
                using var refByGuid = Exec("asset_references_find", new { guid = brokenGuid });
                Assert.True(refByGuid.RootElement.GetProperty("ok").GetBoolean(), refByGuid.RootElement.ToString());
                Assert.Equal(1, refByGuid.RootElement.GetProperty("result").GetProperty("count").GetInt32());
                Assert.Equal("Assets/Scenes/BrokenDeps.unity", refByGuid.RootElement.GetProperty("result").GetProperty("references")[0].GetProperty("path").GetString());

                // mesh_info on a procedural Mesh with normals, UV0/UV1, colors, 2 submeshes, and a blendshape!
                var testMesh = new Mesh { name = "DiagMesh" };
                testMesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, new Vector3(1, 1, 0) };
                testMesh.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                testMesh.uv = new[] { Vector2.zero, Vector2.right, Vector2.up, Vector2.one };
                testMesh.uv2 = new[] { Vector2.zero, Vector2.right, Vector2.up, Vector2.one };
                testMesh.colors = new[] { Color.red, Color.green, Color.blue, Color.white };
                testMesh.subMeshCount = 2;
                testMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                testMesh.SetTriangles(new[] { 1, 3, 2 }, 1);
                testMesh.AddBlendShapeFrame("Smile", 100f, new[] { Vector3.zero, Vector3.up * 0.1f, Vector3.zero, Vector3.zero }, null, null);
                testMesh.RecalculateBounds();
                string meshHandle = EditMcpBridge.MakeHandle(testMesh);
                using var mInfo = Exec("mesh_info", new { id = meshHandle });
                Assert.True(mInfo.RootElement.GetProperty("ok").GetBoolean(), mInfo.RootElement.ToString());
                var mr = mInfo.RootElement.GetProperty("result");
                Assert.Equal(4, mr.GetProperty("vertexCount").GetInt32());
                Assert.Equal(2, mr.GetProperty("triangleCount").GetInt32());
                Assert.Equal(2, mr.GetProperty("subMeshCount").GetInt32());
                Assert.True(mr.GetProperty("channels").GetProperty("normals").GetBoolean());
                Assert.True(mr.GetProperty("channels").GetProperty("uv0").GetBoolean());
                Assert.True(mr.GetProperty("channels").GetProperty("uv1").GetBoolean());
                Assert.True(mr.GetProperty("channels").GetProperty("colors").GetBoolean());
                Assert.Equal(1, mr.GetProperty("blendShapeCount").GetInt32());
                Assert.Equal("Smile", mr.GetProperty("blendShapes")[0].GetProperty("name").GetString());
                Object.DestroyImmediate(testMesh);

                // texture_info on a Texture2D handle
                var testTex = new Texture2D(16, 8, TextureFormat.RGBA32, mipChain: true)
                {
                    name = "DiagTex",
                    filterMode = FilterMode.Point,
                    wrapMode = TextureWrapMode.Clamp,
                };
                string texHandle = EditMcpBridge.MakeHandle(testTex);
                using var tInfo = Exec("texture_info", new { id = texHandle });
                Assert.True(tInfo.RootElement.GetProperty("ok").GetBoolean(), tInfo.RootElement.ToString());
                var tr = tInfo.RootElement.GetProperty("result");
                Assert.Equal(16, tr.GetProperty("width").GetInt32());
                Assert.Equal(8, tr.GetProperty("height").GetInt32());
                Assert.Equal("Point", tr.GetProperty("filterMode").GetString());
                Assert.Equal("Clamp", tr.GetProperty("wrapMode").GetString());
                Assert.True(tr.GetProperty("mipmapCount").GetInt32() > 1);
                Object.DestroyImmediate(testTex);

                // ── 4. script_create, component_copy_values, sprite_atlas_create & configure ──
                using var scMono = Exec("script_create", new
                {
                    path = "Assets/Scripts/Wave6Spinner.cs",
                    template = "MonoBehaviour",
                    @namespace = "Wave6.Gameplay",
                    body = "public float speed = 45f;",
                });
                Assert.True(scMono.RootElement.GetProperty("ok").GetBoolean(), scMono.RootElement.ToString());
                string csText = File.ReadAllText(Path.Combine(tempDir, "Assets/Scripts/Wave6Spinner.cs"));
                Assert.Contains("namespace Wave6.Gameplay", csText);
                Assert.Contains("public class Wave6Spinner : MonoBehaviour", csText);
                Assert.Contains("public float speed = 45f;", csText);
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Scripts/Wave6Spinner.cs.meta")));

                // EditorWindow outside Editor/ gets #if UNITY_EDITOR guard
                using var scWin = Exec("script_create", new
                {
                    path = "Assets/Scripts/Wave6ToolWindow.cs",
                    template = "EditorWindow",
                    menuName = "Tools/Wave6 Window",
                });
                Assert.True(scWin.RootElement.GetProperty("ok").GetBoolean(), scWin.RootElement.ToString());
                string winText = File.ReadAllText(Path.Combine(tempDir, "Assets/Scripts/Wave6ToolWindow.cs"));
                Assert.Contains("#if UNITY_EDITOR", winText);
                Assert.Contains("class Wave6ToolWindow : EditorWindow", winText);

                // Invalid C# keyword className rejected
                using var badScript = Exec("script_create", new { path = "Assets/Scripts/class.cs" });
                Assert.False(badScript.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badScript.RootElement.GetProperty("error").GetProperty("code").GetString());

                // component_copy_values (copy Light settings between two GameObjects + excludeFields + Undo!)
                using var srcLightGo = Exec("gameobject_create", new { name = "SrcLight" });
                using var dstLightGo = Exec("gameobject_create", new { name = "DstLight" });
                string srcLId = srcLightGo.RootElement.GetProperty("result").GetProperty("id").GetString();
                string dstLId = dstLightGo.RootElement.GetProperty("result").GetProperty("id").GetString();
                Exec("component_add", new { gameObjectId = srcLId, type = "Light" }).Dispose();
                Exec("component_add", new { gameObjectId = dstLId, type = "Light" }).Dispose();
                Exec("light_configure", new { id = srcLId, intensity = 4.2f, range = 33f, type = "Point" }).Dispose();

                using var copyRes = Exec("component_copy_values", new
                {
                    sourceId = srcLId,
                    targetId = dstLId,
                    componentType = "Light",
                    excludeFields = new[] { "m_Range" },
                    undoGroupName = "Copy Light",
                });
                Assert.True(copyRes.RootElement.GetProperty("ok").GetBoolean(), copyRes.RootElement.ToString());
                Assert.True(copyRes.RootElement.GetProperty("result").GetProperty("copied").GetBoolean());
                using var dstAfterCopy = Exec("light_configure", new { id = dstLId });
                Assert.Equal(4.2f, dstAfterCopy.RootElement.GetProperty("result").GetProperty("intensity").GetSingle(), 2);
                Assert.NotEqual(33f, dstAfterCopy.RootElement.GetProperty("result").GetProperty("range").GetSingle(), 2);

                // Undo copy -> intensity reverts to 1.0!
                Exec("undo_redo", new { action = "undo", steps = 1 }).Dispose();
                Assert.Equal(1f, Exec("light_configure", new { id = dstLId }).RootElement.GetProperty("result").GetProperty("intensity").GetSingle(), 2);

                // sprite_atlas_create + sprite_atlas_configure (both V2 and V1 + Undo!)
                using var atlasV2 = Exec("sprite_atlas_create", new
                {
                    path = "Assets/Atlases/UIAtlas.spriteatlasv2",
                    padding = 8,
                    allowRotation = false,
                    tightPacking = false,
                    sRGB = true,
                    filterMode = "Point",
                    includeInBuild = true,
                });
                Assert.True(atlasV2.RootElement.GetProperty("ok").GetBoolean(), atlasV2.RootElement.ToString());
                Assert.Equal("v2", atlasV2.RootElement.GetProperty("result").GetProperty("version").GetString());
                Assert.Equal(8, atlasV2.RootElement.GetProperty("result").GetProperty("packingSettings").GetProperty("padding").GetInt32());
                Assert.Equal("Point", atlasV2.RootElement.GetProperty("result").GetProperty("textureSettings").GetProperty("filterMode").GetString());
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Atlases/UIAtlas.spriteatlasv2")));
                Assert.True(File.Exists(Path.Combine(tempDir, "Assets/Atlases/UIAtlas.spriteatlasv2.meta")));

                using var atlasV1 = Exec("sprite_atlas_create", new
                {
                    path = "Assets/Atlases/LegacyAtlas.spriteatlas",
                    padding = 4,
                    allowRotation = true,
                    tightPacking = true,
                    sRGB = true,
                    filterMode = "Bilinear",
                });
                Assert.True(atlasV1.RootElement.GetProperty("ok").GetBoolean(), atlasV1.RootElement.ToString());
                Assert.Equal("v1", atlasV1.RootElement.GetProperty("result").GetProperty("version").GetString());

                using var atlasCfg = Exec("sprite_atlas_configure", new
                {
                    path = "Assets/Atlases/LegacyAtlas.spriteatlas",
                    padding = 8,
                    allowRotation = false,
                    sRGB = false,
                    filterMode = "Trilinear",
                    undoGroupName = "Tune LegacyAtlas",
                });
                Assert.True(atlasCfg.RootElement.GetProperty("ok").GetBoolean(), atlasCfg.RootElement.ToString());
                Assert.True(atlasCfg.RootElement.GetProperty("result").GetProperty("modified").GetBoolean());
                Assert.Equal(8, atlasCfg.RootElement.GetProperty("result").GetProperty("packingSettings").GetProperty("padding").GetInt32());
                Assert.False(atlasCfg.RootElement.GetProperty("result").GetProperty("packingSettings").GetProperty("allowRotation").GetBoolean());
                Assert.False(atlasCfg.RootElement.GetProperty("result").GetProperty("textureSettings").GetProperty("sRGB").GetBoolean());
                Assert.Equal("Trilinear", atlasCfg.RootElement.GetProperty("result").GetProperty("textureSettings").GetProperty("filterMode").GetString());

                // Verify V1 YAML persisted padding: 8, then Undo restores padding: 4!
                string v1YamlAfter = File.ReadAllText(Path.Combine(tempDir, "Assets/Atlases/LegacyAtlas.spriteatlas"));
                Assert.Contains("padding: 8", v1YamlAfter);
                Assert.Contains("sRGB: 0", v1YamlAfter);
                Exec("undo_redo", new { action = "undo", steps = 1 }).Dispose();
                string v1YamlUndone = File.ReadAllText(Path.Combine(tempDir, "Assets/Atlases/LegacyAtlas.spriteatlas"));
                Assert.Contains("padding: 4", v1YamlUndone);
                Assert.Contains("sRGB: 1", v1YamlUndone);

                // ── 5. Review Regression Controls (P1/P2/P3) ──────────────────────────────────
                // (a) Terrain.WriteSerialized emits m_Enabled & TerrainCollider omits m_IsTrigger.
                Assert.Contains("m_Enabled: 1", savedSceneYaml);
                int tcIdx = savedSceneYaml.IndexOf("TerrainCollider:", StringComparison.Ordinal);
                Assert.True(tcIdx >= 0);
                int nextDocIdx = savedSceneYaml.IndexOf("--- !u!", tcIdx + 1, StringComparison.Ordinal);
                string tcBlock = nextDocIdx > tcIdx ? savedSceneYaml.Substring(tcIdx, nextDocIdx - tcIdx) : savedSceneYaml.Substring(tcIdx);
                Assert.DoesNotContain("m_IsTrigger:", tcBlock);

                // (b) terrain_heights_set brushOp='set' honors 'value' (not default strength 0.1).
                using var hBrushSet = Exec("terrain_heights_set", new
                {
                    id = terrainGoId,
                    mode = "brush",
                    brushOp = "set",
                    center = new[] { 0.5f, 0.5f },
                    radius = 0.25f,
                    value = 0.75f,
                    falloff = "hard",
                });
                Assert.True(hBrushSet.RootElement.GetProperty("ok").GetBoolean(), hBrushSet.RootElement.ToString());
                Assert.True(hBrushSet.RootElement.GetProperty("result").GetProperty("max").GetSingle() > 0.72f);

                // (c) terrain_heights_set refuses save=true when TerrainData has holes, but allows save=false.
                terrainObj.terrainData.SetHoles(0, 0, new[,] { { false } });
                using var holesBlocked = Exec("terrain_heights_set", new { id = terrainGoId, mode = "flat", value = 0.1f, save = true });
                Assert.False(holesBlocked.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_operation", holesBlocked.RootElement.GetProperty("error").GetProperty("code").GetString());
                using var holesMemOnly = Exec("terrain_heights_set", new { id = terrainGoId, mode = "flat", value = 0.1f, save = false });
                Assert.True(holesMemOnly.RootElement.GetProperty("ok").GetBoolean());
                terrainObj.terrainData.SetHoles(0, 0, new[,] { { true } });
                EditorUtility.ClearDirty(terrainObj.terrainData);

                // (d) MeshCollider convex+trigger -> concave+non-trigger transition & invalid numeric primitive name rejected.
                using var mcConvexOn = Exec("collider_configure", new { id = propGoId, colliderType = "MeshCollider", convex = true, isTrigger = true });
                Assert.True(mcConvexOn.RootElement.GetProperty("ok").GetBoolean(), mcConvexOn.RootElement.ToString());
                Assert.True(mcConvexOn.RootElement.GetProperty("result").GetProperty("convex").GetBoolean());
                Assert.True(mcConvexOn.RootElement.GetProperty("result").GetProperty("isTrigger").GetBoolean());
                using var mcConcaveOff = Exec("collider_configure", new { id = propGoId, colliderType = "MeshCollider", convex = false, isTrigger = false });
                Assert.True(mcConcaveOff.RootElement.GetProperty("ok").GetBoolean(), mcConcaveOff.RootElement.ToString());
                Assert.False(mcConcaveOff.RootElement.GetProperty("result").GetProperty("convex").GetBoolean());
                Assert.False(mcConcaveOff.RootElement.GetProperty("result").GetProperty("isTrigger").GetBoolean());

                using var badNumMesh = Exec("collider_configure", new { id = propGoId, colliderType = "MeshCollider", sharedMesh = "999" });
                Assert.False(badNumMesh.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("stale_object_handle", badNumMesh.RootElement.GetProperty("error").GetProperty("code").GetString());

                // (e) rigidbody_configure accepts explicit JSON null for opposite-dimension fields.
                using var rbNullField = Exec("rigidbody_configure", new { id = propGoId, gravityScale = (float?)null, mass = 6.0f });
                Assert.True(rbNullField.RootElement.GetProperty("ok").GetBoolean(), rbNullField.RootElement.ToString());
                Assert.Equal(6.0f, rbNullField.RootElement.GetProperty("result").GetProperty("mass").GetSingle(), 3);

                // (f) asset_references_find rejects invalid guid even with path, and supports UTF-8 BOM YAML.
                using var badBoth = Exec("asset_references_find", new { path = "Assets/Physics/Bouncy.physicMaterial", guid = "0" });
                Assert.False(badBoth.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", badBoth.RootElement.GetProperty("error").GetProperty("code").GetString());

                string bomGuid = "cafebabecafebabecafebabecafebabe";
                File.WriteAllText(Path.Combine(tempDir, "Assets/Scenes/BomScene.unity"),
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11\nMonoBehaviour:\n  m_Script: {fileID: 11500000, guid: " + bomGuid + ", type: 3}\n",
                    new UTF8Encoding(encoderShouldEmitUTF8Identifier: true));
                using var bomRefs = Exec("asset_references_find", new { guid = bomGuid });
                Assert.True(bomRefs.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, bomRefs.RootElement.GetProperty("result").GetProperty("count").GetInt32());

                // (g) script_create: compile=true disallowed in batch_execute; dotted filename allowed with explicit contents; newline in menuName rejected.
                using var batchCompile = Exec("batch_execute", new
                {
                    operations = new object[]
                    {
                        new { tool = "script_create", arguments = new { path = "Assets/Scripts/InBatch.cs", compile = true } },
                    },
                });
                Assert.True(batchCompile.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal(1, batchCompile.RootElement.GetProperty("result").GetProperty("failed").GetInt32());
                Assert.Equal("disallowed_in_batch", batchCompile.RootElement.GetProperty("result").GetProperty("results")[0].GetProperty("error").GetProperty("code").GetString());

                using var dottedScript = Exec("script_create", new
                {
                    path = "Assets/Scripts/Foo.Partial.cs",
                    contents = "public partial class Foo { }\n",
                });
                Assert.True(dottedScript.RootElement.GetProperty("ok").GetBoolean(), dottedScript.RootElement.ToString());
                Assert.Equal(1, dottedScript.RootElement.GetProperty("result").GetProperty("lineCount").GetInt32());

                using var newlineMenu = Exec("script_create", new { path = "Assets/Scripts/BadMenu.cs", template = "EditorWindow", menuName = "Tools/Bad\nMenu" });
                Assert.False(newlineMenu.RootElement.GetProperty("ok").GetBoolean());
                Assert.Equal("invalid_argument", newlineMenu.RootElement.GetProperty("error").GetProperty("code").GetString());

                // (h) component_copy_values respects nested excludeFields (m_Color.r on Light).
                Exec("light_configure", new { id = srcLId, color = new[] { 0.2f, 0.8f, 0.6f, 1.0f }, intensity = 5.5f }).Dispose();
                Exec("light_configure", new { id = dstLId, color = new[] { 0.9f, 0.1f, 0.1f, 1.0f }, intensity = 1.0f }).Dispose();
                using var nestedCopy = Exec("component_copy_values", new
                {
                    sourceId = srcLId,
                    targetId = dstLId,
                    componentType = "Light",
                    excludeFields = new[] { "m_Color.r" },
                });
                Assert.True(nestedCopy.RootElement.GetProperty("ok").GetBoolean(), nestedCopy.RootElement.ToString());
                using var dstNested = Exec("light_configure", new { id = dstLId });
                Assert.Equal(0.9f, dstNested.RootElement.GetProperty("result").GetProperty("color")[0].GetSingle(), 2);
                Assert.Equal(0.8f, dstNested.RootElement.GetProperty("result").GetProperty("color")[1].GetSingle(), 2);
                Assert.Equal(0.6f, dstNested.RootElement.GetProperty("result").GetProperty("color")[2].GetSingle(), 2);
                Assert.Equal(5.5f, dstNested.RootElement.GetProperty("result").GetProperty("intensity").GetSingle(), 2);

                // (i) V1 SpriteAtlas lossless overlay preserves custom m_Tag and platformSettings!
                string customV1Path = Path.Combine(tempDir, "Assets/Atlases/PreservedV1.spriteatlas");
                File.WriteAllText(customV1Path,
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n" +
                    "  m_ObjectHideFlags: 0\n  m_Name: PreservedV1\n  m_EditorData:\n    serializedVersion: 2\n" +
                    "    textureSettings:\n      serializedVersion: 2\n      anisoLevel: 1\n      compressionQuality: 50\n      maxTextureSize: 2048\n      textureCompression: 0\n      filterMode: 1\n      generateMipMaps: 0\n      readable: 0\n      crunchedCompression: 0\n      sRGB: 1\n" +
                    "    platformSettings:\n    - serializedVersion: 4\n      m_BuildTarget: Android\n      m_MaxTextureSize: 1024\n      m_Overridden: 1\n" +
                    "    packingSettings:\n      serializedVersion: 2\n      padding: 4\n      blockOffset: 1\n      allowAlphaSplitting: 0\n      enableRotation: 1\n      enableTightPacking: 1\n      enableAlphaDilation: 0\n" +
                    "    secondaryTextureSettings: {}\n    variantMultiplier: 1\n    packables: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n" +
                    "  m_MasterAtlas: {fileID: 0}\n  m_Tag: CustomPreservedTag\n  m_IsVariant: 0\n");
                using var cfgPreserved = Exec("sprite_atlas_configure", new { path = "Assets/Atlases/PreservedV1.spriteatlas", padding = 8 });
                Assert.True(cfgPreserved.RootElement.GetProperty("ok").GetBoolean(), cfgPreserved.RootElement.ToString());
                string preservedAfter = File.ReadAllText(customV1Path);
                Assert.Contains("padding: 8", preservedAfter);
                Assert.Contains("m_BuildTarget: Android", preservedAfter);
                Assert.Contains("m_Tag: CustomPreservedTag", preservedAfter);

                // (j) Play-mode and ReadOnly guards reject asset/disk-mutating Wave 6 tools.
                EditorSession.IsPlaying = true;
                try
                {
                    Assert.Equal("invalid_phase", Exec("terrain_create", new { name = "Blocked" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("physics_material_create", new { path = "Assets/Physics/Blocked.physicMaterial" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("script_create", new { path = "Assets/Scripts/Blocked.cs" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_phase", Exec("sprite_atlas_create", new { path = "Assets/Atlases/Blocked.spriteatlasv2" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                }
                finally { EditorSession.IsPlaying = false; }

                ProjectInfo.ReadOnly = true;
                try
                {
                    Assert.Equal("invalid_operation", Exec("script_create", new { path = "Assets/Scripts/RO.cs" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                    Assert.Equal("invalid_operation", Exec("physics_material_create", new { path = "Assets/Physics/RO.physicMaterial" }).RootElement.GetProperty("error").GetProperty("code").GetString());
                }
                finally { ProjectInfo.ReadOnly = false; }
            }
            finally
            {
                foreach (var td in ObjectRegistry.All(typeof(TerrainData)).ToArray())
                {
                    if (td != null) { EditorUtility.ClearDirty(td); Object.DestroyImmediate(td); }
                }
                foreach (var tl in ObjectRegistry.All(typeof(TerrainLayer)).ToArray())
                {
                    if (tl != null) { EditorUtility.ClearDirty(tl); Object.DestroyImmediate(tl); }
                }
                CleanupOpenScenes();
                ProjectInfo.ProjectPath = prevProjectPath;
                ProjectInfo.ReadOnly = prevReadOnly;
                EditorSession.IsPlaying = prevPlaying;
                EditorSession.InteractiveEditMode = prevInteractive;
                AssetDatabase.Invalidate();
                Undo.ClearAll();
                try { if (Directory.Exists(tempDir)) Directory.Delete(tempDir, recursive: true); } catch { }
            }
        }
    }
}
