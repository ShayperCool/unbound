using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using Unity.Collections;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.U2D;
using Object = UnityEngine.Object;

[InitializeOnLoad]
public static class SpriteDeformNormalsProbe
{
    const string Variable = "SPRITE_DEFORM_NORMALS_OUT";
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly HashSet<string> s_Keys = new HashSet<string>();
    static readonly List<string> s_Logs = new List<string>();
    static IEnumerator<object> s_Steps;

    static SpriteDeformNormalsProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state != PlayModeStateChange.EnteredPlayMode) return;
            Application.logMessageReceived += (message, stack, type) =>
            {
                if (type != LogType.Log) s_Logs.Add(type + ": " + message.Split('\n')[0]);
            };
            EditorApplication.delayCall += () =>
            {
                s_Steps = Steps();
                EditorApplication.update += Tick;
            };
        };
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Main.unity");
        EditorApplication.EnterPlaymode();
    }

    static void Tick()
    {
        bool more;
        try { more = s_Steps.MoveNext(); }
        catch (Exception e) { Put("run.threw", e.GetType().FullName + ": " + e.Message.Split('\n')[0]); more = false; }
        if (more) return;
        EditorApplication.update -= Tick;
        Put("logs", string.Join(" | ", s_Logs));
        Put("complete", true);
        File.WriteAllText(Path.Combine(Environment.GetEnvironmentVariable(Variable), "values.jsonl"), s_Out.ToString());
        EditorApplication.Exit(0);
    }

    static Texture2D MakeColorTex(string name, int w, int h, Color32 color, bool linear)
    {
        var tex = new Texture2D(w, h, TextureFormat.RGBA32, false, linear) { name = name };
        var px = new Color32[w * h];
        for (int i = 0; i < px.Length; i++) px[i] = color;
        tex.SetPixels32(px);
        tex.Apply(false, false);
        return tex;
    }

    static Sprite MakeNormalMappedSprite(string name, Texture2D normalMap, NativeArray<Color32> whiteBuf)
    {
        var settings = new TextureGenerationSettings(TextureImporterType.Sprite);
        settings.assetPath = "Assets/Generated/" + name + ".png";
        settings.enablePostProcessor = false;
        settings.sourceTextureInformation = new SourceTextureInformation { width = 16, height = 16, containsAlpha = true, hdr = false };
        settings.textureImporterSettings.spriteMode = (int)SpriteImportMode.Single;
        settings.textureImporterSettings.spritePixelsToUnits = 16f;
        settings.textureImporterSettings.spriteMeshType = SpriteMeshType.FullRect;
        settings.textureImporterSettings.sRGBTexture = true;
        settings.textureImporterSettings.mipmapEnabled = false;
        settings.textureImporterSettings.readable = true;
        settings.textureImporterSettings.filterMode = FilterMode.Point;
        settings.platformSettings.format = TextureImporterFormat.RGBA32;
        settings.platformSettings.textureCompression = TextureImporterCompression.Uncompressed;
        settings.spriteImportData = new[] { new SpriteImportData { name = name, rect = new Rect(0, 0, 16, 16), pivot = new Vector2(0.5f, 0.5f) } };
        settings.secondarySpriteTextures = new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = normalMap } };
        var gen = TextureGenerator.GenerateTexture(settings, whiteBuf);
        gen.texture.Apply(false, false);
        return gen.sprites[0];
    }

    static MethodInfo FindSetDeformableBuffer(Type arrayElemType)
    {
        var arrType = typeof(NativeArray<>).MakeGenericType(arrayElemType);
        foreach (var m in typeof(SpriteRendererDataAccessExtensions).GetMethods(BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public))
        {
            if (m.Name != "SetDeformableBuffer") continue;
            var ps = m.GetParameters();
            if (ps.Length == 2 && ps[0].ParameterType == typeof(SpriteRenderer) && ps[1].ParameterType == arrType)
                return m;
        }
        throw new MissingMethodException("SpriteRendererDataAccessExtensions.SetDeformableBuffer(" + arrType.Name + ")");
    }

    static void WriteFloat(NativeArray<byte> buf, int offset, float value)
    {
        var bytes = BitConverter.GetBytes(value);
        for (int b = 0; b < 4; b++) buf[offset + b] = bytes[b];
    }

    static NativeArray<byte> BuildDeformBuffer(Sprite sprite, Vector3? normal, Vector4? tangent)
    {
        var srcPos = sprite.GetVertexAttribute<Vector3>(VertexAttribute.Position);
        int count = srcPos.Length;
        bool hasNormal = sprite.HasVertexAttribute(VertexAttribute.Normal);
        bool hasTangent = sprite.HasVertexAttribute(VertexAttribute.Tangent);
        int stride = 12 + (hasNormal ? 12 : 0) + (hasTangent ? 16 : 0);
        int tanOffset = hasNormal ? 24 : 12;
        var buf = new NativeArray<byte>(count * stride, Allocator.Persistent);
        for (int i = 0; i < count; i++)
        {
            int o = i * stride;
            var p = srcPos[i];
            WriteFloat(buf, o + 0, p.x);
            WriteFloat(buf, o + 4, p.y);
            WriteFloat(buf, o + 8, p.z);
            if (hasNormal)
            {
                var n = normal.Value;
                WriteFloat(buf, o + 12, n.x);
                WriteFloat(buf, o + 16, n.y);
                WriteFloat(buf, o + 20, n.z);
            }
            if (hasTangent)
            {
                var t = tangent.Value;
                WriteFloat(buf, o + tanOffset + 0, t.x);
                WriteFloat(buf, o + tanOffset + 4, t.y);
                WriteFloat(buf, o + tanOffset + 8, t.z);
                WriteFloat(buf, o + tanOffset + 12, t.w);
            }
        }
        return buf;
    }

    static IEnumerator<object> Steps()
    {
        var setDeformVec3 = FindSetDeformableBuffer(typeof(Vector3));
        var setDeformByte = FindSetDeformableBuffer(typeof(byte));

        // Both RGB and AG (DXT5nm) normal unpacking read the same tangent-space normal when A == R.
        // NormalUp: strongly tilted toward +Y (0, +0.88, +0.47).
        // NormalDiag: tilted toward (+X, +Y).
        var normalUp = MakeColorTex("NormalUp", 16, 16, new Color32(128, 240, 200, 128), linear: true);
        var normalDiag = MakeColorTex("NormalDiag", 16, 16, new Color32(235, 225, 165, 235), linear: true);
        var whiteBuf = new NativeArray<Color32>(16 * 16, Allocator.Persistent);
        for (int i = 0; i < whiteBuf.Length; i++) whiteBuf[i] = new Color32(255, 255, 255, 255);

        var made = new List<GameObject>();
        var createdSprites = new List<Sprite>();
        var buffersToDispose = new List<IDisposable>();
        GameObject Make(string n) { var g = new GameObject(n); made.Add(g); return g; }

        var global = Make("Global").AddComponent<Light2D>();
        global.lightType = Light2D.LightType.Global;
        global.intensity = 0.1f;

        var pt = Make("Point").AddComponent<Light2D>();
        pt.lightType = Light2D.LightType.Point;
        pt.intensity = 1.5f;
        pt.pointLightOuterRadius = 6f;
        pt.pointLightInnerRadius = 0f;
        pt.color = new Color(1f, 0.9f, 0.7f, 1f);
        var flags = BindingFlags.Instance | BindingFlags.NonPublic;
        typeof(Light2D).GetField("m_NormalMapQuality", flags).SetValue(pt, Light2D.NormalMapQuality.Accurate);
        typeof(Light2D).GetField("m_NormalMapDistance", flags).SetValue(pt, 0.5f);

        var cam = Make("Cam").AddComponent<Camera>();
        cam.orthographic = true;
        cam.orthographicSize = 1.5f;
        cam.transform.position = new Vector3(0f, 0f, -10f);
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        var rt = new RenderTexture(32, 32, 24, RenderTextureFormat.ARGB32);
        cam.targetTexture = rt;
        var read = new Texture2D(32, 32, TextureFormat.RGBA32, false);

        var sr = Make("Target").AddComponent<SpriteRenderer>();
        sr.transform.position = Vector3.zero;
        sr.transform.localScale = new Vector3(2f, 2f, 1f);

        var dirs = new (string name, Vector3 pos)[]
        {
            ("posY", new Vector3(0f, 2f, 0f)),
            ("negY", new Vector3(0f, -2f, 0f)),
            ("posX", new Vector3(2f, 0f, 0f)),
            ("negX", new Vector3(-2f, 0f, 0f)),
        };

        IEnumerable<object> Sample4(string prefix)
        {
            foreach (var d in dirs)
            {
                pt.transform.position = d.pos;
                yield return null;
                yield return null;
                RenderTexture.active = rt;
                read.ReadPixels(new Rect(0, 0, 32, 32), 0, 0);
                read.Apply();
                RenderTexture.active = null;
                Color32 c = read.GetPixel(16, 16);
                Put(prefix + "." + d.name, new int[] { c.r, c.g, c.b });
            }
        }

        // 1. Undeformed default sprite (baseline control).
        var spDefault = MakeNormalMappedSprite("SpDefault", normalUp, whiteBuf);
        createdSprites.Add(spDefault);
        sr.flipX = false;
        sr.flipY = false;
        sr.sprite = spDefault;
        foreach (var step in Sample4("undeformed.default")) yield return step;

        // 2. Undeformed sprite with custom VertexAttribute.Tangent rotated 90 degrees CCW.
        var spCustomTan = MakeNormalMappedSprite("SpCustomTan", normalUp, whiteBuf);
        createdSprites.Add(spCustomTan);
        var tanArr = new NativeArray<Vector4>(spCustomTan.GetVertexCount(), Allocator.Temp);
        try
        {
            for (int i = 0; i < tanArr.Length; i++) tanArr[i] = new Vector4(0f, 1f, 0f, -1f);
            spCustomTan.SetVertexAttribute(VertexAttribute.Tangent, tanArr);
        }
        finally { tanArr.Dispose(); }
        sr.sprite = spCustomTan;
        foreach (var step in Sample4("undeformed.custom_tangent_rot90")) yield return step;

        // 3. Undeformed sprite with custom VertexAttribute.Normal tilted toward +X.
        var spCustomNorm = MakeNormalMappedSprite("SpCustomNorm", normalUp, whiteBuf);
        createdSprites.Add(spCustomNorm);
        var normArr = new NativeArray<Vector3>(spCustomNorm.GetVertexCount(), Allocator.Temp);
        try
        {
            var tilted = new Vector3(0.70710677f, 0f, -0.70710677f);
            for (int i = 0; i < normArr.Length; i++) normArr[i] = tilted;
            spCustomNorm.SetVertexAttribute(VertexAttribute.Normal, normArr);
        }
        finally { normArr.Dispose(); }
        sr.sprite = spCustomNorm;
        foreach (var step in Sample4("undeformed.custom_normal_tilt")) yield return step;

        // 4. Deformed position-only sprite (12-byte stride, no Normal or Tangent attribute).
        var spDefPos = MakeNormalMappedSprite("SpDefPos", normalUp, whiteBuf);
        createdSprites.Add(spDefPos);
        sr.sprite = spDefPos;
        var posOnlyBuf = new NativeArray<Vector3>(spDefPos.GetVertexCount(), Allocator.Persistent);
        buffersToDispose.Add(posOnlyBuf);
        var srcP = spDefPos.GetVertexAttribute<Vector3>(VertexAttribute.Position);
        for (int i = 0; i < srcP.Length; i++) posOnlyBuf[i] = srcP[i];
        setDeformVec3.Invoke(null, new object[] { sr, posOnlyBuf });
        foreach (var step in Sample4("deformed.pos_only")) yield return step;
        sr.DeactivateDeformableBuffer();

        // 5. Deformed position+tangent sprite (28-byte stride, matching 2D Animation SpriteSkin):
        //    identity tangent (1,0,0,-1), then 90 deg CCW (0,1,0,-1), then 180 deg (-1,0,0,-1).
        var spDefTan = MakeNormalMappedSprite("SpDefTan", normalUp, whiteBuf);
        createdSprites.Add(spDefTan);
        var tanInit = new NativeArray<Vector4>(spDefTan.GetVertexCount(), Allocator.Temp);
        try
        {
            for (int i = 0; i < tanInit.Length; i++) tanInit[i] = new Vector4(1f, 0f, 0f, -1f);
            spDefTan.SetVertexAttribute(VertexAttribute.Tangent, tanInit);
        }
        finally { tanInit.Dispose(); }
        sr.sprite = spDefTan;

        var bufTanId = BuildDeformBuffer(spDefTan, null, new Vector4(1f, 0f, 0f, -1f));
        buffersToDispose.Add(bufTanId);
        setDeformByte.Invoke(null, new object[] { sr, bufTanId });
        foreach (var step in Sample4("deformed.pos_tan_identity")) yield return step;

        var bufTan90 = BuildDeformBuffer(spDefTan, null, new Vector4(0f, 1f, 0f, -1f));
        buffersToDispose.Add(bufTan90);
        setDeformByte.Invoke(null, new object[] { sr, bufTan90 });
        foreach (var step in Sample4("deformed.pos_tan_rot90")) yield return step;

        var bufTan180 = BuildDeformBuffer(spDefTan, null, new Vector4(-1f, 0f, 0f, -1f));
        buffersToDispose.Add(bufTan180);
        setDeformByte.Invoke(null, new object[] { sr, bufTan180 });
        foreach (var step in Sample4("deformed.pos_tan_rot180")) yield return step;
        sr.DeactivateDeformableBuffer();

        // 6. Deformed position+normal+tangent sprite (40-byte stride).
        var spDefNormTan = MakeNormalMappedSprite("SpDefNormTan", normalUp, whiteBuf);
        createdSprites.Add(spDefNormTan);
        var nInit = new NativeArray<Vector3>(spDefNormTan.GetVertexCount(), Allocator.Temp);
        var tInit = new NativeArray<Vector4>(spDefNormTan.GetVertexCount(), Allocator.Temp);
        try
        {
            for (int i = 0; i < nInit.Length; i++) { nInit[i] = new Vector3(0f, 0f, -1f); tInit[i] = new Vector4(1f, 0f, 0f, -1f); }
            spDefNormTan.SetVertexAttribute(VertexAttribute.Normal, nInit);
            spDefNormTan.SetVertexAttribute(VertexAttribute.Tangent, tInit);
        }
        finally { nInit.Dispose(); tInit.Dispose(); }
        sr.sprite = spDefNormTan;
        var bufNormTan = BuildDeformBuffer(spDefNormTan, new Vector3(0.70710677f, 0f, -0.70710677f), new Vector4(0f, 1f, 0f, -1f));
        buffersToDispose.Add(bufNormTan);
        setDeformByte.Invoke(null, new object[] { sr, bufNormTan });
        foreach (var step in Sample4("deformed.pos_norm_tan")) yield return step;
        sr.DeactivateDeformableBuffer();

        // 7. Deformed position+tangent sprite with flipX = true and diagonal (+X, +Y) normal map.
        var spDefFlip = MakeNormalMappedSprite("SpDefFlip", normalDiag, whiteBuf);
        createdSprites.Add(spDefFlip);
        var tFlipInit = new NativeArray<Vector4>(spDefFlip.GetVertexCount(), Allocator.Temp);
        try
        {
            for (int i = 0; i < tFlipInit.Length; i++) tFlipInit[i] = new Vector4(1f, 0f, 0f, -1f);
            spDefFlip.SetVertexAttribute(VertexAttribute.Tangent, tFlipInit);
        }
        finally { tFlipInit.Dispose(); }
        sr.sprite = spDefFlip;
        sr.flipX = true;
        var bufFlip = BuildDeformBuffer(spDefFlip, null, new Vector4(1f, 0f, 0f, -1f));
        buffersToDispose.Add(bufFlip);
        setDeformByte.Invoke(null, new object[] { sr, bufFlip });
        foreach (var step in Sample4("deformed.pos_tan_flipX")) yield return step;
        sr.DeactivateDeformableBuffer();
        sr.flipX = false;

        foreach (var d in buffersToDispose) d.Dispose();
        whiteBuf.Dispose();
        Object.DestroyImmediate(read);
        cam.targetTexture = null;
        rt.Release();
        Object.DestroyImmediate(rt);
        foreach (var s in createdSprites) Object.DestroyImmediate(s);
        Object.DestroyImmediate(normalUp);
        Object.DestroyImmediate(normalDiag);
        foreach (var g in made) Object.DestroyImmediate(g);
    }

    static void Put(string key, object value)
    {
        if (!s_Keys.Add(key)) key = key + "#" + s_Keys.Count;
        string json = value switch
        {
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            int[] a => "[" + string.Join(",", Array.ConvertAll(a, x => x.ToString(CultureInfo.InvariantCulture))) + "]",
            _ => "\"" + Escape(value.ToString()) + "\"",
        };
        s_Out.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":").Append(json).Append("}\n");
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n");
}
