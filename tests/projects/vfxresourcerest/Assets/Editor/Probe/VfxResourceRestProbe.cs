using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEditor.VFX;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.VFX;
using Object = UnityEngine.Object;

public static class VfxResourceRestProbe
{
    const string GraphPath = "Assets/Graphs/BoundsAuto.vfx";
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    static readonly List<string> s_Lines = new List<string>();

    static string Esc(string s) =>
        s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");

    static void Row(string key, object value)
    {
        string s = value == null ? "<null>" : Convert.ToString(value, Inv);
        s_Lines.Add("{\"k\":\"" + Esc(key) + "\",\"v\":\"" + Esc(s) + "\"}");
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "<null>" : Convert.ToString(r, Inv); }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    public static void Record()
    {
        s_Lines.Clear();
        try
        {
            AssetDatabase.ImportAsset(GraphPath, ImportAssetOptions.ForceUpdate);
            var resource = VisualEffectResource.GetResourceAtPath(GraphPath);
            var asset = resource.asset;

            // 1. Build a synthetic compiled expression sheet with constants of all 12 types so we can
            //    probe VisualEffectUtility.GetExpression* and VisualEffectResource.SetValueSheet cleanly.
            var tex = new Texture2D(2, 2, TextureFormat.RGBA32, false) { name = "VfxExprTex" };
            var mesh = new Mesh { name = "VfxExprMesh" };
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

            var customRes = new VisualEffectResource();
            var go = new GameObject("VfxExprProbeGo");
            try
            {
                // Compile a 14-expression sheet during ImportAsset by temporarily intercepting onCompileResource
                // for tmpRes so Unity's VisualEffectImporter populates tmpAsset with our compiled sheet.
                string tmpPath = "Assets/Graphs/VfxResourceRestTmp.vfx";
                VisualEffectAssetEditorUtility.CreateNewAsset(tmpPath);
                AssetDatabase.ImportAsset(tmpPath, ImportAssetOptions.ForceUpdate);
                var tmpRes = VisualEffectResource.GetResourceAtPath(tmpPath);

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
                    new VFXExpressionDesc { op = VFXExpressionOperation.Add, data = new[] { 3, 12, 0, (int)VFXValueType.Float } },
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
                        new VFXExposedMapping { mapping = new VFXMapping { name = "ExpTex", index = 8 }, space = VFXSpace.None },
                        new VFXExposedMapping { mapping = new VFXMapping { name = "ExpMesh", index = 9 }, space = VFXSpace.None },
                        new VFXExposedMapping { mapping = new VFXMapping { name = "ExpOverridden", index = 12 }, space = VFXSpace.None },
                    },
                };
                var systems = new[]
                {
                    new VFXEditorSystemDesc
                    {
                        type = VFXSystemType.Spawner,
                        name = "ProbeSpawner",
                        flags = VFXSystemFlag.SystemDefault,
                        tasks = Array.Empty<VFXEditorTaskDesc>(),
                        values = Array.Empty<VFXMapping>(),
                        buffers = Array.Empty<VFXMapping>(),
                        capacity = 0,
                        layer = 0,
                    },
                };
                var compileHookField = typeof(VisualEffectResource).GetField("onCompileResource",
                    System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Public);
                var prevCompile = (Action<VisualEffectResource>)compileHookField.GetValue(null);
                Action<VisualEffectResource> hook = r =>
                {
                    if (ReferenceEquals(r, tmpRes) || AssetDatabase.GetAssetPath(r) == tmpPath)
                    {
                        r.SetRuntimeData(sheet, systems, Array.Empty<VFXEventDesc>(),
                            Array.Empty<VFXGPUBufferDesc>(), Array.Empty<VFXCPUBufferDesc>(), Array.Empty<VFXTemporaryGPUBufferDesc>(),
                            Array.Empty<VFXShaderSourceDesc>(), ShadowCastingMode.Off, MotionVectorGenerationMode.Camera,
                            VFXInstancingDisabledReason.None, 3u);
                    }
                    else
                    {
                        prevCompile?.Invoke(r);
                    }
                };
                compileHookField.SetValue(null, hook);
                try
                {
                    AssetDatabase.ImportAsset(tmpPath, ImportAssetOptions.ForceUpdate);
                }
                finally
                {
                    compileHookField.SetValue(null, prevCompile);
                }
                tmpRes = VisualEffectResource.GetResourceAtPath(tmpPath);
                var tmpAsset = tmpRes.asset;

                var vfx = go.AddComponent<VisualEffect>();
                vfx.visualEffectAsset = tmpAsset;
                vfx.Reinit();
                vfx.SetTexture("ExpTex", tex);
                vfx.SetMesh("ExpMesh", mesh);
                vfx.Simulate(0.016f, 1);

                // Read all 12 expression types
                Row("expr.bool", VisualEffectUtility.GetExpressionBool(vfx, 0));
                Row("expr.int", VisualEffectUtility.GetExpressionInt(vfx, 1));
                Row("expr.uint", VisualEffectUtility.GetExpressionUInt(vfx, 2));
                Row("expr.float", VisualEffectUtility.GetExpressionFloat(vfx, 3).ToString("R", Inv));
                var v2 = VisualEffectUtility.GetExpressionVector2(vfx, 4);
                Row("expr.vec2", string.Format(Inv, "{0:R},{1:R}", v2.x, v2.y));
                var v3 = VisualEffectUtility.GetExpressionVector3(vfx, 5);
                Row("expr.vec3", string.Format(Inv, "{0:R},{1:R},{2:R}", v3.x, v3.y, v3.z));
                var v4 = VisualEffectUtility.GetExpressionVector4(vfx, 6);
                Row("expr.vec4", string.Format(Inv, "{0:R},{1:R},{2:R},{3:R}", v4.x, v4.y, v4.z, v4.w));
                var m = VisualEffectUtility.GetExpressionMatrix4x4(vfx, 7);
                Row("expr.mat4", string.Format(Inv, "{0:R},{1:R},{2:R},{3:R}", m.m00, m.m11, m.m22, m.m33));
                var gotTex = VisualEffectUtility.GetExpressionTexture(vfx, 8);
                Row("expr.tex", gotTex == tex ? "same" : (gotTex == null ? "null" : gotTex.name));
                var gotMesh = VisualEffectUtility.GetExpressionMesh(vfx, 9);
                Row("expr.mesh", gotMesh == mesh ? "same" : (gotMesh == null ? "null" : gotMesh.name));
                var gotCurve = VisualEffectUtility.GetExpressionAnimationCurve(vfx, 10);
                Row("expr.curve", gotCurve == null ? "null" : string.Format(Inv, "len={0}|k0={1:R}|k1={2:R}", gotCurve.length, gotCurve.keys[0].value, gotCurve.keys[1].value));
                var gotGrad = VisualEffectUtility.GetExpressionGradient(vfx, 11);
                Row("expr.grad", gotGrad == null ? "null" : string.Format(Inv, "ck={0}|ak={1}|a0={2:R}", gotGrad.colorKeys.Length, gotGrad.alphaKeys.Length, gotGrad.alphaKeys[0].alpha));

                // Error / edge cases for GetExpression*
                Row("expr.nullEffect.float", TryEval(() => VisualEffectUtility.GetExpressionFloat(null, 0)));
                Row("expr.oob.float", TryEval(() => VisualEffectUtility.GetExpressionFloat(vfx, 999)));
                Row("expr.wrongType.float", TryEval(() => VisualEffectUtility.GetExpressionFloat(vfx, 1)));
                Row("expr.wrongType.tex", TryEval(() => VisualEffectUtility.GetExpressionTexture(vfx, 3)));

                // 2. VisualEffectResource.SetValueSheet (with an overridden exposed float and derived Add expression)
                vfx.SetFloat("ExpOverridden", 100f);
                vfx.Simulate(0.016f, 1);
                Row("expr.derived.before", VisualEffectUtility.GetExpressionFloat(vfx, 13).ToString("R", Inv));
                var updatedValues = new VFXExpressionValueContainerDesc[]
                {
                    new VFXExpressionValueContainerDesc<bool> { expressionIndex = 0, value = false },
                    new VFXExpressionValueContainerDesc<int> { expressionIndex = 1, value = 123 },
                    new VFXExpressionValueContainerDesc<uint> { expressionIndex = 2, value = 999u },
                    new VFXExpressionValueContainerDesc<float> { expressionIndex = 3, value = 9.25f },
                    new VFXExpressionValueContainerDesc<Vector2> { expressionIndex = 4, value = new Vector2(10f, 20f) },
                    new VFXExpressionValueContainerDesc<Vector3> { expressionIndex = 5, value = new Vector3(11f, 12f, 13f) },
                    new VFXExpressionValueContainerDesc<Vector4> { expressionIndex = 6, value = new Vector4(1f, 2f, 3f, 4f) },
                    new VFXExpressionValueContainerDesc<Matrix4x4> { expressionIndex = 7, value = Matrix4x4.identity },
                    new VFXExpressionObjectValueContainerDesc<Texture> { expressionIndex = 8, instanceID = tex.GetInstanceID() },
                    new VFXExpressionObjectValueContainerDesc<Mesh> { expressionIndex = 9, instanceID = mesh.GetInstanceID() },
                    new VFXExpressionValueContainerDesc<AnimationCurve> { expressionIndex = 10, value = curve },
                    new VFXExpressionValueContainerDesc<Gradient> { expressionIndex = 11, value = grad },
                    new VFXExpressionValueContainerDesc<float> { expressionIndex = 12, value = 2.5f },
                };
                string setSheetRes = TryEval(() => { tmpRes.SetValueSheet(updatedValues); return "ok"; });
                float fImmediate = VisualEffectUtility.GetExpressionFloat(vfx, 3);
                int iImmediate = VisualEffectUtility.GetExpressionInt(vfx, 1);
                bool bImmediate = VisualEffectUtility.GetExpressionBool(vfx, 0);
                float propImmediate = vfx.GetFloat("ExpFloat");
                float ovrImmediate = vfx.GetFloat("ExpOverridden");
                float ovrExprImm = VisualEffectUtility.GetExpressionFloat(vfx, 12);
                vfx.Simulate(0.016f, 1);
                float derivedAfterSim = VisualEffectUtility.GetExpressionFloat(vfx, 13);
                vfx.Reinit();
                float fAfterReinit = VisualEffectUtility.GetExpressionFloat(vfx, 3);
                float ovrAfterReinit = vfx.GetFloat("ExpOverridden");
                Row("setValueSheet.update",
                    string.Format(Inv, "res={0}|fImm={1:R}|iImm={2}|bImm={3}|pImm={4:R}|ovrP={5:R}|ovrE={6:R}|derSim={7:R}|fReinit={8:R}|ovrReinit={9:R}",
                        setSheetRes, fImmediate, iImmediate, bImmediate, propImmediate, ovrImmediate, ovrExprImm, derivedAfterSim, fAfterReinit, ovrAfterReinit));
                Row("setValueSheet.null", TryEval(() => { tmpRes.SetValueSheet(null); return "ok"; }));

                // 3. VisualEffectResource.ValidateAsset, SetAssetPath, DeleteAtPath, ShowGeneratedShaderFile (oob)
                Row("resource.validate", TryEval(() => { resource.ValidateAsset(); return "ok"; }));
                Row("resource.showShaderOobNeg", TryEval(() => { resource.ShowGeneratedShaderFile(-1, 0); return "ok"; }));
                Row("resource.showShaderOobHigh", TryEval(() => { resource.ShowGeneratedShaderFile(999, 0); return "ok"; }));

                string customPath = "Assets/Graphs/VfxResourceRestCustom.vfx";
                string customSetPath = TryEval(() => { customRes.SetAssetPath(customPath); return "ok"; });
                Row("resource.setAssetPath.new",
                    $"res={customSetPath}|assetPath={AssetDatabase.GetAssetPath(customRes)}|atCustom={VisualEffectResource.GetResourceAtPath(customPath) == customRes}|fileCustom={File.Exists(customPath)}");
                VisualEffectResource.DeleteAtPath(customPath);

                string movedPath = "Assets/Graphs/VfxResourceRestMoved.vfx";
                string setPathRes = TryEval(() => { tmpRes.SetAssetPath(movedPath); return "ok"; });
                Row("resource.setAssetPath",
                    $"res={setPathRes}|assetPath={AssetDatabase.GetAssetPath(tmpRes)}|atOld={VisualEffectResource.GetResourceAtPath(tmpPath) != null}|atNew={VisualEffectResource.GetResourceAtPath(movedPath) != null}|fileOld={File.Exists(tmpPath)}|fileNew={File.Exists(movedPath)}");

                bool tmpExistedBefore = File.Exists(tmpPath);
                string delExistingRes = TryEval(() => { VisualEffectResource.DeleteAtPath(tmpPath); return "ok"; });
                Row("resource.deleteAtPath.existing",
                    $"res={delExistingRes}|before={tmpExistedBefore}|atTmp={VisualEffectResource.GetResourceAtPath(tmpPath) != null}|fileTmp={File.Exists(tmpPath)}");
                string delMissing = TryEval(() => { VisualEffectResource.DeleteAtPath("Assets/Graphs/DoesNotExist.vfx"); return "ok"; });
                Row("resource.deleteMissing", delMissing);

                // 4. VFXManager.ResyncMaterials
                Row("vfxmgr.resync.valid", TryEval(() => { UnityEngine.VFX.VFXManager.ResyncMaterials(asset); return "ok"; }));
                Row("vfxmgr.resync.null", TryEval(() => { UnityEngine.VFX.VFXManager.ResyncMaterials(null); return "ok"; }));
            }
            finally
            {
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(customRes);
                Object.DestroyImmediate(tex);
                Object.DestroyImmediate(mesh);
            }
        }
        catch (Exception e)
        {
            Row("fatal", e.GetType().Name + ":" + e.Message);
        }
        finally
        {
            s_Lines.Add("{\"k\":\"complete\",\"v\":true}");
            var dir = Environment.GetEnvironmentVariable("VFX_RESOURCE_REST_OUT");
            if (!string.IsNullOrEmpty(dir))
            {
                Directory.CreateDirectory(dir);
                File.WriteAllLines(Path.Combine(dir, "values.jsonl"), s_Lines, new UTF8Encoding(false));
            }
        }
    }

    public static void RecordAndExit()
    {
        Record();
        EditorApplication.Exit(0);
    }
}
