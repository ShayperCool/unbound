using System;
using System.Collections;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

public sealed class TerrainTexturesProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("TerrainTexturesProbe").AddComponent<TerrainTexturesProbe>();

    void Rec(string k, object v)
    {
        string text = v == null ? "<null>" : Convert.ToString(v, Inv);
        text = text.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":\"").Append(text).Append("\"}\n");
    }

    void RecNum(string k, float v)
    {
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":").Append(v.ToString("R", Inv)).Append("}\n");
    }

    static string DescribeTex(Texture t)
    {
        if (t == null) return "null";
        var rt = t as RenderTexture;
        if (rt != null)
        {
            return string.Format(Inv,
                "RT|name={0}|w={1}|h={2}|gf={3}|fmt={4}|ds={5}|depth={6}|aa={7}|dim={8}|srgb={9}|mip={10}|autoMip={11}|mips={12}|filter={13}|wrap={14}|aniso={15}|bias={16}|rw={17}|created={18}|flags={19}",
                rt.name, rt.width, rt.height, rt.graphicsFormat, rt.format, rt.depthStencilFormat, rt.depth,
                rt.antiAliasing, rt.dimension, rt.sRGB, rt.useMipMap, rt.autoGenerateMips, rt.mipmapCount,
                rt.filterMode, rt.wrapMode, rt.anisoLevel, rt.mipMapBias.ToString("G", Inv),
                rt.enableRandomWrite, rt.IsCreated(), (int)rt.hideFlags);
        }
        return string.Format(Inv,
            "{0}|name={1}|w={2}|h={3}|gf={4}|dim={5}|mips={6}|filter={7}|wrap={8}|aniso={9}|bias={10}|flags={11}",
            t.GetType().Name, t.name, t.width, t.height, t.graphicsFormat, t.dimension, t.mipmapCount,
            t.filterMode, t.wrapMode, t.anisoLevel, t.mipMapBias.ToString("G", Inv), (int)t.hideFlags);
    }

    static float SampleR(Texture tex, int x, int y)
    {
        var tmp = RenderTexture.GetTemporary(tex.width, tex.height, 0, RenderTextureFormat.ARGBFloat);
        var prev = RenderTexture.active;
        var cpu = new Texture2D(tex.width, tex.height, TextureFormat.RGBAFloat, false, true);
        try
        {
            Graphics.Blit(tex, tmp);
            RenderTexture.active = tmp;
            cpu.ReadPixels(new Rect(0, 0, tex.width, tex.height), 0, 0, false);
            cpu.Apply(false, false);
            return cpu.GetPixel(x, y).r;
        }
        finally
        {
            RenderTexture.active = prev;
            RenderTexture.ReleaseTemporary(tmp);
            UnityEngine.Object.DestroyImmediate(cpu);
        }
    }

    IEnumerator Start()
    {
        yield return null;
        int code = 0;
        string dir = Environment.GetEnvironmentVariable("TERRAIN_TEXTURES_OUT");
        try
        {
            Record();
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            if (string.IsNullOrEmpty(dir)) Debug.Log(m_Out.ToString());
            else
            {
                Directory.CreateDirectory(dir);
                File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            }
        }
        catch (Exception e)
        {
            Debug.LogError("terrain textures probe failed: " + e);
            code = 1;
        }
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(code);
#else
        Application.Quit(code);
#endif
    }

    void Record()
    {
        var td = new TerrainData();
        RenderTexture hm0 = null;
        Texture holes0 = null;
        try
        {
            hm0 = td.heightmapTexture;
            holes0 = td.holesTexture;
            Rec("default.hm", DescribeTex(hm0));
            Rec("default.hm.same", ReferenceEquals(hm0, td.heightmapTexture));
            Rec("default.holes", DescribeTex(holes0));
            Rec("default.holes.same", ReferenceEquals(holes0, td.holesTexture));
            RecNum("default.hm.r00", SampleR(hm0, 0, 0));
            RecNum("default.holes.r00", SampleR(holes0, 0, 0));

            // SetHeights immediate update
            var h = new float[33, 33];
            h[0, 0] = 0f;
            h[1, 2] = 0.25f;
            h[4, 5] = 0.5f;
            h[10, 12] = 1f;
            td.SetHeights(0, 0, h);
            var hm1 = td.heightmapTexture;
            Rec("setHeights.same", ReferenceEquals(hm0, hm1));
            Rec("setHeights.oldDestroyed", hm0 == null);
            RecNum("setHeights.r00", SampleR(hm1, 0, 0));
            RecNum("setHeights.r21", SampleR(hm1, 2, 1));
            RecNum("setHeights.r54", SampleR(hm1, 5, 4));
            RecNum("setHeights.r1210", SampleR(hm1, 12, 10));

            // SetHeightsDelayLOD + SyncHeightmap (also checks partial sub-rect preserves neighbors)
            td.SetHeightsDelayLOD(3, 3, new float[,] { { 0.75f } });
            var hm2 = td.heightmapTexture;
            Rec("delayLod.same", ReferenceEquals(hm1, hm2));
            Rec("delayLod.oldDestroyed", hm1 == null);
            RecNum("delayLod.beforeSync", SampleR(hm2, 3, 3));
            td.SyncHeightmap();
            Rec("delayLod.sameAfterSync", ReferenceEquals(hm2, td.heightmapTexture));
            RecNum("delayLod.afterSync", SampleR(td.heightmapTexture, 3, 3));
            RecNum("delayLod.neighborKept", SampleR(td.heightmapTexture, 5, 4));
            hm0 = td.heightmapTexture;

            // SetHoles immediate update
            var holes = new bool[32, 32];
            for (int y = 0; y < 32; y++)
                for (int x = 0; x < 32; x++)
                    holes[y, x] = true;
            holes[2, 3] = false;
            holes[5, 6] = false;
            td.SetHoles(0, 0, holes);
            var holes1 = td.holesTexture;
            Rec("setHoles.same", ReferenceEquals(holes0, holes1));
            Rec("setHoles.oldDestroyed", holes0 == null);
            RecNum("setHoles.solid", SampleR(holes1, 0, 0));
            RecNum("setHoles.hole32", SampleR(holes1, 3, 2));
            RecNum("setHoles.hole65", SampleR(holes1, 6, 5));

            // Partial SetHoles preserves neighbors
            td.SetHoles(1, 1, new bool[,] { { false } });
            var holes2 = td.holesTexture;
            Rec("partialHoles.same", ReferenceEquals(holes1, holes2));
            Rec("partialHoles.oldDestroyed", holes1 == null);
            RecNum("partialHoles.new11", SampleR(holes2, 1, 1));
            RecNum("partialHoles.keep00", SampleR(holes2, 0, 0));
            RecNum("partialHoles.keep32", SampleR(holes2, 3, 2));

            // SetHolesDelayLOD + SyncTexture(HolesTextureName)
            td.SetHolesDelayLOD(8, 9, new bool[,] { { false } });
            var holes3 = td.holesTexture;
            Rec("delayHoles.same", ReferenceEquals(holes2, holes3));
            RecNum("delayHoles.beforeSync", SampleR(holes3, 8, 9));
            td.SyncTexture(TerrainData.HolesTextureName);
            Rec("delayHoles.sameAfterSync", ReferenceEquals(holes3, td.holesTexture));
            RecNum("delayHoles.afterSync", SampleR(td.holesTexture, 8, 9));
            holes0 = td.holesTexture;

            // Toggle enableHolesTextureCompression
            td.enableHolesTextureCompression = false;
            var holesNoComp = td.holesTexture;
            Rec("holesNoComp.desc", DescribeTex(holesNoComp));
            Rec("holesNoComp.same", ReferenceEquals(holes0, holesNoComp));
            Rec("holesNoComp.oldDestroyed", holes0 == null);
            RecNum("holesNoComp.hole32", SampleR(holesNoComp, 3, 2));
            td.enableHolesTextureCompression = true;
            holes0 = td.holesTexture;

            // Lazy-read control: mutate heights & holes before ever reading textures
            var tdLazy = new TerrainData();
            try
            {
                tdLazy.SetHeights(0, 0, h);
                tdLazy.SetHoles(0, 0, holes);
                RecNum("lazy.hm.r54", SampleR(tdLazy.heightmapTexture, 5, 4));
                RecNum("lazy.holes.hole32", SampleR(tdLazy.holesTexture, 3, 2));
                RecNum("lazy.holes.solid", SampleR(tdLazy.holesTexture, 0, 0));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(tdLazy);
            }

            // Resize heightmapResolution 33 -> 65
            td.heightmapResolution = 65;
            var hm65 = td.heightmapTexture;
            var holes64 = td.holesTexture;
            Rec("resize.hm.desc", DescribeTex(hm65));
            Rec("resize.hm.same", ReferenceEquals(hm0, hm65));
            Rec("resize.hm.oldDestroyed", hm0 == null);
            Rec("resize.holes.desc", DescribeTex(holes64));
            Rec("resize.holes.same", ReferenceEquals(holes0, holes64));
            Rec("resize.holes.oldDestroyed", holes0 == null);

            hm0 = hm65;
            holes0 = holes64;
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(td);
        }
        Rec("destroy.hmGone", hm0 == null);
        Rec("destroy.holesGone", holes0 == null);
        try { var _ = td.heightmapTexture; Rec("destroy.hmGet", "ok"); }
        catch (Exception ex) { Rec("destroy.hmGet", ex.GetType().Name); }
        try { var _ = td.holesTexture; Rec("destroy.holesGet", "ok"); }
        catch (Exception ex) { Rec("destroy.holesGet", ex.GetType().Name); }
    }
}
