#pragma warning disable CS0618
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class ModelAudioImportersProbe
{
    const string OutVar = "MODEL_AUDIO_IMPORTERS_OUT";
    const string ObjPath = "Assets/Models/Current.obj";
    const string FbxPath = "Assets/Resources/Smoothing/EdgesCross.fbx";
    const string RigPath = "Assets/Resources/Models/RigExposed.fbx";
    const string WavPath = "Assets/Audio/Current.wav";

    static readonly List<string> s_Lines = new List<string>();

    public static void RecordAndExit()
    {
        int code = 0;
        try
        {
            Record();
        }
        catch (Exception ex)
        {
            Debug.LogError("ModelAudioImportersProbe FAILED: " + ex);
            code = 1;
        }
        finally
        {
            EditorApplication.Exit(code);
        }
    }

    public static void Record()
    {
        s_Lines.Clear();
        var outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir))
            throw new InvalidOperationException($"{OutVar} is not set");
        Directory.CreateDirectory(outDir);

        RecordModelDefaults();
        RecordModelMeshOptFlags();
        RecordModelAliases();
        RecordModelClamping();
        RecordModelAvatarAndSource();
        RecordModelSaveAndReimport();
        RecordModelExtractTextures();
        RecordAudioOverrides();

        s_Lines.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), string.Join("\n", s_Lines) + "\n", new UTF8Encoding(false));
    }

    static void Add(string key, string value)
    {
        s_Lines.Add("{\"k\":" + JsonStr(key) + ",\"v\":" + JsonStr(value) + "}");
    }

    static string JsonStr(string s)
    {
        if (s == null) return "null";
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            switch (c)
            {
                case '"': sb.Append("\\\""); break;
                case '\\': sb.Append("\\\\"); break;
                case '\b': sb.Append("\\b"); break;
                case '\f': sb.Append("\\f"); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default:
                    if (c < 0x20) sb.AppendFormat(CultureInfo.InvariantCulture, "\\u{0:x4}", (int)c);
                    else sb.Append(c);
                    break;
            }
        }
        sb.Append('"');
        return sb.ToString();
    }

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);
    static string Arr(string[] a) => a == null ? "<null>" : "[" + string.Join(",", a) + "]";
    static string ObjDesc(UnityEngine.Object o) => o == null ? "null" : $"{o.GetType().Name}:{o.name}";

    static object GetInternalProp(object target, string name)
    {
        var p = target.GetType().GetProperty(name, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        return p == null ? "<missing>" : p.GetValue(target);
    }

    static void SetInternalProp(object target, string name, object value)
    {
        var p = target.GetType().GetProperty(name, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        p?.SetValue(target, value);
    }

    static object CallInternal(object target, string name, Type[] sig, object[] args)
    {
        var m = target.GetType().GetMethod(name, BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public, null, sig, null);
        return m == null ? "<missing>" : m.Invoke(target, args);
    }

    static string TryStr(Func<string> f)
    {
        try { return f(); }
        catch (TargetInvocationException tie) { return "EX:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception e) { return "EX:" + e.GetType().Name; }
    }

    static string TrySet(Action set, Func<string> read)
    {
        try
        {
            set();
            return read();
        }
        catch (TargetInvocationException tie)
        {
            var e = tie.InnerException ?? tie;
            return "EX:" + e.GetType().Name + ":" + e.Message.Replace("\r\n", "|").Replace("\n", "|");
        }
        catch (Exception e)
        {
            return "EX:" + e.GetType().Name + ":" + e.Message.Replace("\r\n", "|").Replace("\n", "|");
        }
    }

    static string SnapshotModel(ModelImporter m)
    {
        return string.Join("|", new[]
        {
            $"matMode={(int)m.materialImportMode}",
            $"matName={(int)m.materialName}",
            $"matSearch={(int)m.materialSearch}",
            $"matLoc={(int)m.materialLocation}",
            $"gScale={F(m.globalScale)}",
            $"useFileScale={m.useFileScale}",
            $"isFileScaleUsed={m.isFileScaleUsed}",
            $"useFileUnits={m.useFileUnits}",
            $"isUseFileUnitsSup={m.isUseFileUnitsSupported}",
            $"vis={m.importVisibility}",
            $"srgb={m.useSRGBMaterialColor}",
            $"sortHier={m.sortHierarchyByName}",
            $"swapUV={m.swapUVChannels}",
            $"keepQuads={m.keepQuads}",
            $"weld={m.weldVertices}",
            $"bakeAxis={m.bakeAxisConversion}",
            $"presHier={m.preserveHierarchy}",
            $"strictVtx={m.strictVertexDataChecks}",
            $"idxFmt={(int)m.indexFormat}",
            $"optFlags={(int)m.meshOptimizationFlags}",
            $"optPoly={m.optimizeMeshPolygons}",
            $"optVert={m.optimizeMeshVertices}",
            $"optMesh={m.optimizeMesh}",
            $"skinW={(int)m.skinWeights}",
            $"maxBones={m.maxBonesPerVertex}",
            $"minWeight={F(m.minBoneWeight)}",
            $"optBones={m.optimizeBones}",
            $"bsDeform={m.importBlendShapeDeformPercent}",
            $"uv2Ang={F(m.secondaryUVAngleDistortion)}",
            $"uv2Area={F(m.secondaryUVAreaDistortion)}",
            $"uv2Hard={F(m.secondaryUVHardAngle)}",
            $"uv2MargM={(int)m.secondaryUVMarginMethod}",
            $"uv2Pack={F(m.secondaryUVPackMargin)}",
            $"uv2MinRes={F(m.secondaryUVMinLightmapResolution)}",
            $"uv2MinObj={F(m.secondaryUVMinObjectScale)}",
            $"norm={(int)m.importNormals}",
            $"normObs={(int)m.normalImportMode}",
            $"tang={(int)m.importTangents}",
            $"tangObs={(int)m.tangentImportMode}",
            $"splitTang={m.splitTangentsAcrossSeams}",
            $"smoothAng={F(m.normalSmoothingAngle)}",
            $"normCalc={(int)m.normalCalculationMode}",
            $"normSrc={(int)m.normalSmoothingSource}",
            $"bsNorm={(int)m.importBlendShapeNormals}",
            $"legBSNorm={GetInternalProp(m, "legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes")}",
            $"impAnim={m.importAnimation}",
            $"genAnim={(int)m.generateAnimations}",
            $"bakeIK={m.bakeIK}",
            $"resamp={m.resampleCurves}",
            $"resampObs={m.resampleRotations}",
            $"remConstS={m.removeConstantScaleCurves}",
            $"optGO={m.optimizeGameObjects}",
            $"extraExp={Arr(m.extraExposedTransformPaths)}",
            $"extraUser={Arr(m.extraUserProperties)}",
            $"animComp={(int)m.animationCompression}",
            $"impAnimCust={m.importAnimatedCustomProperties}",
            $"impConstr={m.importConstraints}",
            $"rotErr={F(m.animationRotationError)}",
            $"posErr={F(m.animationPositionError)}",
            $"sclErr={F(m.animationScaleError)}",
            $"wrap={(int)m.animationWrapMode}",
            $"humOver={(int)m.humanoidOversampling}",
            $"motion={m.motionNodeName ?? "<null>"}",
            $"animType={(int)m.animationType}",
            $"avatarSetup={(int)m.avatarSetup}",
            $"srcAvatar={ObjDesc(m.sourceAvatar)}",
            $"autoMap={m.autoGenerateAvatarMappingIfUnspecified}",
            $"refClips={Arr(m.referencedClips)}",
        });
    }

    static void RecordModelDefaults()
    {
        Add("model/defaults/obj", SnapshotModel((ModelImporter)AssetImporter.GetAtPath(ObjPath)));
        Add("model/defaults/fbx", SnapshotModel((ModelImporter)AssetImporter.GetAtPath(FbxPath)));
        Add("model/defaults/rig", SnapshotModel((ModelImporter)AssetImporter.GetAtPath(RigPath)));
    }

    static string OptTuple(ModelImporter m) =>
        $"flags={(int)m.meshOptimizationFlags},poly={m.optimizeMeshPolygons},vert={m.optimizeMeshVertices},mesh={m.optimizeMesh}";

    static void RecordModelMeshOptFlags()
    {
        var m = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        var orig = m.meshOptimizationFlags;
        var steps = new List<string>();
        foreach (int f in new[] { 0, 1, 2, 3, -1, 4 })
        {
            m.meshOptimizationFlags = (MeshOptimizationFlags)f;
            steps.Add($"setFlags({f})=>{OptTuple(m)}");
        }
        m.meshOptimizationFlags = 0;
        m.optimizeMeshPolygons = true; steps.Add($"0+polyT=>{OptTuple(m)}");
        m.optimizeMeshVertices = true; steps.Add($"+vertT=>{OptTuple(m)}");
        m.optimizeMeshPolygons = false; steps.Add($"+polyF=>{OptTuple(m)}");
        m.optimizeMeshVertices = false; steps.Add($"+vertF=>{OptTuple(m)}");
        m.meshOptimizationFlags = MeshOptimizationFlags.Everything;
        m.optimizeMeshPolygons = false; steps.Add($"all+polyF=>{OptTuple(m)}");
        m.meshOptimizationFlags = MeshOptimizationFlags.Everything;
        m.optimizeMeshVertices = false; steps.Add($"all+vertF=>{OptTuple(m)}");
        m.meshOptimizationFlags = 0;
        m.optimizeMesh = false; steps.Add($"0+meshF=>{OptTuple(m)}");
        m.meshOptimizationFlags = MeshOptimizationFlags.VertexOrder;
        m.optimizeMesh = false; steps.Add($"vert+meshF=>{OptTuple(m)}");
        m.meshOptimizationFlags = 0;
        m.optimizeMesh = true; steps.Add($"0+meshT=>{OptTuple(m)}");
        m.optimizeMesh = false; steps.Add($"+meshF=>{OptTuple(m)}");
        m.meshOptimizationFlags = MeshOptimizationFlags.Everything;
        m.optimizeMesh = false; steps.Add($"all+meshF=>{OptTuple(m)}");
        m.meshOptimizationFlags = orig;
        Add("model/meshOptFlags", string.Join(";", steps));
    }

    static void RecordModelAliases()
    {
        var m = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        var origN = m.importNormals;
        var origT = m.importTangents;
        var origR = m.resampleCurves;
        var steps = new List<string>();

        foreach (ModelImporterNormals n in new[] { ModelImporterNormals.Import, ModelImporterNormals.Calculate, ModelImporterNormals.None })
        {
            m.importNormals = n;
            steps.Add($"impN({(int)n})=>obs={(int)m.normalImportMode}");
        }
        foreach (ModelImporterTangentSpaceMode n in new[] { ModelImporterTangentSpaceMode.Import, ModelImporterTangentSpaceMode.Calculate, ModelImporterTangentSpaceMode.None })
        {
            m.normalImportMode = n;
            steps.Add($"obsN({(int)n})=>imp={(int)m.importNormals}");
        }
        foreach (ModelImporterTangents t in new[] { ModelImporterTangents.Import, ModelImporterTangents.CalculateLegacy, ModelImporterTangents.None, ModelImporterTangents.CalculateMikk, ModelImporterTangents.CalculateLegacyWithSplitTangents })
        {
            m.importTangents = t;
            steps.Add($"impT({(int)t})=>obs={(int)m.tangentImportMode},split={m.splitTangentsAcrossSeams}");
        }
        m.importTangents = ModelImporterTangents.CalculateLegacy;
        m.splitTangentsAcrossSeams = true;
        steps.Add($"legacy+splitT=>t={(int)m.importTangents},split={m.splitTangentsAcrossSeams}");
        m.splitTangentsAcrossSeams = false;
        steps.Add($"+splitF=>t={(int)m.importTangents},split={m.splitTangentsAcrossSeams}");
        m.importTangents = ModelImporterTangents.CalculateMikk;
        m.splitTangentsAcrossSeams = true;
        steps.Add($"mikk+splitT=>t={(int)m.importTangents},split={m.splitTangentsAcrossSeams}");
        m.importTangents = ModelImporterTangents.None;
        m.splitTangentsAcrossSeams = true;
        steps.Add($"none+splitT=>t={(int)m.importTangents},split={m.splitTangentsAcrossSeams}");
        m.tangentImportMode = ModelImporterTangentSpaceMode.Calculate;
        steps.Add($"obsT(Calc)=>t={(int)m.importTangents},obs={(int)m.tangentImportMode}");
        m.tangentImportMode = ModelImporterTangentSpaceMode.None;
        steps.Add($"obsT(None)=>t={(int)m.importTangents},obs={(int)m.tangentImportMode}");
        m.resampleRotations = false;
        steps.Add($"rotF=>curves={m.resampleCurves},rot={m.resampleRotations}");
        m.resampleRotations = true;
        steps.Add($"rotT=>curves={m.resampleCurves},rot={m.resampleRotations}");

        m.importNormals = origN;
        m.importTangents = origT;
        m.resampleCurves = origR;
        Add("model/aliases", string.Join(";", steps));
    }

    static void RecordModelClamping()
    {
        var m = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        var parts = new List<string>();

        float origSmooth = m.normalSmoothingAngle;
        foreach (float v in new[] { -10f, 0f, 60f, 180f, 250f })
            parts.Add($"smooth({F(v)})=" + TrySet(() => m.normalSmoothingAngle = v, () => F(m.normalSmoothingAngle)));
        m.normalSmoothingAngle = origSmooth;

        int origMaxB = m.maxBonesPerVertex;
        foreach (int v in new[] { -1, 0, 1, 4, 32, 255, 256 })
            parts.Add($"maxB({v})=" + TrySet(() => m.maxBonesPerVertex = v, () => m.maxBonesPerVertex.ToString(CultureInfo.InvariantCulture)));
        m.maxBonesPerVertex = origMaxB;

        float origMinW = m.minBoneWeight;
        foreach (float v in new[] { -1f, 0f, 0.25f, 1f, 2f, float.NaN })
            parts.Add($"minW({F(v)})=" + TrySet(() => m.minBoneWeight = v, () => F(m.minBoneWeight)));
        m.minBoneWeight = origMinW;

        float origRot = m.animationRotationError, origPos = m.animationPositionError, origScl = m.animationScaleError;
        parts.Add("rotErr(-1)=" + TrySet(() => m.animationRotationError = -1f, () => F(m.animationRotationError)));
        parts.Add("rotErr(0)=" + TrySet(() => m.animationRotationError = 0f, () => F(m.animationRotationError)));
        parts.Add("posErr(-1)=" + TrySet(() => m.animationPositionError = -1f, () => F(m.animationPositionError)));
        parts.Add("sclErr(-1)=" + TrySet(() => m.animationScaleError = -1f, () => F(m.animationScaleError)));
        m.animationRotationError = origRot; m.animationPositionError = origPos; m.animationScaleError = origScl;

        float origAng = m.secondaryUVAngleDistortion, origArea = m.secondaryUVAreaDistortion, origHard = m.secondaryUVHardAngle;
        float origPack = m.secondaryUVPackMargin, origRes = m.secondaryUVMinLightmapResolution, origObj = m.secondaryUVMinObjectScale;
        parts.Add("uvAng(-5)=" + TrySet(() => m.secondaryUVAngleDistortion = -5f, () => F(m.secondaryUVAngleDistortion)));
        parts.Add("uvAng(150)=" + TrySet(() => m.secondaryUVAngleDistortion = 150f, () => F(m.secondaryUVAngleDistortion)));
        parts.Add("uvArea(-5)=" + TrySet(() => m.secondaryUVAreaDistortion = -5f, () => F(m.secondaryUVAreaDistortion)));
        parts.Add("uvArea(150)=" + TrySet(() => m.secondaryUVAreaDistortion = 150f, () => F(m.secondaryUVAreaDistortion)));
        parts.Add("uvHard(-5)=" + TrySet(() => m.secondaryUVHardAngle = -5f, () => F(m.secondaryUVHardAngle)));
        parts.Add("uvHard(250)=" + TrySet(() => m.secondaryUVHardAngle = 250f, () => F(m.secondaryUVHardAngle)));
        parts.Add("uvPack(-5)=" + TrySet(() => m.secondaryUVPackMargin = -5f, () => F(m.secondaryUVPackMargin)));
        parts.Add("uvPack(100)=" + TrySet(() => m.secondaryUVPackMargin = 100f, () => F(m.secondaryUVPackMargin)));
        parts.Add("uvRes(-5)=" + TrySet(() => m.secondaryUVMinLightmapResolution = -5f, () => F(m.secondaryUVMinLightmapResolution)));
        parts.Add("uvObj(-5)=" + TrySet(() => m.secondaryUVMinObjectScale = -5f, () => F(m.secondaryUVMinObjectScale)));
        m.secondaryUVAngleDistortion = origAng; m.secondaryUVAreaDistortion = origArea; m.secondaryUVHardAngle = origHard;
        m.secondaryUVPackMargin = origPack; m.secondaryUVMinLightmapResolution = origRes; m.secondaryUVMinObjectScale = origObj;

        parts.Add("expNull=" + TrySet(() => m.extraExposedTransformPaths = null, () => Arr(m.extraExposedTransformPaths)));
        parts.Add("userNull=" + TrySet(() => m.extraUserProperties = null, () => Arr(m.extraUserProperties)));
        parts.Add("motNull=" + TrySet(() => m.motionNodeName = null, () => m.motionNodeName ?? "<null>"));

        Add("model/clamping", string.Join(";", parts));

        var clampLogs = new List<string>();
        Application.LogCallback onClampLog = (cond, trace, type) => clampLogs.Add($"{type}:{cond}");
        Application.logMessageReceived += onClampLog;
        try
        {
            var origSkin = m.skinWeights;
            m.skinWeights = ModelImporterSkinWeights.Standard;
            clampLogs.Clear();
            m.maxBonesPerVertex = 8;
            m.minBoneWeight = 0.05f;
            var stdLogs = string.Join("|", clampLogs);
            m.skinWeights = ModelImporterSkinWeights.Custom;
            clampLogs.Clear();
            m.maxBonesPerVertex = 4;
            m.minBoneWeight = 0.001f;
            var custLogs = string.Join("|", clampLogs);
            m.skinWeights = origSkin;
            Add("model/clampingLogs", $"std=[{stdLogs}];custom=[{custLogs}]");
        }
        finally
        {
            Application.logMessageReceived -= onClampLog;
        }
    }

    static string FilterMetaLines(string metaPath, params string[] prefixes)
    {
        var lines = File.ReadAllLines(metaPath);
        var kept = new List<string>();
        foreach (var line in lines)
        {
            var trimmed = line.TrimStart();
            foreach (var p in prefixes)
            {
                if (trimmed.StartsWith(p, StringComparison.Ordinal))
                {
                    kept.Add(line);
                    break;
                }
            }
        }
        return string.Join("\n", kept);
    }

    static void RecordModelAvatarAndSource()
    {
        var rigAvatar = AssetDatabase.LoadAssetAtPath<Avatar>(RigPath);
        Add("model/avatar/rigLoaded", ObjDesc(rigAvatar));

        var m = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        var steps = new List<string>();
        m.animationType = ModelImporterAnimationType.Generic;
        steps.Add($"setAnimGeneric=>type={(int)m.animationType},setup={(int)m.avatarSetup}");
        m.sourceAvatar = rigAvatar;
        steps.Add($"setSrcWhileNoAvatar=>setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        m.sourceAvatar = null;
        steps.Add($"setSrcNull=>setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        m.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
        m.animationType = ModelImporterAnimationType.None;
        steps.Add($"setAnimNone=>type={(int)m.animationType},setup={(int)m.avatarSetup}");
        m.animationType = ModelImporterAnimationType.Generic;
        m.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
        m.animationType = ModelImporterAnimationType.Legacy;
        steps.Add($"setAnimLegacy=>type={(int)m.animationType},setup={(int)m.avatarSetup}");
        m.animationType = ModelImporterAnimationType.Generic;
        m.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
        steps.Add($"setSetupCreate=>type={(int)m.animationType},setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        // Additional transitions for avatarSetup / sourceAvatar / animationType
        m.sourceAvatar = rigAvatar;
        m.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
        steps.Add($"srcThenCreate=>setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        m.sourceAvatar = rigAvatar;
        m.avatarSetup = ModelImporterAvatarSetup.NoAvatar;
        steps.Add($"srcThenNoAvatar=>setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        m.sourceAvatar = rigAvatar;
        m.animationType = ModelImporterAnimationType.None;
        steps.Add($"srcThenAnimNone=>type={(int)m.animationType},setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        m.animationType = ModelImporterAnimationType.Human;
        steps.Add($"noneToHuman=>type={(int)m.animationType},setup={(int)m.avatarSetup}");
        m.animationType = ModelImporterAnimationType.None;
        m.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
        steps.Add($"noneSetCreate=>type={(int)m.animationType},setup={(int)m.avatarSetup}");
        m.animationType = ModelImporterAnimationType.Generic;
        m.avatarSetup = ModelImporterAvatarSetup.CopyFromOther;
        m.sourceAvatar = rigAvatar;
        steps.Add($"setCopy+src=>type={(int)m.animationType},setup={(int)m.avatarSetup},src={ObjDesc(m.sourceAvatar)}");
        Add("model/avatar/transitions", string.Join(";", steps));

        m.SaveAndReimport();
        Add("model/avatar/metaWithSource", FilterMetaLines(FbxPath + ".meta",
            "animationType:", "avatarSetup:", "copyAvatar:", "lastHumanDescriptionAvatarSource:"));
        var mReload = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        Add("model/avatar/reloadedWithSource",
            $"type={(int)mReload.animationType},setup={(int)mReload.avatarSetup},src={ObjDesc(mReload.sourceAvatar)}");

        mReload.sourceAvatar = null;
        mReload.avatarSetup = ModelImporterAvatarSetup.NoAvatar;
        mReload.SaveAndReimport();
        Add("model/avatar/metaCleared", FilterMetaLines(FbxPath + ".meta",
            "animationType:", "avatarSetup:", "copyAvatar:", "lastHumanDescriptionAvatarSource:"));
        var mReload2 = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        Add("model/avatar/reloadedCleared",
            $"type={(int)mReload2.animationType},setup={(int)mReload2.avatarSetup},src={ObjDesc(mReload2.sourceAvatar)}");
    }

    static void RecordModelSaveAndReimport()
    {
        var m = (ModelImporter)AssetImporter.GetAtPath(ObjPath);
        m.materialName = ModelImporterMaterialName.BasedOnModelNameAndMaterialName;
        m.materialSearch = ModelImporterMaterialSearch.Everywhere;
        m.materialLocation = ModelImporterMaterialLocation.External;
        m.importVisibility = false;
        m.useFileUnits = false;
        m.useSRGBMaterialColor = false;
        m.sortHierarchyByName = false;
        m.swapUVChannels = true;
        m.keepQuads = true;
        m.weldVertices = false;
        m.bakeAxisConversion = true;
        m.preserveHierarchy = true;
        m.strictVertexDataChecks = true;
        m.indexFormat = ModelImporterIndexFormat.UInt32;
        m.meshOptimizationFlags = MeshOptimizationFlags.PolygonOrder;
        m.skinWeights = ModelImporterSkinWeights.Custom;
        m.maxBonesPerVertex = 8;
        m.minBoneWeight = 0.05f;
        m.optimizeBones = false;
        m.importBlendShapeDeformPercent = false;
        m.secondaryUVAngleDistortion = 12f;
        m.secondaryUVAreaDistortion = 20f;
        m.secondaryUVHardAngle = 75f;
        m.secondaryUVMarginMethod = ModelImporterSecondaryUVMarginMethod.Calculate;
        m.secondaryUVPackMargin = 8f;
        m.secondaryUVMinLightmapResolution = 64f;
        m.secondaryUVMinObjectScale = 2f;
        m.normalSmoothingAngle = 45f;
        m.normalCalculationMode = ModelImporterNormalCalculationMode.AngleWeighted;
        m.normalSmoothingSource = ModelImporterNormalSmoothingSource.FromAngle;
        m.importBlendShapeNormals = ModelImporterNormals.None;
        m.importTangents = ModelImporterTangents.CalculateLegacyWithSplitTangents;
        SetInternalProp(m, "legacyComputeAllNormalsFromSmoothingGroupsWhenMeshHasBlendShapes", true);
        m.generateAnimations = ModelImporterGenerateAnimations.InRoot;
        m.bakeIK = true;
        m.resampleCurves = false;
        m.removeConstantScaleCurves = true;
        m.optimizeGameObjects = true;
        m.extraExposedTransformPaths = new[] { "Root/BoneA", "Root/BoneB" };
        m.extraUserProperties = new[] { "PropOne", "PropTwo" };
        m.animationCompression = ModelImporterAnimationCompression.Optimal;
        m.importAnimatedCustomProperties = true;
        m.importConstraints = true;
        m.animationRotationError = 0.25f;
        m.animationPositionError = 0.75f;
        m.animationScaleError = 0.125f;
        m.animationWrapMode = WrapMode.Loop;
        m.humanoidOversampling = ModelImporterHumanoidOversampling.X4;
        m.motionNodeName = "RootMotion";
        m.autoGenerateAvatarMappingIfUnspecified = false;
        Add("model/save/autoMapBeforeSave", m.autoGenerateAvatarMappingIfUnspecified.ToString());

        m.SaveAndReimport();
        Add("model/save/meta", File.ReadAllText(ObjPath + ".meta").Replace("\r\n", "\n"));
        bool wroteIfDirty = AssetDatabase.WriteImportSettingsIfDirty(ObjPath);
        string autoMapAfterDirty = FilterMetaLines(ObjPath + ".meta", "autoGenerateAvatarMappingIfUnspecified:");
        Add("model/save/writeIfDirty", $"wrote={wroteIfDirty}|meta={autoMapAfterDirty}");
        Add("model/save/reloaded", SnapshotModel((ModelImporter)AssetImporter.GetAtPath(ObjPath)));

        var m2 = (ModelImporter)AssetImporter.GetAtPath(ObjPath);
        m2.extraExposedTransformPaths = Array.Empty<string>();
        m2.extraUserProperties = Array.Empty<string>();
        m2.SaveAndReimport();
        Add("model/save/emptyArraysMeta", FilterMetaLines(ObjPath + ".meta",
            "extraExposedTransformPaths:", "extraUserProperties:"));
    }

    static void RecordModelExtractTextures()
    {
        var m = (ModelImporter)AssetImporter.GetAtPath(FbxPath);
        var objM = (ModelImporter)AssetImporter.GetAtPath(ObjPath);
        Directory.CreateDirectory("Assets/Extracted");
        AssetDatabase.Refresh();

        var results = new List<string>();
        results.Add("fbxExisting=" + TryStr(() => m.ExtractTextures("Assets/Extracted").ToString()));
        results.Add("objExisting=" + TryStr(() => objM.ExtractTextures("Assets/Extracted").ToString()));
        results.Add("missingFolder=" + TryStr(() => m.ExtractTextures("Assets/NoSuchFolder").ToString())
            + ",created=" + Directory.Exists("Assets/NoSuchFolder"));
        results.Add("empty=" + TrySet(() => m.ExtractTextures(""), () => "ok"));
        results.Add("null=" + TrySet(() => m.ExtractTextures(null), () => "ok"));
        results.Add("outside=" + TryStr(() => m.ExtractTextures("/tmp/modelaudioimporters_outside").ToString())
            + ",created=" + Directory.Exists("/tmp/modelaudioimporters_outside"));
        Add("model/extractTextures", string.Join(";", results));

        string paramEmpty = "noex", paramNull = "noex";
        try { m.ExtractTextures(""); } catch (ArgumentException ex) { paramEmpty = ex.ParamName == null ? "<null>" : $"'{ex.ParamName}'"; }
        try { m.ExtractTextures(null); } catch (ArgumentException ex) { paramNull = ex.ParamName == null ? "<null>" : $"'{ex.ParamName}'"; }
        Add("model/extractTexturesParam", $"empty={paramEmpty};null={paramNull}");
    }

    static string SampleStr(AudioImporterSampleSettings s) =>
        $"lt={(int)s.loadType},srs={(int)s.sampleRateSetting},sro={s.sampleRateOverride},cf={(int)s.compressionFormat},q={F(s.quality)},cm={s.conversionMode},pre={s.preloadAudioData}";

    static void RecordAudioOverrides()
    {
        var a = (AudioImporter)AssetImporter.GetAtPath(WavPath);
        Add("audio/defaults/defaultSample", SampleStr(a.defaultSampleSettings));

        var initContains = new List<string>();
        foreach (var p in new[] { "Default", "Standalone", "Android", "iOS", "iPhone", "WebGL", "tvOS", "Switch", "PS4", "PS5", "XboxOne", "Unknown", "NotAPlatform", "", null })
            initContains.Add($"str({p ?? "<null>"})=" + TryStr(() => a.ContainsSampleSettingsOverride(p).ToString()));
        foreach (var g in new[] { BuildTargetGroup.Unknown, BuildTargetGroup.Standalone, BuildTargetGroup.Android, BuildTargetGroup.iOS, BuildTargetGroup.WebGL })
            initContains.Add($"grp({g})=" + TryStr(() => a.ContainsSampleSettingsOverride(g).ToString()));
        initContains.Add("int(Android)=" + TryStr(() => CallInternal(a, "Internal_ContainsSampleSettingsOverride", new[] { typeof(string) }, new object[] { "Android" }).ToString()));
        Add("audio/initial/contains", string.Join(";", initContains));

        var initGet = new List<string>();
        foreach (var p in new[] { "Default", "Standalone", "Android", "iOS", "iPhone", "WebGL", "NotAPlatform", "", null })
            initGet.Add($"str({p ?? "<null>"})=" + TryStr(() => SampleStr(a.GetOverrideSampleSettings(p))));
        foreach (var g in new[] { BuildTargetGroup.Unknown, BuildTargetGroup.Standalone, BuildTargetGroup.Android, BuildTargetGroup.iOS, BuildTargetGroup.WebGL })
            initGet.Add($"grp({g})=" + TryStr(() => SampleStr(a.GetOverrideSampleSettings(g))));
        Add("audio/initial/get", string.Join(";", initGet));

        var androidSettings = new AudioImporterSampleSettings
        {
            loadType = AudioClipLoadType.Streaming,
            sampleRateSetting = AudioSampleRateSetting.OverrideSampleRate,
            sampleRateOverride = 22050,
            compressionFormat = AudioCompressionFormat.ADPCM,
            quality = 0.5f,
            conversionMode = 1,
            preloadAudioData = true,
        };
        var iosSettings = new AudioImporterSampleSettings
        {
            loadType = AudioClipLoadType.CompressedInMemory,
            sampleRateSetting = AudioSampleRateSetting.OptimizeSampleRate,
            sampleRateOverride = 48000,
            compressionFormat = AudioCompressionFormat.Vorbis,
            quality = 0.75f,
            conversionMode = 0,
            preloadAudioData = false,
        };
        var standaloneSettings = new AudioImporterSampleSettings
        {
            loadType = AudioClipLoadType.DecompressOnLoad,
            sampleRateSetting = AudioSampleRateSetting.PreserveSampleRate,
            sampleRateOverride = 44100,
            compressionFormat = AudioCompressionFormat.PCM,
            quality = 1f,
            conversionMode = 0,
            preloadAudioData = true,
        };

        var setSteps = new List<string>();
        setSteps.Add("setAndroid=" + a.SetOverrideSampleSettings("Android", androidSettings));
        setSteps.Add("hasAndroidStr=" + a.ContainsSampleSettingsOverride("Android"));
        setSteps.Add("hasAndroidGrp=" + a.ContainsSampleSettingsOverride(BuildTargetGroup.Android));
        setSteps.Add("getAndroidStr=" + SampleStr(a.GetOverrideSampleSettings("Android")));
        setSteps.Add("getAndroidGrp=" + SampleStr(a.GetOverrideSampleSettings(BuildTargetGroup.Android)));

        setSteps.Add("setiPhone=" + a.SetOverrideSampleSettings("iPhone", iosSettings));
        setSteps.Add("hasiPhone=" + a.ContainsSampleSettingsOverride("iPhone"));
        setSteps.Add("hasiOS=" + a.ContainsSampleSettingsOverride("iOS"));
        setSteps.Add("hasiOSGrp=" + a.ContainsSampleSettingsOverride(BuildTargetGroup.iOS));
        setSteps.Add("getiOS=" + SampleStr(a.GetOverrideSampleSettings("iOS")));

        setSteps.Add("setStandaloneGrp=" + a.SetOverrideSampleSettings(BuildTargetGroup.Standalone, standaloneSettings));
        setSteps.Add("hasStandaloneStr=" + a.ContainsSampleSettingsOverride("Standalone"));
        setSteps.Add("getStandaloneStr=" + SampleStr(a.GetOverrideSampleSettings("Standalone")));

        setSteps.Add("setDefault=" + TryStr(() => a.SetOverrideSampleSettings("Default", standaloneSettings).ToString()));
        setSteps.Add("setInvalid=" + TryStr(() => a.SetOverrideSampleSettings("NotAPlatform", standaloneSettings).ToString()));
        setSteps.Add("setEmpty=" + TryStr(() => a.SetOverrideSampleSettings("", standaloneSettings).ToString()));
        setSteps.Add("setNull=" + TryStr(() => a.SetOverrideSampleSettings((string)null, standaloneSettings).ToString()));
        setSteps.Add("setUnknownGrp=" + TryStr(() => a.SetOverrideSampleSettings(BuildTargetGroup.Unknown, standaloneSettings).ToString()));

        // Test WebGL with AAC vs Vorbis, and Android clamping/invalid compression format
        var webglAac = new AudioImporterSampleSettings
        {
            loadType = AudioClipLoadType.DecompressOnLoad,
            sampleRateSetting = AudioSampleRateSetting.OverrideSampleRate,
            sampleRateOverride = 44100,
            compressionFormat = AudioCompressionFormat.AAC,
            quality = 0.6f,
            conversionMode = 0,
            preloadAudioData = false,
        };
        setSteps.Add("setWebGLAac=" + a.SetOverrideSampleSettings("WebGL", webglAac));
        setSteps.Add("hasWebGL=" + a.ContainsSampleSettingsOverride("WebGL"));
        setSteps.Add("getWebGLAac=" + SampleStr(a.GetOverrideSampleSettings("WebGL")));
        var webglVorbis = webglAac; webglVorbis.compressionFormat = AudioCompressionFormat.Vorbis;
        setSteps.Add("setWebGLVorbis=" + a.SetOverrideSampleSettings("WebGL", webglVorbis));
        setSteps.Add("clearWebGL=" + a.ClearSampleSettingOverride("WebGL"));

        var clampTest = androidSettings;
        clampTest.quality = 1.5f;
        clampTest.sampleRateOverride = 12345;
        setSteps.Add("setAndroidClampHigh=" + a.SetOverrideSampleSettings("Android", clampTest));
        setSteps.Add("getAndroidClampHigh=" + SampleStr(a.GetOverrideSampleSettings("Android")));
        clampTest.quality = -0.5f;
        clampTest.sampleRateOverride = 0;
        setSteps.Add("setAndroidClampLow=" + a.SetOverrideSampleSettings("Android", clampTest));
        setSteps.Add("getAndroidClampLow=" + SampleStr(a.GetOverrideSampleSettings("Android")));
        clampTest.compressionFormat = AudioCompressionFormat.AAC;
        setSteps.Add("setAndroidAac=" + a.SetOverrideSampleSettings("Android", clampTest));
        // Restore Android settings for save test
        a.SetOverrideSampleSettings("Android", androidSettings);
        Add("audio/overrides/set", string.Join(";", setSteps));

        a.SaveAndReimport();
        Add("audio/overrides/metaAfterSet", File.ReadAllText(WavPath + ".meta").Replace("\r\n", "\n"));

        var a2 = (AudioImporter)AssetImporter.GetAtPath(WavPath);
        Add("audio/overrides/reloaded", string.Join(";", new[]
        {
            "hasAndroid=" + a2.ContainsSampleSettingsOverride("Android"),
            "getAndroid=" + SampleStr(a2.GetOverrideSampleSettings("Android")),
            "hasiOS=" + a2.ContainsSampleSettingsOverride("iOS"),
            "getiOS=" + SampleStr(a2.GetOverrideSampleSettings(BuildTargetGroup.iOS)),
            "hasStandalone=" + a2.ContainsSampleSettingsOverride(BuildTargetGroup.Standalone),
            "getStandalone=" + SampleStr(a2.GetOverrideSampleSettings("Standalone")),
            "intGetAndroid=" + SampleStr((AudioImporterSampleSettings)CallInternal(a2, "Internal_GetOverrideSampleSettings", new[] { typeof(string) }, new object[] { "Android" })),
        }));

        var clearSteps = new List<string>();
        clearSteps.Add("clearAndroid1=" + a2.ClearSampleSettingOverride("Android"));
        clearSteps.Add("clearAndroid2=" + a2.ClearSampleSettingOverride("Android"));
        clearSteps.Add("hasAndroidAfter=" + a2.ContainsSampleSettingsOverride("Android"));
        clearSteps.Add("getAndroidAfter=" + SampleStr(a2.GetOverrideSampleSettings("Android")));
        clearSteps.Add("cleariOSGrp=" + a2.ClearSampleSettingOverride(BuildTargetGroup.iOS));
        clearSteps.Add("clearStandaloneInt=" + CallInternal(a2, "Internal_ClearSampleSettingOverride", new[] { typeof(string) }, new object[] { "Standalone" }));
        clearSteps.Add("clearDefault=" + TryStr(() => a2.ClearSampleSettingOverride("Default").ToString()));
        clearSteps.Add("clearInvalid=" + TryStr(() => a2.ClearSampleSettingOverride("NotAPlatform").ToString()));
        clearSteps.Add("clearNull=" + TryStr(() => a2.ClearSampleSettingOverride((string)null).ToString()));
        clearSteps.Add("clearUnknownGrp=" + TryStr(() => a2.ClearSampleSettingOverride(BuildTargetGroup.Unknown).ToString()));
        Add("audio/overrides/clear", string.Join(";", clearSteps));

        a2.SaveAndReimport();
        Add("audio/overrides/metaAfterClear", File.ReadAllText(WavPath + ".meta").Replace("\r\n", "\n"));

        // Platform aliases, case-insensitivity, and error logging on unknown platforms
        var logs = new List<string>();
        Application.LogCallback onLog = (cond, trace, type) => logs.Add($"{type}:{cond}");
        Application.logMessageReceived += onLog;
        try
        {
            var aliasSteps = new List<string>();
            aliasSteps.Add("setLowerAndroid=" + a2.SetOverrideSampleSettings("android", androidSettings));
            aliasSteps.Add("hasLowerAndroid=" + a2.ContainsSampleSettingsOverride("android"));
            aliasSteps.Add("clearLowerAndroid=" + a2.ClearSampleSettingOverride("android"));
            aliasSteps.Add("setSwitchGrp=" + a2.SetOverrideSampleSettings(BuildTargetGroup.Switch, standaloneSettings));
            aliasSteps.Add("hasNintendoSwitch=" + a2.ContainsSampleSettingsOverride("Nintendo Switch"));
            aliasSteps.Add("hasSwitchAlias=" + a2.ContainsSampleSettingsOverride("Switch"));
            a2.SaveAndReimport();
            aliasSteps.Add("switchMetaKey=" + FilterMetaLines(WavPath + ".meta", "Nintendo Switch:", "Switch:").Trim());
            aliasSteps.Add("clearSwitch=" + a2.ClearSampleSettingOverride(BuildTargetGroup.Switch));
            a2.SaveAndReimport();

            logs.Clear();
            aliasSteps.Add("errContains=" + a2.ContainsSampleSettingsOverride("NotAPlatform"));
            aliasSteps.Add("errGet=" + SampleStr(a2.GetOverrideSampleSettings("NotAPlatform")));
            aliasSteps.Add("errSet=" + a2.SetOverrideSampleSettings("NotAPlatform", standaloneSettings));
            aliasSteps.Add("errClear=" + a2.ClearSampleSettingOverride("NotAPlatform"));
            aliasSteps.Add("errUnknownGrp=" + a2.ContainsSampleSettingsOverride(BuildTargetGroup.Unknown));
            aliasSteps.Add("logs=[" + string.Join("|", logs) + "]");
            Add("audio/overrides/platformsAndLogs", string.Join(";", aliasSteps));
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        // Per-platform default adjustments (when no override exists) and capability matrix
        var groups = new[]
        {
            BuildTargetGroup.Standalone,
            BuildTargetGroup.Android,
            BuildTargetGroup.iOS,
            BuildTargetGroup.WebGL,
            BuildTargetGroup.WSA,
            BuildTargetGroup.Switch,
            BuildTargetGroup.PS4,
            BuildTargetGroup.PS5,
            BuildTargetGroup.XboxOne,
            BuildTargetGroup.tvOS,
            BuildTargetGroup.VisionOS,
        };
        var adjList = new List<string>();
        foreach (var g in groups)
            adjList.Add($"{g}={SampleStr(a2.GetOverrideSampleSettings(g))}");
        Add("audio/overrides/defaultAdjustments", string.Join(";", adjList));

        // Vary defaultSampleSettings and inspect GetOverrideSampleSettings when no override exists
        var origDef = a2.defaultSampleSettings;
        var defCases = new (string name, AudioClipLoadType lt, AudioSampleRateSetting srs, uint sro, AudioCompressionFormat cf, float q, int cm, bool pre)[]
        {
            ("stream_opt_pcm", AudioClipLoadType.Streaming, AudioSampleRateSetting.OptimizeSampleRate, 44100, AudioCompressionFormat.PCM, 1f, 0, false),
            ("comp_pres_adpcm", AudioClipLoadType.CompressedInMemory, AudioSampleRateSetting.PreserveSampleRate, 44100, AudioCompressionFormat.ADPCM, 1f, 0, false),
            ("stream_pres_vorbis", AudioClipLoadType.Streaming, AudioSampleRateSetting.PreserveSampleRate, 44100, AudioCompressionFormat.Vorbis, 1f, 0, false),
            ("decomp_ovr_mp3", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.OverrideSampleRate, 44100, AudioCompressionFormat.MP3, 1f, 0, false),
            ("comp_opt_aac", AudioClipLoadType.CompressedInMemory, AudioSampleRateSetting.OptimizeSampleRate, 44100, AudioCompressionFormat.AAC, 1f, 0, false),
            ("decomp_pres_xma", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.PreserveSampleRate, 44100, AudioCompressionFormat.XMA, 1f, 0, false),
            ("decomp_pres_atrac9", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.PreserveSampleRate, 44100, AudioCompressionFormat.ATRAC9, 1f, 0, false),
            ("pres_22050_vorbis", AudioClipLoadType.Streaming, AudioSampleRateSetting.PreserveSampleRate, 22050, AudioCompressionFormat.Vorbis, 0.35f, 1, true),
            ("ovr_22050_vorbis", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.OverrideSampleRate, 22050, AudioCompressionFormat.Vorbis, 0.35f, 1, true),
            ("ovr_22050_xma", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.OverrideSampleRate, 22050, AudioCompressionFormat.XMA, 0.5f, 0, true),
            ("ovr_96000_xma", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.OverrideSampleRate, 96000, AudioCompressionFormat.XMA, 0.5f, 0, true),
            ("opt_22050_xma", AudioClipLoadType.DecompressOnLoad, AudioSampleRateSetting.OptimizeSampleRate, 22050, AudioCompressionFormat.XMA, 0.5f, 0, false),
        };
        var transRows = new List<string>();
        foreach (var c in defCases)
        {
            var d = origDef;
            d.loadType = c.lt;
            d.sampleRateSetting = c.srs;
            d.sampleRateOverride = c.sro;
            d.compressionFormat = c.cf;
            d.quality = c.q;
            d.conversionMode = c.cm;
            d.preloadAudioData = c.pre;
            a2.defaultSampleSettings = d;
            var perGrp = new List<string>();
            foreach (var g in groups)
                perGrp.Add($"{g}:{SampleStr(a2.GetOverrideSampleSettings(g))}");
            transRows.Add($"{c.name}=[{string.Join("|", perGrp)}]");
        }
        a2.defaultSampleSettings = origDef;
        // Explicit override validation for WebGL / XboxOne sampleRateSetting & sampleRateOverride
        var expChecks = new List<string>();
        foreach (var (lbl, grp, srs, sro, cf) in new[]
        {
            ("webgl_pres_44100_aac", BuildTargetGroup.WebGL, AudioSampleRateSetting.PreserveSampleRate, 44100u, AudioCompressionFormat.AAC),
            ("webgl_opt_44100_aac", BuildTargetGroup.WebGL, AudioSampleRateSetting.OptimizeSampleRate, 44100u, AudioCompressionFormat.AAC),
            ("webgl_ovr_22050_aac", BuildTargetGroup.WebGL, AudioSampleRateSetting.OverrideSampleRate, 22050u, AudioCompressionFormat.AAC),
            ("webgl_ovr_44100_vorbis", BuildTargetGroup.WebGL, AudioSampleRateSetting.OverrideSampleRate, 44100u, AudioCompressionFormat.Vorbis),
            ("webgl_pres_22050_vorbis", BuildTargetGroup.WebGL, AudioSampleRateSetting.PreserveSampleRate, 22050u, AudioCompressionFormat.Vorbis),
            ("xbox_pres_44100_xma", BuildTargetGroup.XboxOne, AudioSampleRateSetting.PreserveSampleRate, 44100u, AudioCompressionFormat.XMA),
            ("xbox_ovr_22050_xma", BuildTargetGroup.XboxOne, AudioSampleRateSetting.OverrideSampleRate, 22050u, AudioCompressionFormat.XMA),
            ("xbox_ovr_48000_xma", BuildTargetGroup.XboxOne, AudioSampleRateSetting.OverrideSampleRate, 48000u, AudioCompressionFormat.XMA),
        })
        {
            var s = new AudioImporterSampleSettings
            {
                loadType = AudioClipLoadType.Streaming,
                sampleRateSetting = srs,
                sampleRateOverride = sro,
                compressionFormat = cf,
                quality = 0.4f,
                conversionMode = 0,
                preloadAudioData = true,
            };
            bool ok = a2.SetOverrideSampleSettings(grp, s);
            var got = SampleStr(a2.GetOverrideSampleSettings(grp));
            a2.ClearSampleSettingOverride(grp);
            expChecks.Add($"{lbl}=set:{ok},get:{got}");
        }
        transRows.Add($"explicitChecks=[{string.Join("|", expChecks)}]");
        Add("audio/overrides/translatedDefaults", string.Join(";", transRows));

        var formats = new[]
        {
            AudioCompressionFormat.PCM,
            AudioCompressionFormat.Vorbis,
            AudioCompressionFormat.ADPCM,
            AudioCompressionFormat.MP3,
            AudioCompressionFormat.VAG,
            AudioCompressionFormat.HEVAG,
            AudioCompressionFormat.XMA,
            AudioCompressionFormat.AAC,
            AudioCompressionFormat.GCADPCM,
            AudioCompressionFormat.ATRAC9,
        };
        var loadTypes = new[]
        {
            AudioClipLoadType.DecompressOnLoad,
            AudioClipLoadType.CompressedInMemory,
            AudioClipLoadType.Streaming,
        };
        var matrixRows = new List<string>();
        foreach (var g in groups)
        {
            var ltParts = new List<string>();
            foreach (var lt in loadTypes)
            {
                var okFmts = new List<int>();
                foreach (var fmt in formats)
                {
                    var cand = new AudioImporterSampleSettings
                    {
                        loadType = lt,
                        sampleRateSetting = AudioSampleRateSetting.OverrideSampleRate,
                        sampleRateOverride = 44100,
                        compressionFormat = fmt,
                        quality = 0.5f,
                        conversionMode = 0,
                        preloadAudioData = false,
                    };
                    if (a2.SetOverrideSampleSettings(g, cand))
                    {
                        okFmts.Add((int)fmt);
                        a2.ClearSampleSettingOverride(g);
                    }
                }
                ltParts.Add($"{(int)lt}:[{string.Join(",", okFmts)}]");
            }
            matrixRows.Add($"{g}={string.Join("/", ltParts)}");
        }
        Add("audio/overrides/capabilityMatrix", string.Join(";", matrixRows));
    }
}
