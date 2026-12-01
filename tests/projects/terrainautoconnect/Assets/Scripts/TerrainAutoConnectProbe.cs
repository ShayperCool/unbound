using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.TerrainUtils;

public sealed class TerrainAutoConnectSrpAsset : RenderPipelineAsset<TerrainAutoConnectSrp>
{
    protected override RenderPipeline CreatePipeline() => new TerrainAutoConnectSrp();
}

public sealed class TerrainAutoConnectSrp : RenderPipeline
{
    public static Action<ScriptableRenderContext, Camera> OnRender;

    protected override void Render(ScriptableRenderContext context, Camera[] cameras)
    {
        for (int i = 0; i < cameras.Length; i++)
            OnRender?.Invoke(context, cameras[i]);
    }

    protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
    {
        for (int i = 0; i < cameras.Count; i++)
            OnRender?.Invoke(context, cameras[i]);
    }
}

public sealed class TerrainAutoConnectCamCallbacks : MonoBehaviour
{
    public Action OnPreCullCb;
    public Action OnPreRenderCb;
    void OnPreCull() => OnPreCullCb?.Invoke();
    void OnPreRender() => OnPreRenderCb?.Invoke();
}

public sealed class TerrainAutoConnectWillRender : MonoBehaviour
{
    public Action OnWillRenderCb;
    void OnWillRenderObject() => OnWillRenderCb?.Invoke();
}

public sealed class TerrainAutoConnectProbe : MonoBehaviour
{
    const float k_Size = 10f;

    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<GameObject> m_Objects = new List<GameObject>();
    readonly Dictionary<float, TerrainData> m_Data = new Dictionary<float, TerrainData>();
    string m_OutDir;
    Camera m_Cam;
    RenderTexture m_Rt;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("TERRAIN_AUTOCONNECT_OUT")))
            return;
        var go = new GameObject("TerrainAutoConnectProbeRunner");
        go.AddComponent<TerrainAutoConnectProbe>();
    }

    IEnumerator Start()
    {
        m_OutDir = Environment.GetEnvironmentVariable("TERRAIN_AUTOCONNECT_OUT");
        if (string.IsNullOrEmpty(m_OutDir)) yield break;
        Directory.CreateDirectory(m_OutDir);

        var camGo = new GameObject("ProbeCam");
        camGo.transform.position = new Vector3(0f, 30f, -20f);
        camGo.transform.LookAt(Vector3.zero);
        m_Cam = camGo.AddComponent<Camera>();
        m_Rt = new RenderTexture(64, 64, 16);
        m_Cam.targetTexture = m_Rt;

        // 1. Defaults on newly added Terrain component
        {
            var go = new GameObject("DefaultTile");
            var t = go.AddComponent<Terrain>();
            Rec("defaults.allowAutoConnect", t.allowAutoConnect);
            Rec("defaults.groupingID", t.groupingID);
            Rec("defaults.links", Links(t));
            DestroyImmediate(go);
        }

        // 2. Timing: immediate vs SetConnectivityDirty vs Camera.Render vs yield return null
        {
            var west = AddTile("West", 0f, 0f);
            var east = AddTile("East", k_Size, 0f);
            Rec("timing.immediate", PairLinks(west, east));

            Terrain.SetConnectivityDirty();
            Rec("timing.afterDirtyImmediate", PairLinks(west, east));

            m_Cam.Render();
            Rec("timing.afterCamRender", PairLinks(west, east));

            yield return null;
            Rec("timing.afterYield", PairLinks(west, east));
            ClearTiles();
            yield return null;
        }

        // 2b. Timing without explicit Camera.Render (with camera enabled vs camera disabled)
        {
            var west = AddTile("West2", 0f, 0f);
            var east = AddTile("East2", k_Size, 0f);
            Rec("timingNoCam.immediate", PairLinks(west, east));
            yield return null;
            Rec("timingNoCam.afterYield1", PairLinks(west, east));
            Terrain.SetConnectivityDirty();
            Rec("timingNoCam.afterDirtyImmediate", PairLinks(west, east));
            yield return null;
            Rec("timingNoCam.afterDirtyYield", PairLinks(west, east));
            ClearTiles();
            yield return null;
        }

        // 2c. Timing with all cameras disabled (tests whether PlayerLoop vs Camera render triggers AutoConnect)
        {
            m_Cam.enabled = false;
            var west = AddTile("WestNoCam", 0f, 0f);
            var east = AddTile("EastNoCam", k_Size, 0f);
            Terrain.SetConnectivityDirty();
            yield return null;
            Rec("timingCamDisabled.afterYield", PairLinks(west, east));
            m_Cam.enabled = true;
            m_Cam.Render();
            Rec("timingCamDisabled.afterRender", PairLinks(west, east));
            ClearTiles();
            yield return null;
        }

        // 2d. Same-value allowAutoConnect / groupingID setters and terrainData assignment
        {
            var west = AddTile("WestSame", 0f, 0f);
            var east = AddTile("EastSame", k_Size, 0f);
            var manual = AddTile("ManualSame", 0f, 5f * k_Size, autoConnect: false);
            yield return null;
            west.SetNeighbors(manual, null, null, null);
            west.allowAutoConnect = true; // same value
            yield return null;
            Rec("sameSet.allowAutoConnect", Links(west));
            west.groupingID = 0; // same value
            yield return null;
            Rec("sameSet.groupingID", Links(west));
            ClearTiles();
            yield return null;
        }

        // 2e. Assigning terrainData after enable
        {
            var goA = new GameObject("LateDataA");
            goA.transform.position = new Vector3(0f, 0f, 0f);
            var tA = goA.AddComponent<Terrain>();
            tA.allowAutoConnect = true;
            var goB = new GameObject("LateDataB");
            goB.transform.position = new Vector3(k_Size, 0f, 0f);
            var tB = goB.AddComponent<Terrain>();
            tB.allowAutoConnect = true;
            m_Objects.Add(goA);
            m_Objects.Add(goB);
            yield return null;
            Rec("lateData.beforeAssign", PairLinks(tA, tB));
            var td = new TerrainData { heightmapResolution = 33, size = new Vector3(k_Size, 5f, k_Size) };
            tA.terrainData = td;
            tB.terrainData = td;
            yield return null;
            Rec("lateData.afterAssignYield", PairLinks(tA, tB));
            Terrain.SetConnectivityDirty();
            yield return null;
            Rec("lateData.afterDirtyYield", PairLinks(tA, tB));
            ClearTiles();
            DestroyImmediate(td);
            yield return null;
        }

        // 3. Groups and allowAutoConnect opt-out
        {
            var centre = AddTile("Centre", 0f, 0f, group: 1, autoConnect: true);
            var sameGroup = AddTile("SameGroup", k_Size, 0f, group: 1, autoConnect: true);
            var otherGroup = AddTile("OtherGroup", -k_Size, 0f, group: 2, autoConnect: true);
            var optedOut = AddTile("OptedOut", 0f, k_Size, group: 1, autoConnect: false);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("groups.centre", Links(centre));
            Rec("groups.sameGroup", Links(sameGroup));
            Rec("groups.otherGroup", Links(otherGroup));
            Rec("groups.optedOut", Links(optedOut));
            ClearTiles();
            yield return null;
        }

        // 4. 2x2 grid + non-adjacent (gap, diagonal, half-tile shift)
        {
            var sw = AddTile("SW", 0f, 0f);
            var se = AddTile("SE", k_Size, 0f);
            var nw = AddTile("NW", 0f, k_Size);
            var ne = AddTile("NE", k_Size, k_Size);
            var gap = AddTile("Gap", 3f * k_Size + 1f, 0f);
            var diag = AddTile("Diag", -k_Size, -k_Size);
            var shifted = AddTile("Shifted", -k_Size, k_Size * 1.5f);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("grid.sw", Links(sw));
            Rec("grid.se", Links(se));
            Rec("grid.nw", Links(nw));
            Rec("grid.ne", Links(ne));
            Rec("grid.gap", Links(gap));
            Rec("grid.diag", Links(diag));
            Rec("grid.shifted", Links(shifted));
            ClearTiles();
            yield return null;
        }

        // 5. Mixed sizes (grid follows first tile's size)
        {
            var small = AddTile("Small", 0f, 0f, size: k_Size);
            var large = AddTile("Large", k_Size, 0f, size: 2f * k_Size);
            var match = AddTile("Match", -k_Size, 0f, size: k_Size);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("mixedSize.small", Links(small));
            Rec("mixedSize.large", Links(large));
            Rec("mixedSize.match", Links(match));
            ClearTiles();
            yield return null;
        }

        // 6. Overlapping tiles at same position
        {
            var origin = AddTile("Origin", 0f, 0f);
            var first = AddTile("First", k_Size, 0f);
            var second = AddTile("Second", k_Size, 0f);
            var below = AddTile("Below", 0f, -k_Size);
            int warnings = 0;
            Application.LogCallback cb = (cond, stack, type) => { if (type == LogType.Warning) warnings++; };
            Application.logMessageReceived += cb;
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Application.logMessageReceived -= cb;
            Rec("overlap.origin", Links(origin));
            Rec("overlap.first", Links(first));
            Rec("overlap.second", Links(second));
            Rec("overlap.below", Links(below));
            Rec("overlap.warningCount", warnings);
            ClearTiles();
            yield return null;
        }

        // 7. SetNeighbors vs auto-connect interplay
        {
            var west = AddTile("West", 0f, 0f);
            var east = AddTile("East", k_Size, 0f);
            var manual = AddTile("Manual", 0f, 5f * k_Size, autoConnect: false);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("manual.initial", Links(west) + ";" + Links(east) + ";" + Links(manual));

            west.SetNeighbors(manual, null, null, null);
            manual.SetNeighbors(null, null, east, null);
            Rec("manual.afterSetImmediate", Links(west) + ";" + Links(east) + ";" + Links(manual));

            yield return null;
            m_Cam.Render();
            Rec("manual.afterYieldWithoutDirty", Links(west) + ";" + Links(east) + ";" + Links(manual));

            Terrain.SetConnectivityDirty();
            Rec("manual.afterDirtyImmediate", Links(west) + ";" + Links(east) + ";" + Links(manual));
            yield return null;
            m_Cam.Render();
            Rec("manual.afterDirtyYield", Links(west) + ";" + Links(east) + ";" + Links(manual));
            ClearTiles();
            yield return null;
        }

        // 8. Runtime allowAutoConnect & groupingID changes (with and without SetConnectivityDirty)
        {
            var west = AddTile("West", 0f, 0f, group: 0, autoConnect: true);
            var east = AddTile("East", k_Size, 0f, group: 0, autoConnect: true);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("prop.initial", PairLinks(west, east));

            east.allowAutoConnect = false;
            Rec("prop.autoOffImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("prop.autoOffAfterYield", PairLinks(west, east));
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("prop.autoOffAfterDirtyYield", PairLinks(west, east));

            east.allowAutoConnect = true;
            Rec("prop.autoOnImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("prop.autoOnAfterYield", PairLinks(west, east));
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("prop.autoOnAfterDirtyYield", PairLinks(west, east));

            east.groupingID = 7;
            Rec("prop.groupChangeImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("prop.groupChangeAfterYield", PairLinks(west, east));
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("prop.groupChangeAfterDirtyYield", PairLinks(west, east));

            ClearTiles();
            yield return null;
        }

        // 9. Lifecycle: enabled, SetActive, transform move, DestroyImmediate
        {
            var west = AddTile("West", 0f, 0f);
            var east = AddTile("East", k_Size, 0f);
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("life.initial", PairLinks(west, east));

            east.enabled = false;
            Rec("life.disableImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("life.disableAfterYield", PairLinks(west, east));

            east.enabled = true;
            Rec("life.enableImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("life.enableAfterYield", PairLinks(west, east));

            east.gameObject.SetActive(false);
            Rec("life.inactiveImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("life.inactiveAfterYield", PairLinks(west, east));

            east.gameObject.SetActive(true);
            Rec("life.activeImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("life.activeAfterYield", PairLinks(west, east));

            east.transform.position = new Vector3(0f, 0f, k_Size);
            Rec("life.moveImmediate", PairLinks(west, east));
            yield return null;
            m_Cam.Render();
            Rec("life.moveAfterYield", PairLinks(west, east));
            Terrain.SetConnectivityDirty();
            yield return null;
            m_Cam.Render();
            Rec("life.moveAfterDirtyYield", PairLinks(west, east));

            DestroyImmediate(west.gameObject);
            Rec("life.destroyImmediate", Links(east));
            yield return null;
            m_Cam.Render();
            Rec("life.destroyAfterYield", Links(east));

            ClearTiles();
            yield return null;
        }

        // 10. Explicit TerrainUtility.AutoConnect() in the same frame
        {
            var a = AddTile("ExplicitA", 0f, 0f);
            var b = AddTile("ExplicitB", k_Size, 0f);
            Rec("explicit.before", PairLinks(a, b));
            TerrainUtility.AutoConnect();
            Rec("explicit.after", PairLinks(a, b));
            ClearTiles();
            yield return null;
        }

        // 11. SetNeighbors while connectivity is dirty (before first render)
        {
            var west = AddTile("DirtyWest", 0f, 0f);
            var east = AddTile("DirtyEast", k_Size, 0f);
            var manual = AddTile("DirtyManual", 0f, 5f * k_Size, autoConnect: false);
            west.SetNeighbors(manual, null, null, null);
            Rec("dirtySetNeighbors.immediate", Links(west) + ";" + Links(east));
            m_Cam.Render();
            Rec("dirtySetNeighbors.afterRender", Links(west) + ";" + Links(east));
            ClearTiles();
            yield return null;
        }

        // 12. Built-in RP callback ordering (OnPreCull vs OnWillRenderObject vs OnPreRender)
        {
            var camCb = camGo.AddComponent<TerrainAutoConnectCamCallbacks>();
            var markerGo = GameObject.CreatePrimitive(PrimitiveType.Cube);
            markerGo.transform.position = Vector3.zero;
            var willCb = markerGo.AddComponent<TerrainAutoConnectWillRender>();

            var west = AddTile("CbWest", 0f, 0f);
            var east = AddTile("CbEast", k_Size, 0f);
            string preCull = "none", willRender = "none", preRender = "none";
            camCb.OnPreCullCb = () => { if (preCull == "none") preCull = PairLinks(west, east); };
            willCb.OnWillRenderCb = () => { if (willRender == "none") willRender = PairLinks(west, east); };
            camCb.OnPreRenderCb = () => { if (preRender == "none") preRender = PairLinks(west, east); };
            m_Cam.Render();
            Rec("cbOrder.onPreCull", preCull);
            Rec("cbOrder.onWillRender", willRender);
            Rec("cbOrder.onPreRender", preRender);
            Rec("cbOrder.afterRender", PairLinks(west, east));

            camCb.OnPreCullCb = null;
            willCb.OnWillRenderCb = null;
            camCb.OnPreRenderCb = null;
            DestroyImmediate(markerGo);
            DestroyImmediate(camCb);
            ClearTiles();
            yield return null;
        }

        // 13. Custom SRP auto-connect timing (before Cull, after Cull, after Submit)
        {
            var prevRp = GraphicsSettings.defaultRenderPipeline;
            var srpAsset = ScriptableObject.CreateInstance<TerrainAutoConnectSrpAsset>();
            GraphicsSettings.defaultRenderPipeline = srpAsset;

            var west = AddTile("SrpWest", 0f, 0f);
            var east = AddTile("SrpEast", k_Size, 0f);
            string beforeCull = "none", afterCull = "none", afterSubmit = "none";
            TerrainAutoConnectSrp.OnRender = (ctx, cam) =>
            {
                if (cam != m_Cam) return;
                beforeCull = PairLinks(west, east);
                if (cam.TryGetCullingParameters(out var p))
                    ctx.Cull(ref p);
                afterCull = PairLinks(west, east);
                ctx.Submit();
                afterSubmit = PairLinks(west, east);
            };
            m_Cam.Render();
            TerrainAutoConnectSrp.OnRender = null;
            Rec("srp.beforeCull", beforeCull);
            Rec("srp.afterCull", afterCull);
            Rec("srp.afterSubmit", afterSubmit);
            Rec("srp.afterRender", PairLinks(west, east));

            // Also test SRP render WITHOUT calling Cull()
            ClearTiles();
            var west2 = AddTile("SrpNoCullW", 0f, 0f);
            var east2 = AddTile("SrpNoCullE", k_Size, 0f);
            string noCullInRender = "none";
            TerrainAutoConnectSrp.OnRender = (ctx, cam) =>
            {
                if (cam != m_Cam) return;
                noCullInRender = PairLinks(west2, east2);
                ctx.Submit();
            };
            m_Cam.Render();
            TerrainAutoConnectSrp.OnRender = null;
            Rec("srp.noCullInRender", noCullInRender);
            Rec("srp.noCullAfterRender", PairLinks(west2, east2));

            GraphicsSettings.defaultRenderPipeline = prevRp;
            DestroyImmediate(srpAsset);
            ClearTiles();
        }

        m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(m_OutDir, "values.jsonl"), m_Out.ToString());

        DestroyImmediate(camGo);
        DestroyImmediate(m_Rt);

#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    Terrain AddTile(string name, float x, float z, int group = 0, bool autoConnect = true, float size = k_Size)
    {
        if (!m_Data.TryGetValue(size, out var data))
        {
            data = new TerrainData { heightmapResolution = 33, size = new Vector3(size, 5f, size) };
            m_Data[size] = data;
        }
        var go = new GameObject(name);
        go.transform.position = new Vector3(x, 0f, z);
        m_Objects.Add(go);
        var terrain = go.AddComponent<Terrain>();
        terrain.groupingID = group;
        terrain.allowAutoConnect = autoConnect;
        terrain.terrainData = data;
        return terrain;
    }

    void ClearTiles()
    {
        foreach (var go in m_Objects)
            if (go != null) DestroyImmediate(go);
        m_Objects.Clear();
    }

    static string NameOrNull(Terrain t) => t == null ? "-" : t.name;

    static string Links(Terrain t) =>
        $"{NameOrNull(t.leftNeighbor)},{NameOrNull(t.topNeighbor)},{NameOrNull(t.rightNeighbor)},{NameOrNull(t.bottomNeighbor)}";

    static string PairLinks(Terrain a, Terrain b) => Links(a) + "|" + Links(b);

    void Rec(string key, bool v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(v ? "true" : "false").Append("}\n");

    void Rec(string key, int v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(v).Append("}\n");

    void Rec(string key, string v) =>
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":\"").Append(v.Replace("\\", "\\\\").Replace("\"", "\\\"")).Append("\"}\n");
}
