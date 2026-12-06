using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;

static class PP2State
{
    internal const string OutVar = "ASSET_POSTPROCESSORS2_OUT";
    internal static bool CaptureEvents;
    internal static readonly List<(string Path, string Entry)> Events = new List<(string, string)>();
    internal static readonly Dictionary<string, string> ExtraDetails = new Dictionary<string, string>();

    internal static void Log(string path, string entry)
    {
        if (!CaptureEvents) return;
        Events.Add((path ?? "", entry));
    }

    internal static string F(float v) => Math.Abs(v) < 1e-6f ? "0" : v.ToString("0.####", CultureInfo.InvariantCulture);
    internal static string V4(Vector4 v) => $"({F(v.x)},{F(v.y)},{F(v.z)},{F(v.w)})";
    internal static string Col(Color c) => $"({F(c.r)},{F(c.g)},{F(c.b)},{F(c.a)})";
    internal static string C32(Color32 c) => $"({c.r},{c.g},{c.b},{c.a})";
}

class PP2Early : AssetPostprocessor
{
    public override int GetPostprocessOrder() => -5;

    void OnPreprocessAsset()
    {
        PP2State.Log(assetPath, $"Early:OnPreprocessAsset:{assetImporter?.GetType().Name ?? "null"}:missing={(assetImporter?.importSettingsMissing == true ? 1 : 0)}");
    }

    void OnPreprocessTexture()
    {
        var imp = (TextureImporter)assetImporter;
        PP2State.Log(assetPath, $"Early:OnPreprocessTexture:shape={imp.textureShape}:filter={imp.filterMode}:missing={(imp.importSettingsMissing ? 1 : 0)}");
        if (!PP2State.CaptureEvents) return;
        if (assetPath == "Assets/Tex/MetaChanged.png")
        {
            imp.filterMode = FilterMode.Point;
            imp.userData = "tex-changed";
        }
        else if (assetPath == "Assets/Tex/MetaUnchanged.png")
        {
            imp.filterMode = FilterMode.Bilinear;
        }
        else if (assetPath == "Assets/Tex/MetaFresh.png")
        {
            imp.filterMode = FilterMode.Point;
            imp.userData = "fresh-tex";
        }
    }

    void OnPreprocessModel()
    {
        PP2State.Log(assetPath, "Early:OnPreprocessModel");
    }

    void OnPreprocessAnimation()
    {
        PP2State.Log(assetPath, "Early:OnPreprocessAnimation");
        if (!PP2State.CaptureEvents) return;
        if (assetPath == "Assets/Models/AnimPreprocessEdit.fbx")
        {
            var mi = (ModelImporter)assetImporter;
            mi.userData = "anim-edited";
            var defaults = mi.defaultClipAnimations;
            if (defaults != null && defaults.Length > 0)
            {
                defaults[0].name = "RenamedClip";
                defaults[0].loopTime = true;
                mi.clipAnimations = defaults;
            }
        }
    }
}

class PP2Main : AssetPostprocessor
{
    public override int GetPostprocessOrder() => 0;

    void OnPreprocessAsset()
    {
        PP2State.Log(assetPath, $"Main:OnPreprocessAsset:{assetImporter?.GetType().Name ?? "null"}");
        if (!PP2State.CaptureEvents) return;
        if (assetPath == "Assets/Misc/Mat.mat" || assetPath == "Assets/Misc/Simple.shader" || assetPath == "Assets/Misc/Sample.ttf")
        {
            if (assetImporter != null) assetImporter.userData = "preproc-userdata";
        }
    }

    void OnPreprocessTexture() => PP2State.Log(assetPath, "Main:OnPreprocessTexture");

    void OnPostprocessTexture(Texture2D texture) =>
        PP2State.Log(assetPath, $"Main:OnPostprocessTexture:{texture.name}:{texture.width}x{texture.height}:r={(texture.isReadable ? 1 : 0)}");

    void OnPostprocessTexture2DArray(Texture2DArray texture)
    {
        PP2State.Log(assetPath,
            $"Main:OnPostprocessTexture2DArray:{texture.name}:{texture.width}x{texture.height}x{texture.depth}:fmt={texture.format}:mips={texture.mipmapCount}:r={(texture.isReadable ? 1 : 0)}");
        texture.filterMode = FilterMode.Point;
        texture.wrapModeW = TextureWrapMode.Clamp;
        if (texture.isReadable && texture.depth > 1)
        {
            var px = texture.GetPixels32(1, 0);
            if (px != null && px.Length > 0)
            {
                PP2State.ExtraDetails[assetPath + ".before0"] = PP2State.C32(px[0]);
                px[0] = new Color32(11, 22, 33, 44);
                texture.SetPixels32(px, 1, 0);
            }
        }
    }

    void OnPostprocessTexture3D(Texture3D texture)
    {
        PP2State.Log(assetPath,
            $"Main:OnPostprocessTexture3D:{texture.name}:{texture.width}x{texture.height}x{texture.depth}:fmt={texture.format}:mips={texture.mipmapCount}:r={(texture.isReadable ? 1 : 0)}");
        texture.filterMode = FilterMode.Point;
        texture.wrapModeW = TextureWrapMode.Clamp;
        if (texture.isReadable && texture.depth > 1)
        {
            var px = texture.GetPixels32(0);
            int idx = texture.width * texture.height; // (0,0,1)
            if (px != null && px.Length > idx)
            {
                PP2State.ExtraDetails[assetPath + ".before01"] = PP2State.C32(px[idx]);
                px[idx] = new Color32(55, 66, 77, 88);
                texture.SetPixels32(px, 0);
            }
        }
    }

    void OnPreprocessModel() => PP2State.Log(assetPath, "Main:OnPreprocessModel");

    void OnPreprocessMaterialDescription(MaterialDescription description, Material material, AnimationClip[] clips) =>
        PP2State.Log(assetPath, $"Main:OnPreprocessMaterialDescription:{description.materialName}:clips={clips.Length}");

    Material OnAssignMaterialModel(Material material, Renderer renderer)
    {
        PP2State.Log(assetPath, $"Main:OnAssignMaterialModel:{material?.name ?? "null"}:{renderer?.name ?? "null"}");
        return null;
    }

    void OnPostprocessGameObjectWithUserProperties(GameObject go, string[] propNames, object[] values) =>
        PP2State.Log(assetPath, $"Main:OnPostprocessGameObjectWithUserProperties:{go.name}:{string.Join(",", propNames)}");

    void OnPreprocessCameraDescription(CameraDescription description, Camera camera, AnimationClip[] clips)
    {
        PP2State.Log(assetPath, $"Main:OnPreprocessCameraDescription:{camera.name}:clips={clips.Length}");
        if (!PP2State.CaptureEvents) return;
        string prefix = $"{assetPath}.cam.{camera.name}";
        PP2State.ExtraDetails[prefix + ".pre"] =
            $"ortho={(camera.orthographic ? 1 : 0)} near={PP2State.F(camera.nearClipPlane)} far={PP2State.F(camera.farClipPlane)} " +
            $"fov={PP2State.F(camera.fieldOfView)} orthoSize={PP2State.F(camera.orthographicSize)} " +
            $"phys={(camera.usePhysicalProperties ? 1 : 0)} focal={PP2State.F(camera.focalLength)} " +
            $"sensor=({PP2State.F(camera.sensorSize.x)},{PP2State.F(camera.sensorSize.y)}) " +
            $"shift=({PP2State.F(camera.lensShift.x)},{PP2State.F(camera.lensShift.y)}) " +
            $"focus={PP2State.F(camera.focusDistance)} gate={camera.gateFit}";
        var sb = new StringBuilder();
        if (description.TryGetProperty("NearPlane", out float nearP)) sb.Append("NearPlane=").Append(PP2State.F(nearP)).Append(';');
        if (description.TryGetProperty("FarPlane", out float farP)) sb.Append("FarPlane=").Append(PP2State.F(farP)).Append(';');
        if (description.TryGetProperty("CameraProjectionType", out int proj)) sb.Append("Proj=").Append(proj).Append(';');
        if (description.TryGetProperty("FocalLength", out float fl)) sb.Append("FocalLength=").Append(PP2State.F(fl)).Append(';');
        if (description.TryGetProperty("FieldOfView", out float fov)) sb.Append("FieldOfView=").Append(PP2State.F(fov)).Append(';');
        if (description.TryGetProperty("ApertureMode", out int am)) sb.Append("ApertureMode=").Append(am).Append(';');
        if (description.TryGetProperty("GateFit", out int gf)) sb.Append("GateFit=").Append(gf).Append(';');
        if (description.TryGetProperty("InterestPosition", out Vector4 ip)) sb.Append("InterestPosition=").Append(PP2State.V4(ip)).Append(';');
        PP2State.ExtraDetails[prefix + ".desc"] = sb.ToString();
        // Mutate camera to verify postprocessor changes persist!
        if (camera.name == "ACam") camera.depth = 7.5f;
    }

    void OnPreprocessLightDescription(LightDescription description, Light light, AnimationClip[] clips)
    {
        PP2State.Log(assetPath, $"Main:OnPreprocessLightDescription:{light.name}:clips={clips.Length}");
        if (!PP2State.CaptureEvents) return;
        string prefix = $"{assetPath}.light.{light.name}";
        PP2State.ExtraDetails[prefix + ".pre"] =
            $"type={light.type} color={PP2State.Col(light.color)} intensity={PP2State.F(light.intensity)} " +
            $"range={PP2State.F(light.range)} spot={PP2State.F(light.spotAngle)} shadows={light.shadows}";
        var sb = new StringBuilder();
        if (description.TryGetProperty("LightType", out int lt)) sb.Append("LightType=").Append(lt).Append(';');
        if (description.TryGetProperty("Intensity", out float inten)) sb.Append("Intensity=").Append(PP2State.F(inten)).Append(';');
        if (description.TryGetProperty("Color", out Vector4 col)) sb.Append("Color=").Append(PP2State.V4(col)).Append(';');
        if (description.TryGetProperty("OuterAngle", out float oa)) sb.Append("OuterAngle=").Append(PP2State.F(oa)).Append(';');
        if (description.TryGetProperty("FarAttenuationEnd", out float fae)) sb.Append("FarAttenuationEnd=").Append(PP2State.F(fae)).Append(';');
        if (description.TryGetProperty("CastShadows", out int cs)) sb.Append("CastShadows=").Append(cs).Append(';');
        PP2State.ExtraDetails[prefix + ".desc"] = sb.ToString();
        // Mutate light to verify postprocessor changes persist!
        if (light.name == "BLight") light.bounceIntensity = 3.25f;
    }

    void OnPostprocessMeshHierarchy(GameObject root) =>
        PP2State.Log(assetPath, $"Main:OnPostprocessMeshHierarchy:{root.name}");

    void OnPostprocessGameObjectWithAnimatedUserProperties(GameObject go, EditorCurveBinding[] bindings)
    {
        var desc = string.Join(";", bindings.Select(b =>
            $"{b.path}|{b.type?.Name ?? "null"}|{b.propertyName}|pptr={(b.isPPtrCurve ? 1 : 0)}|disc={(b.isDiscreteCurve ? 1 : 0)}"));
        PP2State.Log(assetPath, $"Main:OnPostprocessGameObjectWithAnimatedUserProperties:{go.name}:{desc}");
        // Retarget animRetarget onto a MonoBehaviour component property to prove binding mutation works!
        for (int i = 0; i < bindings.Length; i++)
        {
            if (bindings[i].propertyName == "animRetarget")
            {
                if (go.GetComponent<ProbeAnimatedTarget>() == null)
                    go.AddComponent<ProbeAnimatedTarget>();
                bindings[i].type = typeof(ProbeAnimatedTarget);
                bindings[i].propertyName = "retargetedValue";
            }
        }
    }

    void OnPreprocessAnimation() => PP2State.Log(assetPath, "Main:OnPreprocessAnimation");

    void OnPostprocessAnimation(GameObject root, AnimationClip clip) =>
        PP2State.Log(assetPath, $"Main:OnPostprocessAnimation:{root.name}:{clip.name}:len={PP2State.F(clip.length)}:loop={(clip.isLooping ? 1 : 0)}");

    void OnPostprocessModel(GameObject root) =>
        PP2State.Log(assetPath, $"Main:OnPostprocessModel:{root.name}");
}

public static class Postprocessor2Probe
{
    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        var outDir = Environment.GetEnvironmentVariable(PP2State.OutVar);
        if (string.IsNullOrEmpty(outDir)) throw new InvalidOperationException($"{PP2State.OutVar} is not set");
        Directory.CreateDirectory(outDir);
        var values = new SortedDictionary<string, object>(StringComparer.Ordinal);

        void Put(string k, object v) => values[k] = v;

        // Snapshot .meta bytes BEFORE explicit reimports so we can verify exact disk changes!
        string[] metaTracked =
        {
            "Assets/Tex/MetaChanged.png",
            "Assets/Tex/MetaUnchanged.png",
            "Assets/Models/AnimPreprocessEdit.fbx",
            "Assets/Misc/Mat.mat",
            "Assets/Misc/Simple.shader",
            "Assets/Misc/Sample.ttf",
        };
        var metaBefore = new Dictionary<string, string>();
        foreach (var p in metaTracked)
            metaBefore[p] = File.Exists(p + ".meta") ? File.ReadAllText(p + ".meta") : "";

        PP2State.Events.Clear();
        PP2State.ExtraDetails.Clear();
        PP2State.CaptureEvents = true;

        string[] reimportPaths =
        {
            "Assets/Models/FullModel.fbx",
            "Assets/Models/NoCamLight.fbx",
            "Assets/Models/AnimPreprocessEdit.fbx",
            "Assets/Tex/ArrayTex.png",
            "Assets/Tex/ArrayUnreadable.png",
            "Assets/Tex/VolTex.png",
            "Assets/Tex/VolUnreadable.png",
            "Assets/Tex/MetaChanged.png",
            "Assets/Tex/MetaUnchanged.png",
            "Assets/Misc/Mat.mat",
            "Assets/Misc/Data.asset",
            "Assets/Misc/Sample.ttf",
            "Assets/Misc/Simple.shader",
            "Assets/Misc/Simple.compute",
            "Assets/Misc/Helper.cginc",
            "Assets/Scenes/Probe.unity",
            "Assets/Misc",
            "Packages/com.unbound.testpkg/package.json",
            "Packages/com.unbound.testpkg/Runtime/PkgNote.txt",
        };

        foreach (var p in reimportPaths)
            AssetDatabase.ImportAsset(p, ImportAssetOptions.ForceUpdate);

        // Fresh asset without .meta -> first import (importSettingsMissing=true) then reimport (false)
        File.Copy("Assets/Tex/MetaUnchanged.png", "Assets/Tex/MetaFresh.png", overwrite: true);
        AssetDatabase.ImportAsset("Assets/Tex/MetaFresh.png");
        string freshMetaAfterFirst = File.Exists("Assets/Tex/MetaFresh.png.meta") ? File.ReadAllText("Assets/Tex/MetaFresh.png.meta") : "";
        Put("meta.fresh.hasUserData", freshMetaAfterFirst.Contains("userData: fresh-tex"));
        Put("meta.fresh.hasPointFilter", freshMetaAfterFirst.Contains("filterMode: 0"));
        AssetDatabase.ImportAsset("Assets/Tex/MetaFresh.png", ImportAssetOptions.ForceUpdate);

        PP2State.CaptureEvents = false;

        // Group events by assetPath
        var byPath = new Dictionary<string, List<string>>();
        foreach (var (p, e) in PP2State.Events)
        {
            if (!byPath.TryGetValue(p, out var list)) byPath[p] = list = new List<string>();
            list.Add(e);
        }

        foreach (var p in reimportPaths.Concat(new[] { "Assets/Tex/MetaFresh.png" }))
        {
            var list = byPath.TryGetValue(p, out var l) ? l : new List<string>();
            Put($"events.{p}.count", list.Count);
            for (int i = 0; i < list.Count; i++)
                Put($"events.{p}.{i:D2}", list[i]);
        }

        foreach (var kv in PP2State.ExtraDetails)
            Put("detail." + kv.Key, kv.Value);

        // Check loaded FullModel.fbx components, camera/light mutations, and animated user property curves
        var fullModel = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/FullModel.fbx");
        Put("model.full.loaded", fullModel != null);
        if (fullModel != null)
        {
            var acam = fullModel.transform.Find("ACam")?.GetComponent<Camera>();
            Put("model.full.ACam.exists", acam != null);
            if (acam != null)
            {
                Put("model.full.ACam.depth", PP2State.F(acam.depth));
                Put("model.full.ACam.near", PP2State.F(acam.nearClipPlane));
                Put("model.full.ACam.far", PP2State.F(acam.farClipPlane));
                Put("model.full.ACam.fov", PP2State.F(acam.fieldOfView));
                Put("model.full.ACam.ortho", acam.orthographic);
                Put("model.full.ACam.phys", acam.usePhysicalProperties);
                Put("model.full.ACam.focal", PP2State.F(acam.focalLength));
            }
            var ocam = fullModel.transform.Find("OrthoCam")?.GetComponent<Camera>();
            Put("model.full.OrthoCam.exists", ocam != null);
            if (ocam != null)
            {
                Put("model.full.OrthoCam.ortho", ocam.orthographic);
                Put("model.full.OrthoCam.orthoSize", PP2State.F(ocam.orthographicSize));
                Put("model.full.OrthoCam.near", PP2State.F(ocam.nearClipPlane));
                Put("model.full.OrthoCam.far", PP2State.F(ocam.farClipPlane));
            }
            var blight = fullModel.transform.Find("BLight")?.GetComponent<Light>();
            Put("model.full.BLight.exists", blight != null);
            if (blight != null)
            {
                Put("model.full.BLight.type", blight.type.ToString());
                Put("model.full.BLight.intensity", PP2State.F(blight.intensity));
                Put("model.full.BLight.bounceIntensity", PP2State.F(blight.bounceIntensity));
                Put("model.full.BLight.range", PP2State.F(blight.range));
                Put("model.full.BLight.spotAngle", PP2State.F(blight.spotAngle));
                Put("model.full.BLight.shadows", blight.shadows.ToString());
                Put("model.full.BLight.color", PP2State.Col(blight.color));
            }
            var dlight = fullModel.transform.Find("DirLight")?.GetComponent<Light>();
            Put("model.full.DirLight.exists", dlight != null);
            if (dlight != null)
            {
                Put("model.full.DirLight.type", dlight.type.ToString());
                Put("model.full.DirLight.intensity", PP2State.F(dlight.intensity));
                Put("model.full.DirLight.shadows", dlight.shadows.ToString());
            }
            var plight = fullModel.transform.Find("PointLight")?.GetComponent<Light>();
            Put("model.full.PointLight.exists", plight != null);
            if (plight != null)
            {
                Put("model.full.PointLight.type", plight.type.ToString());
                Put("model.full.PointLight.range", PP2State.F(plight.range));
            }
            var animNode = fullModel.transform.Find("AnimProps");
            Put("model.full.AnimProps.hasTarget", animNode != null && animNode.GetComponent<ProbeAnimatedTarget>() != null);
        }

        var fullClips = AssetDatabase.LoadAllAssetsAtPath("Assets/Models/FullModel.fbx")
            .OfType<AnimationClip>().Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal))
            .OrderBy(c => c.name, StringComparer.Ordinal).ToArray();
        Put("model.full.clips.count", fullClips.Length);
        if (fullClips.Length > 0)
        {
            var clip = fullClips[0];
            Put("model.full.clip0.name", clip.name);
            var bindings = AnimationUtility.GetCurveBindings(clip)
                .OrderBy(b => b.path, StringComparer.Ordinal)
                .ThenBy(b => b.type?.Name ?? "", StringComparer.Ordinal)
                .ThenBy(b => b.propertyName, StringComparer.Ordinal)
                .ToArray();
            Put("model.full.clip0.bindings", string.Join(";", bindings.Select(b =>
            {
                var curve = AnimationUtility.GetEditorCurve(clip, b);
                string sample = curve != null ? $"@{PP2State.F(curve.Evaluate(0f))},{PP2State.F(curve.Evaluate(0.5f))},{PP2State.F(curve.Evaluate(1f))}" : "";
                return $"{b.path}|{b.type?.Name ?? "null"}|{b.propertyName}{sample}";
            })));
        }

        // NoCamLight control
        var noCamLight = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/NoCamLight.fbx");
        Put("model.nocamlight.hasCam", noCamLight != null && noCamLight.GetComponentInChildren<Camera>(true) != null);
        Put("model.nocamlight.hasLight", noCamLight != null && noCamLight.GetComponentInChildren<Light>(true) != null);
        var noCamClips = AssetDatabase.LoadAllAssetsAtPath("Assets/Models/NoCamLight.fbx")
            .OfType<AnimationClip>().Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal)).ToArray();
        Put("model.nocamlight.clips.count", noCamClips.Length);

        // AnimPreprocessEdit control (clip renamed & loopTime=true in OnPreprocessAnimation + extraUserProperties)
        var editClips = AssetDatabase.LoadAllAssetsAtPath("Assets/Models/AnimPreprocessEdit.fbx")
            .OfType<AnimationClip>().Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal))
            .OrderBy(c => c.name, StringComparer.Ordinal).ToArray();
        Put("model.animedit.clips.count", editClips.Length);
        if (editClips.Length > 0)
        {
            Put("model.animedit.clip0.name", editClips[0].name);
            Put("model.animedit.clip0.loop", editClips[0].isLooping);
            var eb = AnimationUtility.GetCurveBindings(editClips[0])
                .OrderBy(b => b.path, StringComparer.Ordinal)
                .ThenBy(b => b.type?.Name ?? "", StringComparer.Ordinal)
                .ThenBy(b => b.propertyName, StringComparer.Ordinal)
                .Select(b => $"{b.path}|{b.type?.Name ?? "null"}|{b.propertyName}");
            Put("model.animedit.clip0.bindings", string.Join(";", eb));
        }

        // Layered textures post-load verification
        var arr = AssetDatabase.LoadAssetAtPath<Texture2DArray>("Assets/Tex/ArrayTex.png");
        Put("tex.array.loaded", arr != null);
        if (arr != null)
        {
            Put("tex.array.info", $"{arr.width}x{arr.height}x{arr.depth}:r={(arr.isReadable ? 1 : 0)}:filter={arr.filterMode}:wrapW={arr.wrapModeW}");
            Put("tex.array.s1p0", PP2State.C32(arr.GetPixels32(1, 0)[0]));
        }
        var arrU = AssetDatabase.LoadAssetAtPath<Texture2DArray>("Assets/Tex/ArrayUnreadable.png");
        Put("tex.arrayU.loaded", arrU != null);
        if (arrU != null)
            Put("tex.arrayU.info", $"{arrU.width}x{arrU.height}x{arrU.depth}:r={(arrU.isReadable ? 1 : 0)}:filter={arrU.filterMode}:wrapW={arrU.wrapModeW}");

        var vol = AssetDatabase.LoadAssetAtPath<Texture3D>("Assets/Tex/VolTex.png");
        Put("tex.vol.loaded", vol != null);
        if (vol != null)
        {
            Put("tex.vol.info", $"{vol.width}x{vol.height}x{vol.depth}:r={(vol.isReadable ? 1 : 0)}:filter={vol.filterMode}:wrapW={vol.wrapModeW}");
            Put("tex.vol.p001", PP2State.C32(vol.GetPixels32(0)[vol.width * vol.height]));
        }
        var volU = AssetDatabase.LoadAssetAtPath<Texture3D>("Assets/Tex/VolUnreadable.png");
        Put("tex.volU.loaded", volU != null);
        if (volU != null)
            Put("tex.volU.info", $"{volU.width}x{volU.height}x{volU.depth}:r={(volU.isReadable ? 1 : 0)}:filter={volU.filterMode}:wrapW={volU.wrapModeW}");

        // .meta write checks
        foreach (var p in metaTracked)
        {
            string after = File.Exists(p + ".meta") ? File.ReadAllText(p + ".meta") : "";
            Put($"meta.{p}.changed", after != metaBefore[p]);
            var imp = AssetImporter.GetAtPath(p);
            Put($"meta.{p}.userData", imp != null ? imp.userData : "<null>");
            Put($"meta.{p}.diskHasUserData", imp != null && !string.IsNullOrEmpty(imp.userData) && after.Contains("userData: " + imp.userData));
        }

        // Write values.jsonl
        var sb = new StringBuilder();
        foreach (var kv in values)
        {
            sb.Append("{\"k\":\"").Append(Escape(kv.Key)).Append("\",\"v\":");
            switch (kv.Value)
            {
                case bool b: sb.Append(b ? "true" : "false"); break;
                case int i: sb.Append(i.ToString(CultureInfo.InvariantCulture)); break;
                case float f: sb.Append(f.ToString("R", CultureInfo.InvariantCulture)); break;
                case double d: sb.Append(d.ToString("R", CultureInfo.InvariantCulture)); break;
                default: sb.Append('"').Append(Escape(Convert.ToString(kv.Value, CultureInfo.InvariantCulture) ?? "")).Append('"'); break;
            }
            sb.Append("}\n");
        }
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), sb.ToString());
    }

    static string Escape(string s) =>
        s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");
}
