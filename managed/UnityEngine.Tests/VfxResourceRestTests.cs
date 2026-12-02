using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.VFX;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.VFX;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class VfxResourceRestTests
    {
        sealed class CollectingLogHandler : ILogHandler
        {
            readonly List<string> m_Messages;
            public CollectingLogHandler(List<string> messages) => m_Messages = messages;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => m_Messages.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            public void LogException(Exception exception, Object context)
                => m_Messages.Add(exception?.ToString() ?? "");
        }

        static (VisualEffectResource res, VisualEffectAsset asset, GameObject go, VisualEffect vfx, Texture2D tex, Mesh mesh) BuildTestVfx()
        {
            var tex = new Texture2D(2, 2, TextureFormat.RGBA32, false) { name = "VfxTestTex" };
            var mesh = new Mesh { name = "VfxTestMesh" };
            var curve = new AnimationCurve(new Keyframe(0f, 0.25f), new Keyframe(1f, 0.75f));
            var grad = new Gradient();
            grad.SetKeys(
                new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.blue, 1f) },
                new[] { new GradientAlphaKey(0.5f, 0f), new GradientAlphaKey(1f, 1f) });
            var mat4 = new Matrix4x4(
                new Vector4(1, 2, 3, 4),
                new Vector4(5, 6, 7, 8),
                new Vector4(9, 10, 11, 12),
                new Vector4(13, 14, 15, 16));

            var exprs = new VFXExpressionDesc[]
            {
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Boolean } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Int32 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Uint32 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float2 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float3 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float4 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Matrix4x4 } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Texture2D } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Mesh } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Curve } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.ColorGradient } },
                new VFXExpressionDesc { op = VFXExpressionOperation.Value, data = new[] { 0, 0, 0, (int)VFXValueType.Float } },
            };
            var values = new VFXExpressionValueContainerDesc[]
            {
                new VFXExpressionValueContainerDesc<bool> { expressionIndex = 0, value = true },
                new VFXExpressionValueContainerDesc<int> { expressionIndex = 1, value = -42 },
                new VFXExpressionValueContainerDesc<uint> { expressionIndex = 2, value = 77u },
                new VFXExpressionValueContainerDesc<float> { expressionIndex = 3, value = 3.5f },
                new VFXExpressionValueContainerDesc<Vector2> { expressionIndex = 4, value = new Vector2(1.5f, 2.5f) },
                new VFXExpressionValueContainerDesc<Vector3> { expressionIndex = 5, value = new Vector3(4f, 5f, 6f) },
                new VFXExpressionValueContainerDesc<Vector4> { expressionIndex = 6, value = new Vector4(7f, 8f, 9f, 10f) },
                new VFXExpressionValueContainerDesc<Matrix4x4> { expressionIndex = 7, value = mat4 },
                new VFXExpressionObjectValueContainerDesc<Texture> { expressionIndex = 8, instanceID = tex.GetInstanceID() },
                new VFXExpressionObjectValueContainerDesc<Mesh> { expressionIndex = 9, instanceID = mesh.GetInstanceID() },
                new VFXExpressionValueContainerDesc<AnimationCurve> { expressionIndex = 10, value = curve },
                new VFXExpressionValueContainerDesc<Gradient> { expressionIndex = 11, value = grad },
                new VFXExpressionValueContainerDesc<float> { expressionIndex = 12, value = 1.5f },
            };
            var sheet = new VFXExpressionSheet
            {
                expressions = exprs,
                expressionsPerSpawnEventAttribute = Array.Empty<VFXExpressionDesc>(),
                values = values,
                exposed = new[]
                {
                    new VFXExposedMapping { mapping = new VFXMapping { name = "ExpFloat", index = 3 }, space = VFXSpace.None },
                    new VFXExposedMapping { mapping = new VFXMapping { name = "ExpOverridden", index = 12 }, space = VFXSpace.None },
                },
            };

            var res = new VisualEffectResource();
            res.SetRuntimeData(sheet, Array.Empty<VFXEditorSystemDesc>(), Array.Empty<VFXEventDesc>(),
                Array.Empty<VFXGPUBufferDesc>(), Array.Empty<VFXCPUBufferDesc>(), Array.Empty<VFXTemporaryGPUBufferDesc>(),
                Array.Empty<VFXShaderSourceDesc>(), ShadowCastingMode.Off, MotionVectorGenerationMode.Camera,
                VFXInstancingDisabledReason.None, 3u);
            res.m_Data.Seal();

            var asset = VisualEffectAsset.Create();
            asset.m_Data = res.m_Data;
            res.m_Object = asset;

            var go = new GameObject("VfxUnitTestGo");
            var vfx = go.AddComponent<VisualEffect>();
            vfx.visualEffectAsset = asset;
            return (res, asset, go, vfx, tex, mesh);
        }

        [Fact]
        public void GetExpression_AllTwelveTypesAndErrors_MatchMeasured()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var (res, asset, go, vfx, tex, mesh) = BuildTestVfx();
                try
                {
                    Assert.True(VisualEffectUtility.GetExpressionBool(vfx, 0));
                    Assert.Equal(-42, VisualEffectUtility.GetExpressionInt(vfx, 1));
                    Assert.Equal(77u, VisualEffectUtility.GetExpressionUInt(vfx, 2));
                    Assert.Equal(3.5f, VisualEffectUtility.GetExpressionFloat(vfx, 3));
                    Assert.Equal(new Vector2(1.5f, 2.5f), VisualEffectUtility.GetExpressionVector2(vfx, 4));
                    Assert.Equal(new Vector3(4f, 5f, 6f), VisualEffectUtility.GetExpressionVector3(vfx, 5));
                    Assert.Equal(new Vector4(7f, 8f, 9f, 10f), VisualEffectUtility.GetExpressionVector4(vfx, 6));
                    Assert.Equal(16f, VisualEffectUtility.GetExpressionMatrix4x4(vfx, 7).m33);
                    Assert.Same(tex, VisualEffectUtility.GetExpressionTexture(vfx, 8));
                    Assert.Same(mesh, VisualEffectUtility.GetExpressionMesh(vfx, 9));
                    var c = VisualEffectUtility.GetExpressionAnimationCurve(vfx, 10);
                    Assert.Equal(2, c.length);
                    Assert.Equal(0.25f, c.keys[0].value);
                    var g = VisualEffectUtility.GetExpressionGradient(vfx, 11);
                    Assert.Equal(2, g.colorKeys.Length);
                    Assert.Equal(0.5f, g.alphaKeys[0].alpha);

                    Assert.Throws<ArgumentNullException>(() => VisualEffectUtility.GetExpressionFloat(null, 0));
                    Assert.Throws<ArgumentException>(() => VisualEffectUtility.GetExpressionFloat(vfx, 999));
                    Assert.Throws<ArgumentException>(() => VisualEffectUtility.GetExpressionFloat(vfx, 1));
                    Assert.Throws<ArgumentException>(() => VisualEffectUtility.GetExpressionTexture(vfx, 3));
                }
                finally
                {
                    Object.DestroyImmediate(go);
                    Object.DestroyImmediate(asset);
                    Object.DestroyImmediate(res);
                    Object.DestroyImmediate(tex);
                    Object.DestroyImmediate(mesh);
                }
            }
        }

        [Fact]
        public void SetValueSheet_UpdatesNonOverriddenAndPreservesOverrides()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var (res, asset, go, vfx, tex, mesh) = BuildTestVfx();
                try
                {
                    vfx.SetFloat("ExpOverridden", 100f);
                    Assert.Throws<ArgumentNullException>(() => res.SetValueSheet(null));

                    res.SetValueSheet(new VFXExpressionValueContainerDesc[]
                    {
                        new VFXExpressionValueContainerDesc<bool> { expressionIndex = 0, value = false },
                        new VFXExpressionValueContainerDesc<int> { expressionIndex = 1, value = 123 },
                        new VFXExpressionValueContainerDesc<float> { expressionIndex = 3, value = 9.25f },
                        new VFXExpressionValueContainerDesc<float> { expressionIndex = 12, value = 2.5f },
                    });

                    Assert.False(VisualEffectUtility.GetExpressionBool(vfx, 0));
                    Assert.Equal(123, VisualEffectUtility.GetExpressionInt(vfx, 1));
                    Assert.Equal(9.25f, VisualEffectUtility.GetExpressionFloat(vfx, 3));
                    Assert.Equal(9.25f, vfx.GetFloat("ExpFloat"));
                    Assert.Equal(100f, vfx.GetFloat("ExpOverridden"));
                    Assert.Equal(100f, VisualEffectUtility.GetExpressionFloat(vfx, 12));
                }
                finally
                {
                    Object.DestroyImmediate(go);
                    Object.DestroyImmediate(asset);
                    Object.DestroyImmediate(res);
                    Object.DestroyImmediate(tex);
                    Object.DestroyImmediate(mesh);
                }
            }
        }

        [Fact]
        public void ResourceHelpersAndResyncMaterials_HandleEdgeCases()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            using (AssetDatabase.ListForTests("[]"))
            {
                var res = new VisualEffectResource();
                var asset = VisualEffectAsset.Create();
                var messages = new List<string>();
                var prevHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = new CollectingLogHandler(messages);
                try
                {
                    res.ValidateAsset();
                    VisualEffectResource.DeleteAtPath("Assets/DoesNotExist.vfx");
                    res.SetAssetPath("Assets/DoesNotExist.vfx");
                    Assert.Contains(messages, m => m.Contains("Invalid path:Assets/DoesNotExist.vfx", StringComparison.Ordinal));

                    res.ShowGeneratedShaderFile(-1, 0);
                    res.ShowGeneratedShaderFile(999, 0);
                    Assert.Contains(messages, m => m.Contains("Invalid shader source index", StringComparison.Ordinal));

                    res.shaderSources = new[] { new VFXShaderSourceDesc { name = "Pass0", source = "// stub", compute = false } };
                    Stubs.Forget("UnityEditor.VFX.VisualEffectResource.ShowGeneratedShaderFile");
                    res.ShowGeneratedShaderFile(0, 1);
                    Assert.Contains(messages, m => m.Contains("UnityEditor.VFX.VisualEffectResource.ShowGeneratedShaderFile", StringComparison.Ordinal));

                    Assert.Throws<ArgumentNullException>(() => UnityEngine.VFX.VFXManager.ResyncMaterials(null));
                    UnityEngine.VFX.VFXManager.ResyncMaterials(asset);
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                    Stubs.Forget("UnityEditor.VFX.VisualEffectResource.ShowGeneratedShaderFile");
                    Object.DestroyImmediate(asset);
                    Object.DestroyImmediate(res);
                }
            }
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplementedForAllNewMembers()
        {
            var expectedKeys = new[]
            {
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionBool",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionInt",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionUInt",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionFloat",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionVector2",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionVector3",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionVector4",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionMatrix4x4",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionTexture",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionMesh",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionAnimationCurve",
                "UnityEditor.VFX.VisualEffectUtility.GetExpressionGradient",
                "UnityEditor.VFX.VisualEffectResource.SetValueSheet",
                "UnityEditor.VFX.VisualEffectResource.ValidateAsset",
                "UnityEditor.VFX.VisualEffectResource.DeleteAtPath",
                "UnityEditor.VFX.VisualEffectResource.SetAssetPath",
                "UnityEditor.VFX.VisualEffectResource.ShowGeneratedShaderFile",
                "UnityEngine.VFX.VFXManager.ResyncMaterials",
            };
            foreach (var k in expectedKeys) Stubs.Forget(k);

            var messages = new List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new CollectingLogHandler(messages);
            var res = new VisualEffectResource();
            try
            {
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Assert.False(VisualEffectUtility.GetExpressionBool(null, 0));
                    Assert.Equal(0, VisualEffectUtility.GetExpressionInt(null, 0));
                    Assert.Equal(0u, VisualEffectUtility.GetExpressionUInt(null, 0));
                    Assert.Equal(0f, VisualEffectUtility.GetExpressionFloat(null, 0));
                    Assert.Equal(default, VisualEffectUtility.GetExpressionVector2(null, 0));
                    Assert.Equal(default, VisualEffectUtility.GetExpressionVector3(null, 0));
                    Assert.Equal(default, VisualEffectUtility.GetExpressionVector4(null, 0));
                    Assert.Equal(default, VisualEffectUtility.GetExpressionMatrix4x4(null, 0));
                    Assert.Null(VisualEffectUtility.GetExpressionTexture(null, 0));
                    Assert.Null(VisualEffectUtility.GetExpressionMesh(null, 0));
                    Assert.Null(VisualEffectUtility.GetExpressionAnimationCurve(null, 0));
                    Assert.Null(VisualEffectUtility.GetExpressionGradient(null, 0));
                    res.SetValueSheet(null);
                    res.ValidateAsset();
                    VisualEffectResource.DeleteAtPath("Assets/a.vfx");
                    res.SetAssetPath("Assets/a.vfx");
                    res.ShowGeneratedShaderFile(0, 0);
                    UnityEngine.VFX.VFXManager.ResyncMaterials(null);
                }

                foreach (var k in expectedKeys)
                    Assert.Contains(messages, m => m.Contains(k, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Object.DestroyImmediate(res);
                foreach (var k in expectedKeys) Stubs.Forget(k);
            }
        }
    }
}
