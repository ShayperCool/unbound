using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Profiling;
using UnityEngine.Rendering;
using UnityEngine.U2D;
using Object = UnityEngine.Object;
#if UNITY_EDITOR
using UnityEditor;
#endif

public sealed class ProfilerMemoryRestProbe : MonoBehaviour
{
    [Serializable] sealed class Row { public string k, v; }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        if (!string.IsNullOrEmpty(Environment.GetEnvironmentVariable("PROFILER_MEMORY_REST_OUT")))
            new GameObject("ProfilerMemoryRestProbe").AddComponent<ProfilerMemoryRestProbe>();
    }

    IEnumerator Start()
    {
        yield return null;
        string output = Environment.GetEnvironmentVariable("PROFILER_MEMORY_REST_OUT");
        var rows = new List<string>();
        void Put(string key, object value) =>
            rows.Add(JsonUtility.ToJson(new Row { k = key, v = Convert.ToString(value, CultureInfo.InvariantCulture) }));

        Put("unity", Application.unityVersion);
        Put("device", SystemInfo.graphicsDeviceType.ToString());

        try
        {
            MeasureSprites(Put);
            MeasureMaterials(Put);
            rows.Add("{\"k\":\"complete\",\"v\":true}");
            File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            File.WriteAllText(Path.Combine(output, "error.txt"), ex.ToString());
#if UNITY_EDITOR
            EditorApplication.Exit(1);
#else
            Application.Quit(1);
#endif
            yield break;
        }
        yield return null;
        yield return null;
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit(0);
#endif
    }

    static void MeasureSprites(Action<string, object> put)
    {
        void Size(string key, Sprite sprite) => put(key, Profiler.GetRuntimeMemorySizeLong(sprite));

        var cam = new GameObject("SpriteRestCamera").AddComponent<Camera>();
        cam.enabled = false;
        cam.orthographic = true;
        cam.orthographicSize = 3f;
        cam.transform.position = new Vector3(0f, 0f, -10f);
        cam.cullingMask = 1 << 12;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        var target = new RenderTexture(32, 32, 0, RenderTextureFormat.ARGB32);
        cam.targetTexture = target;
        var sr = new GameObject("SpriteRestRenderer").AddComponent<SpriteRenderer>();
        sr.gameObject.layer = 12;

        // 1. Script-created sprites with generated fallback physics shapes (solid 1-shape, diamond 1-shape, 2-box 2-shape).
        var solidTex = new Texture2D(64, 64, TextureFormat.RGBA32, false);
        var solidPx = new Color32[64 * 64];
        Array.Fill(solidPx, new Color32(255, 255, 255, 255));
        solidTex.SetPixels32(solidPx);
        solidTex.Apply();

        var diamondTex = new Texture2D(64, 64, TextureFormat.RGBA32, false);
        var diamondPx = new Color32[64 * 64];
        for (int y = 0; y < 64; y++)
            for (int x = 0; x < 64; x++)
                if (Math.Abs(x - 31.5f) + Math.Abs(y - 31.5f) <= 24f)
                    diamondPx[y * 64 + x] = new Color32(255, 128, 0, 255);
        diamondTex.SetPixels32(diamondPx);
        diamondTex.Apply();

        var twoBoxTex = new Texture2D(64, 64, TextureFormat.RGBA32, false);
        var twoBoxPx = new Color32[64 * 64];
        for (int y = 0; y < 64; y++)
            for (int x = 0; x < 64; x++)
                if ((x >= 4 && x < 24 && y >= 4 && y < 24) || (x >= 36 && x < 56 && y >= 36 && y < 56))
                    twoBoxPx[y * 64 + x] = new Color32(255, 255, 255, 255);
        twoBoxTex.SetPixels32(twoBoxPx);
        twoBoxTex.Apply();

        var otherTex = new Texture2D(8, 8, TextureFormat.RGBA32, false);

        var spSolidFall = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, true);
        Size("sprite.fallback.solidFull", spSolidFall);
        var spDiamondFallFull = Sprite.Create(diamondTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, true);
        Size("sprite.fallback.diamondFull", spDiamondFallFull);
        var spDiamondFallTight = Sprite.Create(diamondTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.Tight, Vector4.zero, true);
        Size("sprite.fallback.diamondTight", spDiamondFallTight);
        var spTwoBoxFall = Sprite.Create(twoBoxTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, true);
        Size("sprite.fallback.twoBoxFull", spTwoBoxFall);
        var spTwoBoxClone = Object.Instantiate(spTwoBoxFall);
        Size("sprite.fallback.twoBoxAfterClone", spTwoBoxFall);
        Size("sprite.fallback.twoBoxClone", spTwoBoxClone);

        // OverridePhysicsShape grows the outer shape vector capacity and retains it when cleared.
        var spOvPhys = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false);
        Size("sprite.overridePhysics.before", spOvPhys);
        spOvPhys.OverridePhysicsShape(new List<Vector2[]> {
            new[] { new Vector2(0, 0), new Vector2(32, 0), new Vector2(32, 32) },
            new[] { new Vector2(0, 0), new Vector2(64, 0), new Vector2(64, 64), new Vector2(0, 64) },
        });
        Size("sprite.overridePhysics.afterSet", spOvPhys);
        spOvPhys.OverridePhysicsShape(new List<Vector2[]>());
        Size("sprite.overridePhysics.afterClear", spOvPhys);

        // 2. Secondary textures on Sprite.Create (0, 1 short, 1 long, 2, 3, combined with fallback & tight).
        var spSec0 = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false, Array.Empty<SecondarySpriteTexture>());
        Size("sprite.secondary.empty", spSec0);
        var spSec1 = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false,
            new[] { new SecondarySpriteTexture { name = "_NormalMap", texture = otherTex } });
        Size("sprite.secondary.oneShort", spSec1);
        var spSec1Long = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false,
            new[] { new SecondarySpriteTexture { name = "_VeryLongSecondaryTextureNameExceeding31Bytes", texture = otherTex } });
        Size("sprite.secondary.oneLong", spSec1Long);
        var spSec2 = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false,
            new[] {
                new SecondarySpriteTexture { name = "_A", texture = otherTex },
                new SecondarySpriteTexture { name = "_B", texture = diamondTex },
            });
        Size("sprite.secondary.two", spSec2);
        var spSec2Clone = Object.Instantiate(spSec2);
        Size("sprite.secondary.twoAfterClone", spSec2);
        Size("sprite.secondary.twoClone", spSec2Clone);
        var spSec3 = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false,
            new[] {
                new SecondarySpriteTexture { name = "_A", texture = otherTex },
                new SecondarySpriteTexture { name = "_B", texture = diamondTex },
                new SecondarySpriteTexture { name = "_C", texture = twoBoxTex },
            });
        Size("sprite.secondary.three", spSec3);

        var spCombined = Sprite.Create(twoBoxTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.Tight, Vector4.zero, true,
            new[] {
                new SecondarySpriteTexture { name = "_NormalMap", texture = otherTex },
                new SecondarySpriteTexture { name = "_MaskMap", texture = solidTex },
            });
        Size("sprite.combined.created", spCombined);
        sr.sprite = spCombined;
        cam.Render();
        Size("sprite.combined.drawn", spCombined);
        sr.sprite = null;

        // 3. Low-level SpriteDataAccessExtensions writes (vertex count, channels, indices, bind poses, bones, draw, clone, OverrideGeometry).
        var spDa = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false);
        Size("sprite.da.init", spDa);
        spDa.SetVertexCount(5);
        Size("sprite.da.vc5", spDa);
        using (var pos = new NativeArray<Vector3>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.Position, pos);
        Size("sprite.da.pos5", spDa);
        using (var uv = new NativeArray<Vector2>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.TexCoord0, uv);
        Size("sprite.da.uv0_5", spDa);
        using (var norm = new NativeArray<Vector3>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.Normal, norm);
        Size("sprite.da.norm5", spDa);
        using (var tan = new NativeArray<Vector4>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.Tangent, tan);
        Size("sprite.da.tan5", spDa);
        using (var col = new NativeArray<Color32>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.Color, col);
        Size("sprite.da.col5", spDa);
        using (var uv1 = new NativeArray<Vector2>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.TexCoord1, uv1);
        Size("sprite.da.uv1_5", spDa);
        using (var bw = new NativeArray<BoneWeight>(5, Allocator.Temp)) spDa.SetVertexAttribute(VertexAttribute.BlendWeight, bw);
        Size("sprite.da.bw5", spDa);
        using (var idx = new NativeArray<ushort>(9, Allocator.Temp)) spDa.SetIndices(idx);
        Size("sprite.da.idx9", spDa);
        using (var idxSmall = new NativeArray<ushort>(3, Allocator.Temp)) spDa.SetIndices(idxSmall);
        Size("sprite.da.idx3Shrink", spDa);
        using (var bp2 = new NativeArray<Matrix4x4>(2, Allocator.Temp)) spDa.SetBindPoses(bp2);
        Size("sprite.da.bp2", spDa);
        using (var bp1 = new NativeArray<Matrix4x4>(1, Allocator.Temp)) spDa.SetBindPoses(bp1);
        Size("sprite.da.bp1Shrink", spDa);
        spDa.SetBones(new[] {
            new SpriteBone { name = "b0", guid = "g0", parentId = -1, rotation = Quaternion.identity },
            new SpriteBone { name = "bone_with_a_very_long_name_exceeding_31_bytes_1234", guid = "g1", parentId = 0, rotation = Quaternion.identity },
        });
        Size("sprite.da.bones2", spDa);
        spDa.SetBones(new[] { new SpriteBone { name = "b0", guid = "g0", parentId = -1, rotation = Quaternion.identity } });
        Size("sprite.da.bones1Shrink", spDa);
        spDa.SetBones(Array.Empty<SpriteBone>());
        Size("sprite.da.bones0Shrink", spDa);

        sr.sprite = spDa;
        cam.Render();
        Size("sprite.da.drawn", spDa);
        spDa.SetVertexCount(0);
        Size("sprite.da.vc0", spDa);
        cam.Render();
        Size("sprite.da.vc0Drawn", spDa);
        sr.sprite = null;

        var spDaCloneSrc = Sprite.Create(solidTex, new Rect(0, 0, 64, 64), Vector2.one * 0.5f, 100f, 0, SpriteMeshType.FullRect, Vector4.zero, false);
        spDaCloneSrc.SetVertexCount(6);
        using (var tan = new NativeArray<Vector4>(6, Allocator.Temp)) spDaCloneSrc.SetVertexAttribute(VertexAttribute.Tangent, tan);
        using (var bp = new NativeArray<Matrix4x4>(3, Allocator.Temp)) spDaCloneSrc.SetBindPoses(bp);
        Size("sprite.da.cloneSrcBefore", spDaCloneSrc);
        var spDaClone = Object.Instantiate(spDaCloneSrc);
        Size("sprite.da.cloneSrcAfter", spDaCloneSrc);
        Size("sprite.da.clone", spDaClone);

        // OverrideGeometry resets extra vertex channels while keeping reserved index and bind-pose slots.
        spDaCloneSrc.OverrideGeometry(
            new[] { new Vector2(0, 0), new Vector2(0, 64), new Vector2(64, 64) },
            new ushort[] { 0, 1, 2 });
        Size("sprite.da.afterOverrideGeo", spDaCloneSrc);

        // 4. Imported Sprite assets (Single FullRect, Single Tight + fallback, Single Tight + fallback + secondary textures, Multiple mode).
#if UNITY_EDITOR
        var impSolid = AssetDatabase.LoadAssetAtPath<Sprite>("Assets/Sprites/solid.png");
        Size("sprite.imp.solid", impSolid);
        sr.sprite = impSolid;
        cam.Render();
        Size("sprite.imp.solidDrawn", impSolid);
        sr.sprite = null;
        var impSolidClone = Object.Instantiate(impSolid);
        Size("sprite.imp.solidAfterClone", impSolid);
        Size("sprite.imp.solidClone", impSolidClone);

        var impDiamond = AssetDatabase.LoadAssetAtPath<Sprite>("Assets/Sprites/diamond.png");
        Size("sprite.imp.diamondTightFall", impDiamond);
        var impDiamondClone = Object.Instantiate(impDiamond);
        Size("sprite.imp.diamondClone", impDiamondClone);

        var impDiamondSec = AssetDatabase.LoadAssetAtPath<Sprite>("Assets/Sprites/diamond_sec.png");
        Size("sprite.imp.diamondSec", impDiamondSec);
        var impDiamondSecClone = Object.Instantiate(impDiamondSec);
        Size("sprite.imp.diamondSecClone", impDiamondSecClone);

        var multiObjs = AssetDatabase.LoadAllAssetsAtPath("Assets/Sprites/multi.png");
        var multiSprites = new List<Sprite>();
        foreach (var o in multiObjs)
            if (o is Sprite ms) multiSprites.Add(ms);
        multiSprites.Sort((a, b) => string.CompareOrdinal(a.name, b.name));
        for (int i = 0; i < multiSprites.Count; i++)
            Size($"sprite.imp.multi.{i}", multiSprites[i]);

        Object.DestroyImmediate(impSolidClone);
        Object.DestroyImmediate(impDiamondClone);
        Object.DestroyImmediate(impDiamondSecClone);
#endif

        Object.DestroyImmediate(sr.gameObject);
        Object.DestroyImmediate(cam.gameObject);
        Object.DestroyImmediate(target);
        Object.DestroyImmediate(spDaClone);
        Object.DestroyImmediate(spDaCloneSrc);
        Object.DestroyImmediate(spDa);
        Object.DestroyImmediate(spCombined);
        Object.DestroyImmediate(spSec3);
        Object.DestroyImmediate(spSec2Clone);
        Object.DestroyImmediate(spSec2);
        Object.DestroyImmediate(spSec1Long);
        Object.DestroyImmediate(spSec1);
        Object.DestroyImmediate(spSec0);
        Object.DestroyImmediate(spOvPhys);
        Object.DestroyImmediate(spTwoBoxClone);
        Object.DestroyImmediate(spTwoBoxFall);
        Object.DestroyImmediate(spDiamondFallTight);
        Object.DestroyImmediate(spDiamondFallFull);
        Object.DestroyImmediate(spSolidFall);
        Object.DestroyImmediate(otherTex);
        Object.DestroyImmediate(twoBoxTex);
        Object.DestroyImmediate(diamondTex);
        Object.DestroyImmediate(solidTex);
    }

    static void MeasureMaterials(Action<string, object> put)
    {
        void Size(string key, Material mat) => put(key, Profiler.GetRuntimeMemorySizeLong(mat));

        var shRich = Shader.Find("Hidden/ProfilerRest/Rich");
        var shPair = Shader.Find("Hidden/ProfilerRest/Pair");
        var shEmpty = Shader.Find("Hidden/ProfilerRest/Empty");
        var shNoProps = Shader.Find("Hidden/ProfilerRest/NoProps");
        var shCollide = Shader.Find("Hidden/ProfilerRest/TexCollide");
        var shFiveKw = Shader.Find("Hidden/ProfilerRest/FiveKw");
        var shErr = Shader.Find("Hidden/InternalErrorShader");
        var tex = new Texture2D(4, 4);
        var rt = new RenderTexture(4, 4, 16);
        var cb = new ComputeBuffer(4, 16, ComputeBufferType.Constant);

        // 1. Property histories across all property types in forward and reverse type order.
        var mFwd = new Material(shEmpty);
        Size("mat.hist.fwd.init", mFwd);
        mFwd.SetFloat("_HF0", 1f); Size("mat.hist.fwd.float", mFwd);
        mFwd.SetInteger("_HI1", 2); Size("mat.hist.fwd.int", mFwd);
        mFwd.SetVector("_HV2", Vector4.one); Size("mat.hist.fwd.vec", mFwd);
        mFwd.SetColor("_HC3", Color.red); Size("mat.hist.fwd.col", mFwd);
        mFwd.SetMatrix("_HM4", Matrix4x4.identity); Size("mat.hist.fwd.mat", mFwd);
        mFwd.SetTexture("_HT5", tex); Size("mat.hist.fwd.tex", mFwd);
        mFwd.SetTextureOffset("_HT5", new Vector2(0.5f, 0.5f)); Size("mat.hist.fwd.texOffExisting", mFwd);
        mFwd.SetTextureScale("_HT5", new Vector2(2f, 2f)); Size("mat.hist.fwd.texScaleExisting", mFwd);
        mFwd.SetTextureOffset("_HT6", new Vector2(0.25f, 0.25f)); Size("mat.hist.fwd.texOffNew", mFwd);
        mFwd.SetConstantBuffer("_HCB7", cb, 0, 64); Size("mat.hist.fwd.cb", mFwd);
        mFwd.SetBuffer("_HBUF8", cb); Size("mat.hist.fwd.buf", mFwd);
        mFwd.SetFloatArray("_HFA9", new float[] { 1f, 2f, 3f }); Size("mat.hist.fwd.floatArr3", mFwd);
        mFwd.SetVectorArray("_HVA10", new Vector4[] { Vector4.one, Vector4.zero }); Size("mat.hist.fwd.vecArr2", mFwd);
        mFwd.SetMatrixArray("_HMA11", new Matrix4x4[] { Matrix4x4.identity }); Size("mat.hist.fwd.matArr1", mFwd);
        // Updating existing array does not resize storage.
        mFwd.SetFloatArray("_HFA9", new float[] { 1f, 2f, 3f, 4f, 5f }); Size("mat.hist.fwd.floatArrResized", mFwd);

        var mRev = new Material(shEmpty);
        mRev.SetBuffer("_RB6", cb); Size("mat.hist.rev.buf", mRev);
        mRev.SetConstantBuffer("_RCB5", cb, 0, 64); Size("mat.hist.rev.cb", mRev);
        mRev.SetTexture("_RT4", tex); Size("mat.hist.rev.tex", mRev);
        mRev.SetMatrix("_RM3", Matrix4x4.identity); Size("mat.hist.rev.mat", mRev);
        mRev.SetVector("_RV2", Vector4.one); Size("mat.hist.rev.vec", mRev);
        mRev.SetInteger("_RI1", 1); Size("mat.hist.rev.int", mRev);
        mRev.SetFloat("_RF0", 1f); Size("mat.hist.rev.float", mRev);

        // RenderTexture sub-element & _ST vector binding.
        var mSub = new Material(shEmpty);
        mSub.SetTexture("_SubRT", rt, RenderTextureSubElement.Depth); Size("mat.hist.subElemNew", mSub);
        mSub.SetTexture("_SubRT", tex); Size("mat.hist.subElemOverwrite", mSub);
        var mSt = new Material(shEmpty);
        mSt.SetVector("_VecTex_ST", new Vector4(2f, 2f, 0f, 0f)); Size("mat.hist.vecST", mSt);
        mSt.SetTexture("_VecTex", tex); Size("mat.hist.vecSTThenTex", mSt);

        // Writing a different type for an already-declared property name creates a separate typed entry.
        var mDiffType = new Material(shPair);
        Size("mat.hist.diffType.init", mDiffType);
        mDiffType.SetColor("_F", Color.blue); Size("mat.hist.diffType.colOnFloat", mDiffType);
        mDiffType.SetInteger("_F", 7); Size("mat.hist.diffType.intOnFloat", mDiffType);

        // 2. Keywords & disabled passes.
        var mKw = new Material(shFiveKw);
        Size("mat.kw.init", mKw);
        for (int i = 1; i <= 5; i++)
        {
            mKw.EnableKeyword("_KW" + i);
            Size($"mat.kw.valid{i}", mKw);
        }
        mKw.DisableKeyword("_KW1");
        Size("mat.kw.disableValid1", mKw);
        mKw.EnableKeyword("_UNK1"); Size("mat.kw.unk1", mKw);
        mKw.EnableKeyword("_UNK2"); Size("mat.kw.unk2", mKw);
        mKw.EnableKeyword("_UNK3"); Size("mat.kw.unk3", mKw);
        mKw.EnableKeyword("_LONG_UNKNOWN_KEYWORD_EXCEEDING_31_BYTES_01234"); Size("mat.kw.unkLong", mKw);
        mKw.DisableKeyword("_LONG_UNKNOWN_KEYWORD_EXCEEDING_31_BYTES_01234"); Size("mat.kw.disableUnkLong", mKw);

        var mLk = new Material(shFiveKw);
        mLk.EnableKeyword(new LocalKeyword(shFiveKw, "_KW1")); Size("mat.kw.lk1", mLk);
        mLk.EnableKeyword(new LocalKeyword(shFiveKw, "_KW2")); Size("mat.kw.lk2", mLk);
        mLk.enabledKeywords = new[] { new LocalKeyword(shFiveKw, "_KW1"), new LocalKeyword(shFiveKw, "_KW3") };
        Size("mat.kw.setEnabled", mLk);

        var mPass = new Material(shRich);
        Size("mat.pass.init", mPass);
        for (int i = 1; i <= 5; i++)
        {
            mPass.SetShaderPassEnabled("Pass" + i, false);
            Size($"mat.pass.dis{i}", mPass);
        }
        mPass.SetShaderPassEnabled("Pass1", true); Size("mat.pass.en1", mPass);
        mPass.SetOverrideTag("RenderType", "Transparent"); Size("mat.pass.overrideTag", mPass);

        // 3. Shader swaps.
        var mSwap = new Material(shRich);
        Size("mat.swap.rich", mSwap);
        mSwap.SetFloat("_SwapExtra", 1f); Size("mat.swap.richExtra", mSwap);
        mSwap.shader = shPair; Size("mat.swap.toPair", mSwap);
        mSwap.shader = shEmpty; Size("mat.swap.toEmpty", mSwap);
        mSwap.shader = shRich; Size("mat.swap.backRich", mSwap);

        var mSwapKw = new Material(shRich);
        mSwapKw.EnableKeyword("_FEAT_A"); Size("mat.swapKw.enA", mSwapKw);
        mSwapKw.shader = shPair; Size("mat.swapKw.toPair", mSwapKw);
        mSwapKw.shader = shRich; Size("mat.swapKw.backRich", mSwapKw);

        // 4. CopyPropertiesFromMaterial and CopyMatchingPropertiesFromMaterial.
        var mCopySrc = new Material(shRich);
        mCopySrc.SetFloat("_CopyExtraF", 1f);
        mCopySrc.SetVector("_CopyExtraV", Vector4.one);
        mCopySrc.EnableKeyword("_FEAT_A");
        mCopySrc.EnableKeyword("_COPY_UNK");
        mCopySrc.SetShaderPassEnabled("Pass1", false);
        Size("mat.copy.src", mCopySrc);

        var mCopyDst = new Material(shPair);
        Size("mat.copy.dstBefore", mCopyDst);
        mCopyDst.CopyPropertiesFromMaterial(mCopySrc);
        Size("mat.copy.dstAfterAll", mCopyDst);

        var mCopyPending = Object.Instantiate(new Material(shPair));
        Size("mat.copy.pendingBefore", mCopyPending);
        mCopyPending.CopyPropertiesFromMaterial(mCopySrc);
        Size("mat.copy.pendingAfterAll", mCopyPending);

        var mMatchDst = new Material(shPair);
        mMatchDst.CopyMatchingPropertiesFromMaterial(mCopySrc);
        Size("mat.copy.matchPair", mMatchDst);

        var mMatchRich = new Material(shRich);
        mMatchRich.CopyMatchingPropertiesFromMaterial(mCopySrc);
        Size("mat.copy.matchRich", mMatchRich);

        // 5. Partial / synthesized / colliding shader layouts.
        var mNoProps = new Material(shNoProps);
        Size("mat.layout.noProps", mNoProps);
        var mErr = new Material(shErr);
        Size("mat.layout.errorShader", mErr);
        mErr.SetFloat("_ErrExtra", 1f);
        Size("mat.layout.errorShaderExtra", mErr);
        var mCollide = new Material(shCollide);
        Size("mat.layout.texCollide", mCollide);
        mCollide.SetFloat("_ColExtra", 1f);
        Size("mat.layout.texCollideExtra", mCollide);

        // 6. Runtime variants (parent, override, revert, flatten, copies).
        var rtParent = new Material(shRich);
        var rtVar = new Material(rtParent);
        rtVar.parent = rtParent;
        Size("mat.rtVar.afterParent", rtVar);
        _ = rtVar.GetFloat("_F");
        Size("mat.rtVar.afterRead", rtVar);
        rtVar.SetFloat("_F", 55f);
        Size("mat.rtVar.afterOverride", rtVar);
        rtVar.SetFloat("_VarExtra", 9f);
        Size("mat.rtVar.afterExtra", rtVar);
        rtVar.RevertPropertyOverride("_F");
        Size("mat.rtVar.afterRevert", rtVar);
        _ = rtVar.GetFloat("_F");
        Size("mat.rtVar.afterRevertRead", rtVar);
        var rtVarCtor = new Material(rtVar);
        Size("mat.rtVar.ctorCopy", rtVarCtor);
        _ = rtVarCtor.GetFloat("_F");
        Size("mat.rtVar.ctorCopyRead", rtVarCtor);
        var rtVarInst = Object.Instantiate(rtVar);
        Size("mat.rtVar.instCopy", rtVarInst);
        _ = rtVarInst.GetFloat("_F");
        Size("mat.rtVar.instCopyRead", rtVarInst);
        rtVar.parent = null;
        Size("mat.rtVar.afterFlatten", rtVar);

        // 7. Imported .mat assets & asset variants.
#if UNITY_EDITOR
        var aEmpty = AssetDatabase.LoadAssetAtPath<Material>("Assets/Materials/EmptyAsset.mat");
        Size("mat.asset.emptyFresh", aEmpty);
        _ = aEmpty.HasProperty("_F");
        Size("mat.asset.emptyAfterHas", aEmpty);
        aEmpty.SetFloat("_AE1", 1f); Size("mat.asset.emptyF1", aEmpty);
        aEmpty.SetFloat("_AE2", 2f); Size("mat.asset.emptyF2", aEmpty);
        aEmpty.SetVector("_AEV", Vector4.one); Size("mat.asset.emptyVec", aEmpty);
        aEmpty.SetMatrix("_AEM", Matrix4x4.identity); Size("mat.asset.emptyMat", aEmpty);
        aEmpty.SetTexture("_AET", tex); Size("mat.asset.emptyTex", aEmpty);

        var aBase = AssetDatabase.LoadAssetAtPath<Material>("Assets/Materials/BaseRich.mat");
        Size("mat.asset.baseFresh", aBase);
        var aBaseCtor = new Material(aBase);
        Size("mat.asset.baseCtorFromUninit", aBaseCtor);
        Size("mat.asset.baseAfterCtor", aBase);
        var aBaseInst = Object.Instantiate(aBase);
        Size("mat.asset.baseInst", aBaseInst);
        _ = aBaseInst.GetFloat("_F");
        Size("mat.asset.baseInstRead", aBaseInst);
        _ = aBase.GetFloat("_F");
        Size("mat.asset.baseAfterRead", aBase);
        aBase.SetFloat("_F", 11f);
        Size("mat.asset.baseAfterDeclWrite", aBase);
        aBase.SetFloat("_AssetExtra1", 1f);
        Size("mat.asset.baseAfterExtra1", aBase);

        var aKw = AssetDatabase.LoadAssetAtPath<Material>("Assets/Materials/KwRich.mat");
        Size("mat.asset.kwFresh", aKw);
        _ = aKw.GetFloat("_F");
        Size("mat.asset.kwAfterRead", aKw);
        var aKwCtor = new Material(aKw);
        Size("mat.asset.kwCtor", aKwCtor);
        var aKwInst = Object.Instantiate(aKw);
        Size("mat.asset.kwInst", aKwInst);
        _ = aKwInst.GetFloat("_F");
        Size("mat.asset.kwInstRead", aKwInst);

        var aVar = AssetDatabase.LoadAssetAtPath<Material>("Assets/Materials/VariantRich.mat");
        Size("mat.asset.varFresh", aVar);
        put("mat.asset.varIsVariant", aVar.isVariant);
        _ = aVar.GetFloat("_F");
        Size("mat.asset.varAfterRead", aVar);
        aVar.SetFloat("_F", 88f);
        Size("mat.asset.varAfterOverride", aVar);
        aVar.RevertPropertyOverride("_F");
        Size("mat.asset.varAfterRevert", aVar);
        _ = aVar.GetFloat("_F");
        Size("mat.asset.varAfterRevertRead", aVar);
        aVar.RevertAllPropertyOverrides();
        Size("mat.asset.varAfterRevertAll", aVar);
        _ = aVar.GetFloat("_F");
        Size("mat.asset.varAfterRevertAllRead", aVar);
        var aVarCtor = new Material(aVar);
        Size("mat.asset.varCtor", aVarCtor);
        _ = aVarCtor.GetFloat("_F");
        Size("mat.asset.varCtorRead", aVarCtor);

        Object.DestroyImmediate(aVarCtor);
        Object.DestroyImmediate(aKwInst);
        Object.DestroyImmediate(aKwCtor);
        Object.DestroyImmediate(aBaseInst);
        Object.DestroyImmediate(aBaseCtor);
#endif

        cb.Release();
        Object.DestroyImmediate(rt);
        Object.DestroyImmediate(tex);
        Object.DestroyImmediate(rtVarInst);
        Object.DestroyImmediate(rtVarCtor);
        Object.DestroyImmediate(rtVar);
        Object.DestroyImmediate(rtParent);
        Object.DestroyImmediate(mCollide);
        Object.DestroyImmediate(mErr);
        Object.DestroyImmediate(mNoProps);
        Object.DestroyImmediate(mMatchRich);
        Object.DestroyImmediate(mMatchDst);
        Object.DestroyImmediate(mCopyPending);
        Object.DestroyImmediate(mCopyDst);
        Object.DestroyImmediate(mCopySrc);
        Object.DestroyImmediate(mSwapKw);
        Object.DestroyImmediate(mSwap);
        Object.DestroyImmediate(mPass);
        Object.DestroyImmediate(mLk);
        Object.DestroyImmediate(mKw);
        Object.DestroyImmediate(mDiffType);
        Object.DestroyImmediate(mSt);
        Object.DestroyImmediate(mSub);
        Object.DestroyImmediate(mRev);
        Object.DestroyImmediate(mFwd);
    }
}
