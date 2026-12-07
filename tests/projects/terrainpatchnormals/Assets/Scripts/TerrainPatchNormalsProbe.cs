using System;
using System.Collections;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

public sealed class TerrainPatchNormalsProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder m_Out = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("TerrainPatchNormalsProbe").AddComponent<TerrainPatchNormalsProbe>();

    void RecNum(string k, float v)
    {
        m_Out.Append("{\"k\":\"").Append(k).Append("\",\"v\":").Append(v.ToString("R", Inv)).Append("}\n");
    }

    void RecNormal(string prefix, Color c)
    {
        RecNum(prefix + ".x", c.r);
        RecNum(prefix + ".y", c.g);
        RecNum(prefix + ".z", c.b);
    }

    static float Ramp(float wx, float wz) => 0.1f + 0.4f * (wx / 64f) + 0.3f * (wz / 64f);

    static Terrain MakeTile(string name, Vector3 pos, Material material)
    {
        var data = new TerrainData { heightmapResolution = 33 };
        data.size = new Vector3(32f, 10f, 32f);
        var heights = new float[33, 33];
        for (int z = 0; z < 33; z++)
            for (int x = 0; x < 33; x++)
                heights[z, x] = Ramp(pos.x + x, pos.z + z);
        data.SetHeights(0, 0, heights);
        var go = new GameObject(name);
        go.transform.position = pos;
        go.SetActive(false);
        var t = go.AddComponent<Terrain>();
        t.allowAutoConnect = false;
        t.drawInstanced = false;
        t.drawTreesAndFoliage = false;
        t.heightmapPixelError = 1f;
        t.heightmapMaximumLOD = 0;
        t.materialTemplate = material;
        t.terrainData = data;
        go.SetActive(true);
        return t;
    }

    static void FlushAll(params Terrain[] terrains)
    {
        foreach (var t in terrains) t.Flush();
    }

    void CaptureTile(Camera cam, RenderTexture rt, Texture2D readback, Terrain tile, string tag, bool onlyCorner = false, bool onlyEast = false)
    {
        var origin = tile.GetPosition();
        cam.transform.position = origin + new Vector3(16f, 100f, 16f);
        cam.transform.rotation = Quaternion.LookRotation(Vector3.down, Vector3.forward);
        cam.Render();
        var prev = RenderTexture.active;
        RenderTexture.active = rt;
        readback.ReadPixels(new Rect(0, 0, rt.width, rt.height), 0, 0);
        readback.Apply(false);
        RenderTexture.active = prev;

        // 65x65 with orthographicSize 16.25 -> pixel px is at local x = px * 0.5.
        // Pixels 1 (0.5), 32 (16.0), 63 (31.5) sit strictly inside the terrain triangles.
        if (onlyCorner)
        {
            RecNormal(tag + ".ne_corner", readback.GetPixel(63, 63));
            RecNormal(tag + ".east", readback.GetPixel(63, 32));
            return;
        }
        if (onlyEast)
        {
            RecNormal(tag + ".interior", readback.GetPixel(32, 32));
            RecNormal(tag + ".east", readback.GetPixel(63, 32));
            return;
        }
        RecNormal(tag + ".interior", readback.GetPixel(32, 32));
        RecNormal(tag + ".west", readback.GetPixel(1, 32));
        RecNormal(tag + ".east", readback.GetPixel(63, 32));
        RecNormal(tag + ".south", readback.GetPixel(32, 1));
        RecNormal(tag + ".north", readback.GetPixel(32, 63));
        RecNormal(tag + ".ne_corner", readback.GetPixel(63, 63));
    }

    IEnumerator Start()
    {
        var outDir = Environment.GetEnvironmentVariable("TERRAIN_PATCH_NORMALS_OUT") ?? "/tmp/terrainpatchnormals";
        Directory.CreateDirectory(outDir);

        var shader = Shader.Find("Unbound/Probe/TerrainPatchNormals");
        var material = new Material(shader);

        var rt = new RenderTexture(65, 65, 24, RenderTextureFormat.ARGBFloat);
        rt.filterMode = FilterMode.Point;
        rt.Create();
        var readback = new Texture2D(65, 65, TextureFormat.RGBAFloat, false);

        var camGo = new GameObject("OrthoCam");
        var cam = camGo.AddComponent<Camera>();
        cam.enabled = false;
        cam.orthographic = true;
        cam.orthographicSize = 16.25f;
        cam.nearClipPlane = 1f;
        cam.farClipPlane = 300f;
        cam.clearFlags = CameraClearFlags.SolidColor;
        cam.backgroundColor = Color.black;
        cam.targetTexture = rt;

        var sw = MakeTile("SW", new Vector3(0f, 0f, 0f), material);
        var se = MakeTile("SE", new Vector3(32f, 0f, 0f), material);
        var nw = MakeTile("NW", new Vector3(0f, 0f, 32f), material);
        var ne = MakeTile("NE", new Vector3(32f, 0f, 32f), material);

        // 1. Unconnected control: all four borders clamp.
        sw.SetNeighbors(null, null, null, null);
        se.SetNeighbors(null, null, null, null);
        nw.SetNeighbors(null, null, null, null);
        ne.SetNeighbors(null, null, null, null);
        FlushAll(sw, se, nw, ne);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "unconnected.sw");

        // 2. Reciprocally connected 2x2 grid at same elevation.
        sw.SetNeighbors(null, nw, se, null);
        se.SetNeighbors(sw, ne, null, null);
        nw.SetNeighbors(null, null, ne, sw);
        ne.SetNeighbors(nw, null, null, se);
        FlushAll(sw, se, nw, ne);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "connected.sw");
        CaptureTile(cam, rt, readback, se, "connected.se");

        // 3. Diagonal-only height edit on NE(1, 1) while connected, then disconnected control.
        float origNe11 = ne.terrainData.GetHeights(1, 1, 1, 1)[0, 0];
        ne.terrainData.SetHeights(1, 1, new float[,] { { 0.95f } });
        FlushAll(sw, se, nw, ne);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "diagonal_edit.connected.sw", onlyCorner: true);

        sw.SetNeighbors(null, null, null, null);
        FlushAll(sw);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "diagonal_edit.disconnected.sw", onlyCorner: true);

        // Restore NE(1, 1) and reconnect.
        ne.terrainData.SetHeights(1, 1, new float[,] { { origNe11 } });
        sw.SetNeighbors(null, nw, se, null);
        FlushAll(sw, se, nw, ne);
        yield return null;

        // 4. Vertical offset on SE (+2m), then common vertical shift (+20m on all four tiles).
        se.transform.position = new Vector3(32f, 2f, 0f);
        FlushAll(sw, se, nw, ne);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "vertical_offset.sw", onlyEast: true);

        sw.transform.position = new Vector3(0f, 20f, 0f);
        se.transform.position = new Vector3(32f, 22f, 0f);
        nw.transform.position = new Vector3(0f, 20f, 32f);
        ne.transform.position = new Vector3(32f, 20f, 32f);
        FlushAll(sw, se, nw, ne);
        yield return null;
        CaptureTile(cam, rt, readback, sw, "common_shift.sw", onlyEast: true);

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
