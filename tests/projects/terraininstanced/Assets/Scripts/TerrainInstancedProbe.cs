using System;
using System.Collections;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;

/// <summary>
/// Instanced terrain rendering under URP 17: steep cliff with tangent-space normal maps showing
/// the shading difference between instanced per-pixel normals, instanced vertex normals, and
/// non-instanced mesh patches, plus runtime drawInstanced toggling, basemap, dynamic SetHeights,
/// terrain holes, and 5-layer add pass. Writes scenario PNGs and values.jsonl into
/// TERRAIN_INSTANCED_OUT and exits.
/// </summary>
public sealed class TerrainInstancedProbe : MonoBehaviour
{
    const int Width = 320, Height = 180;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("TerrainInstancedProbe").AddComponent<TerrainInstancedProbe>();

    readonly StringBuilder m_Out = new StringBuilder();
    string m_Dir;

    void Value(string key, string json) => m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(json).Append("}\n");

    IEnumerator Start()
    {
        m_Dir = Environment.GetEnvironmentVariable("TERRAIN_INSTANCED_OUT");
        foreach (var renderer in FindObjectsByType<Renderer>(FindObjectsSortMode.None)) renderer.enabled = false;
        foreach (var other in FindObjectsByType<Light>(FindObjectsSortMode.None)) other.enabled = false;

        var asset = (UniversalRenderPipelineAsset)GraphicsSettings.currentRenderPipeline;
        asset.renderScale = 1f;
        asset.upscalingFilter = UpscalingFilterSelection.Linear;

        var camera = Camera.main;
        var camData = camera.GetUniversalAdditionalCameraData();
        camData.antialiasing = AntialiasingMode.None;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = new Color(0.12f, 0.22f, 0.38f, 1f);
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = 200f;
        camera.fieldOfView = 50f;
        // View the steep -Z-facing cliff from the front-left so per-pixel tangent reconstruction differs clearly.
        camera.transform.SetPositionAndRotation(new Vector3(11f, 8.5f, 2f), Quaternion.Euler(14f, 18f, 0f));
        var target = new RenderTexture(Width, Height, 24, RenderTextureFormat.ARGB32);
        camera.targetTexture = target;

        var sun = new GameObject("Sun").AddComponent<Light>();
        sun.type = LightType.Directional;
        sun.intensity = 1.4f;
        sun.color = new Color(1f, 0.96f, 0.9f, 1f);
        sun.transform.rotation = Quaternion.Euler(32f, -35f, 0f);

        RenderSettings.ambientMode = AmbientMode.Flat;
        RenderSettings.ambientLight = new Color(0.18f, 0.20f, 0.24f, 1f);

        var layer0 = MakeLayer(new Color(0.68f, 0.56f, 0.44f, 1f), new Color(0.36f, 0.30f, 0.24f, 1f), true, new Vector2(4f, 4f));
        var layer1 = MakeLayer(new Color(0.28f, 0.55f, 0.26f, 1f), new Color(0.18f, 0.38f, 0.16f, 1f), true, new Vector2(3f, 3f));
        var layer2 = MakeLayer(new Color(0.42f, 0.46f, 0.56f, 1f), new Color(0.28f, 0.32f, 0.40f, 1f), false, new Vector2(5f, 5f));
        var layer3 = MakeLayer(new Color(0.70f, 0.62f, 0.30f, 1f), new Color(0.50f, 0.44f, 0.20f, 1f), false, new Vector2(4f, 4f));
        var layer4 = MakeLayer(new Color(0.78f, 0.26f, 0.24f, 1f), new Color(0.52f, 0.16f, 0.14f, 1f), true, new Vector2(2.5f, 2.5f));

        var terrainData = new TerrainData
        {
            heightmapResolution = 65,
            alphamapResolution = 64,
            baseMapResolution = 64,
            size = new Vector3(32f, 16f, 32f),
        };
        terrainData.terrainLayers = new[] { layer0 };
        var baseHeights = BuildCliffHeights(65);
        terrainData.SetHeights(0, 0, baseHeights);

        var terrain = new GameObject("CliffTerrain").AddComponent<Terrain>();
        terrain.terrainData = terrainData;
        terrain.transform.position = Vector3.zero;
        terrain.heightmapPixelError = 1f;
        terrain.basemapDistance = 1000f;

        var urpTerrainShader = Shader.Find("Universal Render Pipeline/Terrain/Lit");
        var matPerPixel = new Material(urpTerrainShader);
        matPerPixel.EnableKeyword("_TERRAIN_INSTANCED_PERPIXEL_NORMAL");

        var matVertexNormal = new Material(urpTerrainShader);
        matVertexNormal.DisableKeyword("_TERRAIN_INSTANCED_PERPIXEL_NORMAL");

        // 1. Instanced with per-pixel normal + tangent-space normal map on steep cliff.
        terrain.materialTemplate = matPerPixel;
        terrain.drawInstanced = true;
        yield return Capture(target, "instanced_perpixel", terrain);

        // 2. Instanced with vertex normal from _TerrainNormalmapTexture.Load (_TERRAIN_INSTANCED_PERPIXEL_NORMAL off).
        terrain.materialTemplate = matVertexNormal;
        terrain.drawInstanced = true;
        yield return Capture(target, "instanced_vertex", terrain);

        // 3. Control: non-instanced mesh patches with the same per-pixel material template.
        terrain.materialTemplate = matPerPixel;
        terrain.drawInstanced = false;
        yield return Capture(target, "noninstanced", terrain);

        // 4. Runtime toggle back from false -> true.
        terrain.drawInstanced = true;
        yield return Capture(target, "instanced_toggle_back", terrain);

        // 5. Instanced BaseMapShader path (basemapDistance = 0).
        terrain.basemapDistance = 0f;
        yield return Capture(target, "instanced_basemap", terrain);
        terrain.basemapDistance = 1000f;

        // 6. Dynamic SetHeights while drawInstanced == true (refreshes heightmap and normalmap).
        var bump = new float[13, 13];
        for (int z = 0; z < 13; z++)
            for (int x = 0; x < 13; x++)
            {
                float dx = (x - 6) / 6f, dz = (z - 6) / 6f;
                float r = Mathf.Clamp01(1f - Mathf.Sqrt(dx * dx + dz * dz));
                bump[z, x] = Mathf.Clamp01(baseHeights[26 + z, 24 + x] + 0.25f * r * r);
            }
        terrainData.SetHeights(24, 26, bump);
        yield return Capture(target, "instanced_setheights", terrain);
        terrainData.SetHeights(0, 0, baseHeights);

        // 7. Terrain holes (_ALPHATEST_ON) while drawInstanced == true.
        var holes = new bool[10, 10];
        terrainData.SetHoles(28, 30, holes);
        yield return Capture(target, "instanced_holes", terrain);
        var solid = new bool[10, 10];
        for (int z = 0; z < 10; z++)
            for (int x = 0; x < 10; x++)
                solid[z, x] = true;
        terrainData.SetHoles(28, 30, solid);

        // 8. Instanced AddPassShader path (5 layers with splat weights painting layer 4 across the cliff).
        terrainData.terrainLayers = new[] { layer0, layer1, layer2, layer3, layer4 };
        var alphas = new float[64, 64, 5];
        for (int y = 0; y < 64; y++)
            for (int x = 0; x < 64; x++)
            {
                if (x >= 26 && x <= 42 && y >= 24 && y <= 44) alphas[y, x, 4] = 1f;
                else if (y > 38) alphas[y, x, 1] = 1f;
                else alphas[y, x, 0] = 1f;
            }
        terrainData.SetAlphamaps(0, 0, alphas);
        yield return Capture(target, "instanced_addpass", terrain);

        Value("complete", "true");
        int code = 0;
        if (string.IsNullOrEmpty(m_Dir)) { Debug.LogError("TERRAIN_INSTANCED_OUT is not set"); code = 1; }
        else File.WriteAllText(Path.Combine(m_Dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(code);
#else
        Application.Quit(code);
#endif
    }

    IEnumerator Capture(RenderTexture target, string name, Terrain terrain)
    {
        for (int i = 0; i < 3; i++) yield return null;
        Value(name + ".drawInstanced", terrain.drawInstanced ? "true" : "false");
        Value(name + ".hasNormalmap", terrain.normalmapTexture != null ? "true" : "false");
        Record(target, name);
    }

    static float[,] BuildCliffHeights(int res)
    {
        var heights = new float[res, res];
        for (int z = 0; z < res; z++)
        {
            float tz = z / (float)(res - 1);
            for (int x = 0; x < res; x++)
            {
                float tx = x / (float)(res - 1);
                // Steep -Z-facing cliff around tz = 0.52 with diagonal ridges so gradients span X and Z.
                float cliff = 0.52f / (1f + Mathf.Exp(-(tz - 0.52f + 0.08f * Mathf.Sin(tx * 6.283185f)) * 22f));
                float ridge = 0.10f * Mathf.Sin(tx * 12.56637f) * Mathf.Sin(tz * 9.42478f);
                heights[z, x] = Mathf.Clamp01(0.08f + cliff + ridge * 0.5f + 0.05f * tx);
            }
        }
        return heights;
    }

    static TerrainLayer MakeLayer(Color a, Color b, bool withNormal, Vector2 tileSize)
    {
        var diffuse = new Texture2D(16, 16, TextureFormat.RGBA32, true);
        for (int y = 0; y < 16; y++)
            for (int x = 0; x < 16; x++)
                diffuse.SetPixel(x, y, (((x >> 2) + (y >> 2)) & 1) == 0 ? a : b);
        diffuse.Apply(true);

        Texture2D normal = null;
        if (withNormal)
        {
            normal = new Texture2D(32, 32, TextureFormat.RGBA32, true, true);
            for (int y = 0; y < 32; y++)
            {
                float v = y / 32f * 6.283185f;
                for (int x = 0; x < 32; x++)
                {
                    float u = x / 32f * 6.283185f;
                    // Strong wave bumps in tangent space encoded in standard tangent-space RGB normal format.
                    Vector3 n = new Vector3(0.55f * Mathf.Cos(u * 2f), 0.55f * Mathf.Sin(v * 2f), 1f).normalized;
                    normal.SetPixel(x, y, new Color(n.x * 0.5f + 0.5f, n.y * 0.5f + 0.5f, n.z * 0.5f + 0.5f, 1f));
                }
            }
            normal.Apply(true);
        }

        return new TerrainLayer
        {
            diffuseTexture = diffuse,
            normalMapTexture = normal,
            normalScale = 1.5f,
            tileSize = tileSize,
            smoothness = 0.25f,
            metallic = 0.0f,
        };
    }

    void Record(RenderTexture target, string name)
    {
        if (string.IsNullOrEmpty(m_Dir)) return;
        var read = new Texture2D(target.width, target.height, TextureFormat.RGBA32, false);
        var previous = RenderTexture.active;
        RenderTexture.active = target;
        read.ReadPixels(new Rect(0, 0, target.width, target.height), 0, 0);
        read.Apply();
        RenderTexture.active = previous;
        Directory.CreateDirectory(m_Dir);
        File.WriteAllBytes(Path.Combine(m_Dir, name + ".png"), read.EncodeToPNG());
        Destroy(read);
    }
}
