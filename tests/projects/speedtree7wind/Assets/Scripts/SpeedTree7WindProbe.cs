using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>
/// Records the SpeedTree 7 (.spm) wind constants across standalone mesh LODs, standalone
/// BillboardRenderers (inside a LODGroup and standalone), and Terrain SpeedTree 7 mesh and
/// billboard tree instances under directional and spherical WindZones at a captured 30 fps in
/// the built-in render pipeline.
/// </summary>
public sealed class SpeedTree7WindProbe : MonoBehaviour
{
    static readonly string[] k_Names =
    {
        "_ST_WindVector", "_ST_WindGlobal", "_ST_WindBranch", "_ST_WindBranchTwitch", "_ST_WindBranchWhip",
        "_ST_WindBranchAnchor", "_ST_WindBranchAdherences", "_ST_WindTurbulences", "_ST_WindLeaf1Ripple",
        "_ST_WindLeaf1Tumble", "_ST_WindLeaf1Twitch", "_ST_WindLeaf2Ripple", "_ST_WindLeaf2Tumble",
        "_ST_WindLeaf2Twitch", "_ST_WindFrondRipple", "_ST_WindAnimation",
        "_ST_WindVectorHistory", "_ST_WindGlobalHistory", "_ST_WindBranchHistory", "_ST_WindBranchTwitchHistory",
        "_ST_WindBranchWhipHistory", "_ST_WindBranchAnchorHistory", "_ST_WindBranchAdherencesHistory",
        "_ST_WindTurbulencesHistory", "_ST_WindLeaf1RippleHistory", "_ST_WindLeaf1TumbleHistory",
        "_ST_WindLeaf1TwitchHistory", "_ST_WindLeaf2RippleHistory", "_ST_WindLeaf2TumbleHistory",
        "_ST_WindLeaf2TwitchHistory", "_ST_WindFrondRippleHistory", "_ST_WindAnimationHistory",
    };
    const int Current = 16;
    const int TargetWidth = 33; // 32 wind constants + 1 billboard texcoord1 slot

    static readonly int[] k_Recorded =
    {
        1, 2, 5, 10, 11, 12, 15, 20, 45, 50, 51, 55, 75, 76, 80, 105, 106, 110, 120, 130, 131, 140,
        200, 300, 400, 500, 600, 899, 900, 901, 905, 930, 1000, 1001, 1005,
        1011, 1012, 1015, 1030, 1060, 1099, 1100, 1101, 1105, 1120, 1150, 1200, 1250, 1251, 1350, 1500, 1564, 1565, 1566, 1567, 1600,
    };
    const int LastFrame = 1600;

    static readonly int[] k_RecordedFirst = { 1, 2, 3, 5, 10, 20, 45, 90, 150, 300 };
    const int LastFrameFirst = 300;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<Target> m_Targets = new List<Target>();
    readonly Dictionary<string, Color> m_Vectors = new Dictionary<string, Color>();
    RenderTexture m_Target;
    Texture2D m_Read;
    GameObject m_BroadOn, m_BroadOff, m_Beech;
    Material m_Dump, m_BillboardDump;
    Shader m_TerrainDumpShader, m_BillboardDumpShader;
    GameObject m_TerrainPrefab, m_TerrainNoWindPrefab;
    WindZone m_A, m_B, m_Far, m_Again, m_Near;
    int m_Frame;
    bool m_Failed, m_First;

    sealed class Target
    {
        public string Name;
        public Camera Camera;
        public bool History;
        public bool BillboardSubset;
        public bool RecordTc1;
        public bool Terrain;
        public bool Sentinel;
        public string Twin;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        Time.captureFramerate = 30;
        new GameObject("SpeedTree7WindProbe").AddComponent<SpeedTree7WindProbe>();
    }

    void Rec(string key, string value) => m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(value).Append("\"}\n");
    void RecFloat(string key, float value) => m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(value.ToString("R", CultureInfo.InvariantCulture)).Append("}\n");
    void RecTc1(string prefix, Color c)
    {
        RecFloat(prefix + "/tc1.x", c.r);
        RecFloat(prefix + "/tc1.y", c.g);
        RecFloat(prefix + "/tc1.z", c.b);
        RecFloat(prefix + "/tc1.w", c.a);
    }
    static string F(float f) => BitConverter.ToInt32(BitConverter.GetBytes(f), 0).ToString("x8");
    static string V4(Color c) => F(c.r) + " " + F(c.g) + " " + F(c.b) + " " + F(c.a);

    void Awake()
    {
        try
        {
            m_First = SceneManager.GetActiveScene().name == "FirstWind";
            m_BroadOn = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Trees/v7/Broadleaf_Desktop_OptionsOn.spm");
            if (m_BroadOn == null) throw new Exception("missing Broadleaf_Desktop_OptionsOn.spm");
            m_BroadOff = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Trees/v7/Broadleaf_Desktop_OptionsOff.spm");
            m_Beech = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Trees/v7/EU_Beech/EuropeanBeech_Desktop.spm");

            m_Target = new RenderTexture(TargetWidth, 1, 0, RenderTextureFormat.ARGBFloat);
            m_Read = new Texture2D(TargetWidth, 1, TextureFormat.RGBAFloat, false);
            m_Dump = new Material(AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/Wind8Dump.shader"));
            m_BillboardDumpShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/Wind7BillboardDump.shader");
            m_BillboardDump = new Material(m_BillboardDumpShader);
            m_TerrainDumpShader = AssetDatabase.LoadAssetAtPath<Shader>("Assets/Shaders/Wind7TerrainDump.shader");

            RecordMeta("broadOn", m_BroadOn);
            RecordMeta("broadOff", m_BroadOff);
            RecordMeta("beech", m_Beech);

            // Mesh LODs: BroadA (Camera MV), BroadB (Object MV, rotated+scaled).
            AddMeshTree("BroadA", null, m_BroadOn, FirstMeshLevel(m_BroadOn), 29,
                new Vector3(100f, 0f, 0f), Quaternion.identity, Vector3.one, MotionVectorGenerationMode.Camera);
            AddMeshTree("BroadB", null, m_BroadOn, FirstMeshLevel(m_BroadOn), 30,
                new Vector3(200f, 0f, 0f), Quaternion.Euler(0f, 40f, 0f), new Vector3(1.5f, 1.5f, 1.5f), MotionVectorGenerationMode.Object);
            if (m_First) return;

            // Spherical zone target (mesh LOD).
            AddMeshTree("BroadNear", null, m_BroadOn, FirstMeshLevel(m_BroadOn), 27,
                new Vector3(400f, 0f, 0f), Quaternion.identity, Vector3.one, MotionVectorGenerationMode.Object);

            // Second SpeedTree 7 asset (EuropeanBeech_Desktop.spm) with distinct wind constants.
            AddMeshTree("BeechA", null, m_Beech, FirstMeshLevel(m_Beech), 28,
                new Vector3(250f, 0f, 0f), Quaternion.identity, Vector3.one, MotionVectorGenerationMode.Object);

            // Standalone BillboardRenderer targets: positive rotation (lastLODBillboard=true),
            // lastLODBillboard=false control, negative rotation under rotated parent, and standalone.
            AddBillboardInLodGroup("BroadBbLod", m_BroadOn, 26,
                new Vector3(500f, 0f, 0f), Quaternion.Euler(0f, 45f, 0f), new Vector3(1.25f, 1.75f, 1.25f), null, lastLodBillboard: true, recordHistory: true);
            AddBillboardInLodGroup("BroadBbNoFlag", m_BroadOn, 18,
                new Vector3(540f, 0f, 0f), Quaternion.Euler(0f, 30f, 0f), new Vector3(1f, 1f, 1f), null, lastLodBillboard: false, recordHistory: true);
            var bbParent = new GameObject("BbParent").transform;
            bbParent.SetPositionAndRotation(new Vector3(520f, 0f, 0f), Quaternion.Euler(0f, 15f, 0f));
            bbParent.localScale = new Vector3(1.5f, 0.8f, 1.5f);
            AddBillboardInLodGroup("BroadBbNeg", m_BroadOn, 25,
                Vector3.zero, Quaternion.Euler(0f, -45f, 0f), new Vector3(1f, 2f, 1f), bbParent, lastLodBillboard: true, recordHistory: false);
            AddStandaloneBillboard("BroadBbSolo", m_BroadOn, 24,
                new Vector3(401f, 0f, 0f), Quaternion.Euler(0f, 90f, 0f), new Vector3(2f, 1.5f, 2f));

            // Terrain SpeedTree 7 trees: directional mesh, spherical mesh, disabled-wind control,
            // and billboard LOD. Reuse the persistent imported .spm prefabs directly (with dump
            // materials assigned in memory) so no runtime asset serialization is required.
            m_TerrainPrefab = PrepareTerrainPrefab(m_BroadOn, 4f);
            m_TerrainNoWindPrefab = PrepareTerrainPrefab(m_BroadOff, 0f);
            AddTerrainTree("TerrainBroad", m_TerrainPrefab, 23, new Vector3(600f, 0f, 0f), 10f, 1f, 1f, 0f, 100f, 500f, billboard: false, noWind: false);
            AddTerrainTree("TerrainNear", m_TerrainPrefab, 22, new Vector3(398f, 0f, 0f), 10f, 1f, 1f, 0f, 100f, 500f, billboard: false, noWind: false);
            AddTerrainTree("TerrainNoWind", m_TerrainNoWindPrefab, 21, new Vector3(650f, 0f, 0f), 10f, 1f, 1f, 0f, 100f, 500f, billboard: false, noWind: true);
            // Far ortho camera (orthoSize = 500 so LODGroup picks the billboard LOD level).
            AddTerrainTree("TerrainBroadBb", m_TerrainPrefab, 20, new Vector3(700f, 0f, 0f), 10f, 1.3f, 1.6f, 1.0f, 500f, 2000f, billboard: true, noWind: false);
        }
        catch (Exception e)
        {
            Debug.LogError("speedtree7 wind probe setup failed: " + e);
            m_Failed = true;
        }
    }

    void RecordMeta(string prefix, GameObject asset)
    {
        if (asset == null) { Rec(prefix + "/loaded", "false"); return; }
        Rec(prefix + "/loaded", "true");
        int meshIdx = FirstMeshLevel(asset);
        var meshTree = asset.transform.GetChild(meshIdx).GetComponent<Tree>();
        Rec(prefix + "/meshHasWind", meshTree != null && meshTree.hasSpeedTreeWind ? "true" : "false");
        int bbIdx = BillboardLevel(asset);
        Rec(prefix + "/billboardIdx", bbIdx.ToString());
        if (bbIdx >= 0)
        {
            var bbTree = asset.transform.GetChild(bbIdx).GetComponent<Tree>();
            Rec(prefix + "/bbHasWind", bbTree != null && bbTree.hasSpeedTreeWind ? "true" : "false");
        }
    }

    static int FirstMeshLevel(GameObject asset)
    {
        for (int i = 0; i < asset.transform.childCount; i++)
            if (asset.transform.GetChild(i).GetComponent<Tree>() != null && asset.transform.GetChild(i).GetComponent<MeshFilter>() != null)
                return i;
        throw new Exception(asset.name + " has no mesh Tree child");
    }

    static int BillboardLevel(GameObject asset)
    {
        for (int i = 0; i < asset.transform.childCount; i++)
            if (asset.transform.GetChild(i).GetComponent<BillboardRenderer>() != null)
                return i;
        return -1;
    }

    static Mesh Quad() => new Mesh
    {
        vertices = new[] { new Vector3(-1f, -1f, 0f), new Vector3(1f, -1f, 0f), new Vector3(1f, 1f, 0f), new Vector3(-1f, 1f, 0f) },
        uv = new[] { new Vector2(0f, 0f), new Vector2(1f, 0f), new Vector2(1f, 1f), new Vector2(0f, 1f) },
        triangles = new[] { 0, 2, 1, 0, 3, 2 },
    };

    BillboardAsset MakeDumpBillboardAsset(BillboardAsset src, Material mat)
    {
        var bb = new BillboardAsset
        {
            width = src != null ? src.width : 10f,
            height = src != null ? src.height : 10f,
            bottom = src != null ? src.bottom : 0f,
            material = mat,
        };
        bb.SetVertices(new[] { new Vector2(0f, 0f), new Vector2(1f, 0f), new Vector2(1f, 1f), new Vector2(0f, 1f) });
        bb.SetIndices(new ushort[] { 0, 2, 1, 0, 3, 2 });
        bb.SetImageTexCoords(new[] { new Vector4(0f, 0f, 1f, 1f) });
        return bb;
    }

    GameObject PrepareTerrainPrefab(GameObject prefab, float windQuality)
    {
        var meshMat = new Material(m_TerrainDumpShader);
        meshMat.SetFloat("_WindQuality", windQuality);

        var bbMat = new Material(m_BillboardDumpShader);
        bbMat.SetFloat("_WindQuality", windQuality);

        foreach (var mr in prefab.GetComponentsInChildren<MeshRenderer>(true))
            mr.sharedMaterials = new[] { meshMat };
        foreach (var br in prefab.GetComponentsInChildren<BillboardRenderer>(true))
        {
            var bbAsset = br.billboard;
            if (bbAsset != null)
            {
                bbAsset.SetVertices(new[] { new Vector2(0f, 0f), new Vector2(1f, 0f), new Vector2(1f, 1f), new Vector2(0f, 1f) });
                bbAsset.SetIndices(new ushort[] { 0, 2, 1, 0, 3, 2 });
                bbAsset.SetImageTexCoords(new[] { new Vector4(0f, 0f, 1f, 1f) });
                bbAsset.material = bbMat;
            }
        }
        return prefab;
    }

    void AddMeshTree(string name, string twin, GameObject asset, int level, int layer, Vector3 at, Quaternion rotation, Vector3 scale, MotionVectorGenerationMode motion)
    {
        var copy = Instantiate(asset.transform.GetChild(level).gameObject, at, rotation);
        copy.name = name;
        copy.layer = layer;
        copy.transform.localScale = scale;
        copy.GetComponent<MeshFilter>().sharedMesh = Quad();
        var renderer = copy.GetComponent<MeshRenderer>();
        renderer.sharedMaterials = new[] { m_Dump };
        renderer.motionVectorGenerationMode = motion;
        m_Targets.Add(new Target { Name = name, Camera = MakeCamera(name, at, layer), History = motion == MotionVectorGenerationMode.Object, Twin = twin });
    }

    void AddBillboardInLodGroup(string name, GameObject asset, int layer, Vector3 localAt, Quaternion localRot, Vector3 localScale, Transform parent, bool lastLodBillboard, bool recordHistory)
    {
        var copy = Instantiate(asset);
        copy.name = name;
        copy.transform.SetParent(parent, false);
        copy.transform.localPosition = localAt;
        copy.transform.localRotation = localRot;
        copy.transform.localScale = localScale;
        foreach (Transform t in copy.GetComponentsInChildren<Transform>(true)) t.gameObject.layer = layer;
        var lod = copy.GetComponent<LODGroup>();
        var bb = copy.GetComponentInChildren<BillboardRenderer>(true);
        bb.billboard = MakeDumpBillboardAsset(bb.billboard, m_BillboardDump);
        bb.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
        if (lod != null)
        {
            lod.lastLODBillboard = lastLodBillboard;
            lod.ForceLOD(lod.lodCount - 1);
        }
        m_Targets.Add(new Target
        {
            Name = name,
            Camera = MakeCamera(name, copy.transform.position, layer, orthoSize: 30f, zDist: 25f),
            History = recordHistory,
            BillboardSubset = true,
            RecordTc1 = true,
            Sentinel = true,
        });
    }

    void AddStandaloneBillboard(string name, GameObject asset, int layer, Vector3 at, Quaternion rotation, Vector3 scale)
    {
        int bbIdx = BillboardLevel(asset);
        var copy = Instantiate(asset.transform.GetChild(bbIdx).gameObject, at, rotation);
        copy.name = name;
        copy.layer = layer;
        copy.transform.localScale = scale;
        var bb = copy.GetComponent<BillboardRenderer>();
        bb.billboard = MakeDumpBillboardAsset(bb.billboard, m_BillboardDump);
        bb.motionVectorGenerationMode = MotionVectorGenerationMode.Object;
        m_Targets.Add(new Target
        {
            Name = name,
            Camera = MakeCamera(name, at, layer, orthoSize: 30f, zDist: 25f),
            History = true,
            BillboardSubset = true,
            RecordTc1 = true,
            Sentinel = true,
        });
    }

    void AddTerrainTree(string name, GameObject prefab, int layer, Vector3 treeWorldPos, float camDist,
        float widthScale, float heightScale, float rotation, float orthoSize, float treeDist, bool billboard, bool noWind)
    {
        var data = new TerrainData();
        data.heightmapResolution = 33;
        data.size = new Vector3(100f, 10f, 100f);
        data.treePrototypes = new[] { new TreePrototype { prefab = prefab, bendFactor = 0f } };
        data.treeInstances = new[]
        {
            new TreeInstance
            {
                position = new Vector3(0.5f, 0f, 0.5f),
                widthScale = widthScale,
                heightScale = heightScale,
                rotation = rotation,
                color = Color.white,
                lightmapColor = Color.white,
                prototypeIndex = 0,
            }
        };
        var go = Terrain.CreateTerrainGameObject(data);
        go.name = name;
        go.layer = layer;
        go.transform.position = treeWorldPos - new Vector3(50f, 0f, 50f);
        var terrain = go.GetComponent<Terrain>();
        terrain.drawHeightmap = false;
        terrain.drawTreesAndFoliage = true;
        terrain.treeDistance = treeDist;
        terrain.treeBillboardDistance = treeDist;
        terrain.treeMaximumFullLODCount = 100;
        var cam = MakeCamera(name, treeWorldPos + new Vector3(0f, 5f, 0f), layer, orthoSize: orthoSize, zDist: camDist);
        m_Targets.Add(new Target
        {
            Name = name,
            Camera = cam,
            History = false,
            BillboardSubset = billboard || noWind,
            RecordTc1 = billboard,
            Terrain = true,
            Sentinel = true,
        });
    }

    Camera MakeCamera(string name, Vector3 at, int layer, float orthoSize = 3f, float zDist = 5f)
    {
        var camera = new GameObject(name + "Camera").AddComponent<Camera>();
        camera.transform.SetPositionAndRotation(at + new Vector3(0f, 0f, -zDist), Quaternion.identity);
        camera.orthographic = true;
        camera.orthographicSize = orthoSize;
        camera.farClipPlane = 1000f;
        camera.cullingMask = 1 << layer;
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = Color.clear;
        camera.targetTexture = m_Target;
        camera.depthTextureMode = DepthTextureMode.Depth | DepthTextureMode.MotionVectors;
        camera.enabled = false;
        return camera;
    }

    void Update()
    {
        if (m_Failed) return;
        m_Frame++;
        if (m_First) return;
        if (m_Frame == 10) m_A = Zone("A", null, WindZoneMode.Directional, 0.6f, Quaternion.Euler(0f, 30f, 0f), Vector3.zero);
        if (m_Frame == 50) m_A.windMain = 1.4f;
        if (m_Frame == 75) m_A.transform.rotation = Quaternion.Euler(0f, 200f, 0f);
        if (m_Frame == 105)
        {
            var mirror = new GameObject("Mirror").transform;
            mirror.SetPositionAndRotation(new Vector3(3f, 0f, 0f), Quaternion.Euler(0f, 70f, 10f));
            mirror.localScale = new Vector3(-1f, 2f, 1f);
            m_B = Zone("B", mirror, WindZoneMode.Directional, 0.3f, Quaternion.Euler(20f, -60f, 0f), Vector3.zero);
        }
        if (m_Frame == 120) m_Far = Zone("Far", null, WindZoneMode.Spherical, 2f, Quaternion.identity, new Vector3(0f, 0f, 500f));
        if (m_Frame == 130)
        {
            m_A.gameObject.SetActive(false);
            m_B.gameObject.SetActive(false);
            m_Far.gameObject.SetActive(false);
        }
        if (m_Frame == 900) m_Again = Zone("Again", null, WindZoneMode.Directional, 0.5f, Quaternion.Euler(0f, -45f, 0f), Vector3.zero);
        if (m_Frame == 1000)
            AddMeshTree("BroadLate", "BroadB", m_BroadOn, FirstMeshLevel(m_BroadOn), 19,
                new Vector3(300f, 0f, 0f), Quaternion.identity, Vector3.one, MotionVectorGenerationMode.Object);
        if (m_Frame == 1010) m_Near = Zone("Near", null, WindZoneMode.Spherical, 1.2f, Quaternion.identity, new Vector3(397f, 0f, -2f), radius: 15f);
        if (m_Frame == 1100) m_Near.transform.position = new Vector3(400f, 0f, 500f);
        if (m_Frame == 1250) m_Again.gameObject.SetActive(false);
    }

    static WindZone Zone(string name, Transform parent, WindZoneMode mode, float main, Quaternion rotation, Vector3 position, float radius = 10f)
    {
        var go = new GameObject("Wind" + name);
        go.transform.SetParent(parent, false);
        go.transform.localPosition = position;
        go.transform.localRotation = rotation;
        var zone = go.AddComponent<WindZone>();
        zone.mode = mode;
        zone.radius = radius;
        zone.windMain = main;
        return zone;
    }

    void LateUpdate()
    {
        if (m_Failed) { EditorApplication.Exit(1); return; }
        bool record = Array.IndexOf(m_First ? k_RecordedFirst : k_Recorded, m_Frame) >= 0;
        string frame = "f" + m_Frame.ToString("000");
        if (record) Rec(frame + "/time", F(Time.time));

        // Sentinels on _ST_WindBranch (index 2) and _ST_WindBranchHistory (index 18) detect draws
        // that skip binding full mesh wind (billboard subset or disabled terrain wind).
        var sentinel = new Vector4(11f, 22f, 33f, 44f);
        var sentinelHistory = new Vector4(55f, 66f, 77f, 88f);

        foreach (var t in m_Targets)
        {
            bool useSentinel = t.Sentinel && (t.Terrain || m_Frame >= 11);
            Shader.SetGlobalVector("_ST_WindBranch", useSentinel ? sentinel : Vector4.zero);
            Shader.SetGlobalVector("_ST_WindBranchHistory", useSentinel ? sentinelHistory : Vector4.zero);
            t.Camera.Render();
            if (!record) continue;
            var prev = RenderTexture.active;
            RenderTexture.active = m_Target;
            m_Read.ReadPixels(new Rect(0, 0, TargetWidth, 1), 0, 0);
            m_Read.Apply();
            RenderTexture.active = prev;

            var vec = m_Read.GetPixel(0, 0);
            m_Vectors[t.Name] = vec;
            if (t.Twin != null)
            {
                bool own = m_Vectors[t.Name] == m_Vectors[t.Twin];
                Rec(frame + "/" + t.Name + "/sameVector", own ? "true" : "false");
                if (!own) continue;
            }
            if (t.BillboardSubset)
            {
                foreach (int idx in new[] { 0, 1, 2, 6 })
                    Rec(frame + "/" + t.Name + "/" + k_Names[idx], V4(m_Read.GetPixel(idx, 0)));
                if (t.History)
                    foreach (int idx in new[] { 16, 17, 18, 22 })
                        Rec(frame + "/" + t.Name + "/" + k_Names[idx], V4(m_Read.GetPixel(idx, 0)));
                if (t.RecordTc1)
                    RecTc1(frame + "/" + t.Name, m_Read.GetPixel(32, 0));
                continue;
            }
            for (int i = 0; i < k_Names.Length; i++)
            {
                if (!t.History && i >= Current) continue;
                if (i == Current - 1 || i == k_Names.Length - 1) continue;
                Rec(frame + "/" + t.Name + "/" + k_Names[i], V4(m_Read.GetPixel(i, 0)));
            }
            if (t.RecordTc1)
                RecTc1(frame + "/" + t.Name, m_Read.GetPixel(32, 0));
        }
        Shader.SetGlobalVector("_ST_WindBranch", Vector4.zero);
        Shader.SetGlobalVector("_ST_WindBranchHistory", Vector4.zero);

        int last = m_First ? LastFrameFirst : LastFrame;
        if (m_Frame < last) return;
        string outDir = Environment.GetEnvironmentVariable("SPEEDTREE7_WIND_OUT");
        if (!string.IsNullOrEmpty(outDir))
        {
            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            Directory.CreateDirectory(outDir);
            File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
        }
        EditorApplication.Exit(0);
    }
}
