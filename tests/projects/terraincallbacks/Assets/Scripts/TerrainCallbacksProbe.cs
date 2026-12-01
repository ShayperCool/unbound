using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

public sealed class TerrainCallbacksProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    readonly List<string> m_Events = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("TerrainCallbacksProbe").AddComponent<TerrainCallbacksProbe>();

    void Record(string key, object value)
    {
        string json = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            float f => f.ToString("R", CultureInfo.InvariantCulture),
            string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
            _ => "\"" + value + "\"",
        };
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(json).Append("}\n");
    }

    static string FmtRect(RectInt r) => $"{r.x},{r.y},{r.width},{r.height}";

    void OnHeightmapChanged(Terrain terrain, RectInt region, bool synched)
    {
        string tName = terrain == null ? "<null>" : terrain.name;
        m_Events.Add($"H:{tName}:{FmtRect(region)}:{(synched ? "1" : "0")}");
    }

    void OnTextureChanged(Terrain terrain, string textureName, RectInt region, bool synched)
    {
        string tName = terrain == null ? "<null>" : terrain.name;
        m_Events.Add($"T:{tName}:{textureName ?? "<null>"}:{FmtRect(region)}:{(synched ? "1" : "0")}");
    }

    void Flush(string key)
    {
        Record(key, string.Join("|", m_Events));
        m_Events.Clear();
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable("TERRAIN_CALLBACKS_OUT") ?? "/tmp/terraincallbacks";
        Directory.CreateDirectory(dir);

        TerrainCallbacks.heightmapChanged += OnHeightmapChanged;
        TerrainCallbacks.textureChanged += OnTextureChanged;
        try
        {
            RunNoUsersCase();
            RunSingleTerrainCase();
            RunMultiTerrainCase();
            RunUnsubscribeCase();
        }
        finally
        {
            TerrainCallbacks.heightmapChanged -= OnHeightmapChanged;
            TerrainCallbacks.textureChanged -= OnTextureChanged;
        }

        Record("complete", true);
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static TerrainData MakeData(int res = 33, int alphaRes = 16)
    {
        var td = new TerrainData
        {
            heightmapResolution = res,
            alphamapResolution = alphaRes,
            size = new Vector3(100f, 30f, 100f),
        };
        var l0 = new TerrainLayer { name = "L0" };
        var l1 = new TerrainLayer { name = "L1" };
        td.terrainLayers = new[] { l0, l1 };
        return td;
    }

    void RunNoUsersCase()
    {
        var td = MakeData();
        m_Events.Clear();

        td.SetHeights(4, 6, new float[3, 5]);
        Flush("noUsers.setHeights");

        td.SetHeightsDelayLOD(2, 3, new float[4, 2]);
        Flush("noUsers.setHeightsDelayLOD");

        td.SyncHeightmap();
        Flush("noUsers.syncHeightmap");

        td.SetHoles(1, 2, new bool[3, 4]);
        Flush("noUsers.setHoles");

        var alpha = new float[2, 3, 2];
        alpha[0, 0, 0] = 1f;
        td.SetAlphamaps(1, 2, alpha);
        Flush("noUsers.setAlphamaps");

        DestroyImmediate(td);
    }

    void RunSingleTerrainCase()
    {
        var td = MakeData();
        var go = new GameObject("T_Single");
        var t = go.AddComponent<Terrain>();
        t.terrainData = td;
        m_Events.Clear();

        // Non-square (height=3, width=5) at (xBase=4, yBase=6)
        td.SetHeights(4, 6, new float[3, 5]);
        Flush("single.setHeights");

        // DelayLOD then SyncHeightmap
        td.SetHeightsDelayLOD(2, 3, new float[4, 2]);
        Flush("single.setHeightsDelayLOD");

        td.SyncHeightmap();
        Flush("single.syncAfterSingleDelay");

        // Clean SyncHeightmap
        td.SyncHeightmap();
        Flush("single.syncWhenClean");

        // Disjoint DelayLOD calls in patch (0,0) then SyncHeightmap
        td.SetHeightsDelayLOD(1, 2, new float[2, 2]);
        td.SetHeightsDelayLOD(10, 12, new float[3, 4]);
        Flush("single.twoDisjointDelayLOD");

        td.SyncHeightmap();
        Flush("single.syncAfterDisjointDelay");

        // DelayLOD in patch (1,1) (x=20,y=20 on res=33) then SyncHeightmap
        td.SetHeightsDelayLOD(20, 20, new float[2, 2]);
        Flush("single.delayPatch11");
        td.SyncHeightmap();
        Flush("single.syncPatch11");

        // DelayLOD spanning patches (0,0)-(1,1) (x=15,y=15,w=3,h=3 on res=33) then SyncHeightmap
        td.SetHeightsDelayLOD(15, 15, new float[3, 3]);
        Flush("single.delaySpanPatches");
        td.SyncHeightmap();
        Flush("single.syncSpanPatches");

        // DirtyHeightmapRegion sync controls
        td.DirtyHeightmapRegion(new RectInt(5, 7, 3, 4), TerrainHeightmapSyncControl.None);
        Flush("single.dirtyHeightNone");
        td.SyncHeightmap();
        Flush("single.syncAfterDirtyHeightNone");

        td.DirtyHeightmapRegion(new RectInt(5, 7, 3, 4), TerrainHeightmapSyncControl.HeightOnly);
        Flush("single.dirtyHeightOnly");
        td.SyncHeightmap();
        Flush("single.syncAfterDirtyHeightOnly");

        td.DirtyHeightmapRegion(new RectInt(5, 7, 3, 4), TerrainHeightmapSyncControl.HeightAndLod);
        Flush("single.dirtyHeightAndLod");

        // Obsolete UpdateDirtyRegion
#pragma warning disable CS0618
        td.UpdateDirtyRegion(3, 4, 2, 5, false);
        Flush("single.updateDirtyFalse");
        td.SyncHeightmap();
        Flush("single.syncAfterUpdateDirtyFalse");
        td.UpdateDirtyRegion(3, 4, 2, 5, true);
        Flush("single.updateDirtyTrue");
        td.SyncHeightmap();
        Flush("single.syncAfterUpdateDirtyTrue");
#pragma warning restore CS0618

        // size and heightmapResolution
        td.size = new Vector3(50f, 20f, 50f);
        Flush("single.setSize");

        td.heightmapResolution = 65;
        Flush("single.setHeightmapResolution");

        // Holes: SetHoles, SetHolesDelayLOD, SyncTexture(HolesTextureName)
        td.SetHoles(2, 3, new bool[4, 5]);
        Flush("single.setHoles");

        td.SetHolesDelayLOD(6, 7, new bool[3, 2]);
        Flush("single.setHolesDelayLOD");

        td.SyncTexture(TerrainData.HolesTextureName);
        Flush("single.syncHoles");

        // Holes DelayLOD in patch (1,1) (x=20,y=20 on holesRes=64)
        td.SetHolesDelayLOD(20, 20, new bool[2, 2]);
        Flush("single.setHolesDelayPatch11");
        td.SyncTexture(TerrainData.HolesTextureName);
        Flush("single.syncHolesPatch11");

        // Clean SyncTexture(HolesTextureName)
        td.SyncTexture(TerrainData.HolesTextureName);
        Flush("single.syncHolesWhenClean");

        // Alphamaps
        var alpha = new float[3, 4, 2];
        for (int y = 0; y < 3; y++)
            for (int x = 0; x < 4; x++)
                alpha[y, x, 0] = 1f;
        td.SetAlphamaps(1, 2, alpha);
        Flush("single.setAlphamaps");

        // DirtyTextureRegion + SyncTexture for alphamap (single & disjoint union)
        td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(3, 5, 4, 2), true);
        Flush("single.dirtyAlphaDelayed");
        td.SyncTexture(TerrainData.AlphamapTextureName);
        Flush("single.syncAlphaAfterDelayed");

        td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(1, 2, 2, 2), true);
        td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(8, 9, 2, 3), true);
        Flush("single.dirtyAlphaDisjoint");
        td.SyncTexture(TerrainData.AlphamapTextureName);
        Flush("single.syncAlphaAfterDisjoint");

        td.DirtyTextureRegion(TerrainData.AlphamapTextureName, new RectInt(1, 1, 2, 3), false);
        Flush("single.dirtyAlphaImmediate");

        // DirtyTextureRegion + SyncTexture for holes
        td.DirtyTextureRegion(TerrainData.HolesTextureName, new RectInt(2, 2, 3, 4), true);
        Flush("single.dirtyHolesDelayed");
        td.SyncTexture(TerrainData.HolesTextureName);
        Flush("single.syncHolesAfterDelayed");

        // Unknown textureName
        try
        {
            td.DirtyTextureRegion("unknownTex", new RectInt(0, 0, 2, 2), false);
            Record("single.dirtyUnknownThrew", false);
        }
        catch (Exception e)
        {
            Record("single.dirtyUnknownThrew", e.GetType().Name);
        }
        Flush("single.dirtyUnknownEvents");

        try
        {
            td.SyncTexture("unknownTex");
            Record("single.syncUnknownThrew", false);
        }
        catch (Exception e)
        {
            Record("single.syncUnknownThrew", e.GetType().Name);
        }
        Flush("single.syncUnknownEvents");

        // SetBaseMapDirty, terrainLayers, alphamapResolution
        td.SetBaseMapDirty();
        Flush("single.setBaseMapDirty");

        td.terrainLayers = new[] { new TerrainLayer { name = "L2" } };
        Flush("single.setTerrainLayers");

        td.alphamapResolution = 32;
        Flush("single.setAlphamapResolution");

        // Zero-size SetHeights
        td.SetHeights(0, 0, new float[0, 0]);
        Flush("single.setHeightsEmpty");

        DestroyImmediate(go);
        DestroyImmediate(td);
    }

    void RunMultiTerrainCase()
    {
        var td = MakeData();
        var goA = new GameObject("T_Active");
        var tA = goA.AddComponent<Terrain>();
        tA.terrainData = td;

        var goD = new GameObject("T_Disabled");
        var tD = goD.AddComponent<Terrain>();
        tD.terrainData = td;
        tD.enabled = false;

        var goI = new GameObject("T_Inactive");
        var tI = goI.AddComponent<Terrain>();
        tI.terrainData = td;
        goI.SetActive(false);

        var goB = new GameObject("T_Active2");
        var tB = goB.AddComponent<Terrain>();
        tB.terrainData = td;

        m_Events.Clear();

        td.SetHeights(1, 2, new float[2, 3]);
        Flush("multi.setHeights");

        td.SetAlphamaps(2, 1, new float[2, 2, 2]);
        Flush("multi.setAlphamaps");

        DestroyImmediate(goB);
        DestroyImmediate(goI);
        DestroyImmediate(goD);
        DestroyImmediate(goA);
        DestroyImmediate(td);
    }

    void RunUnsubscribeCase()
    {
        var td = MakeData();
        var go = new GameObject("T_Unsub");
        var t = go.AddComponent<Terrain>();
        t.terrainData = td;
        m_Events.Clear();

        TerrainCallbacks.heightmapChanged -= OnHeightmapChanged;
        TerrainCallbacks.textureChanged -= OnTextureChanged;
        td.SetHeights(0, 0, new float[2, 2]);
        td.SetAlphamaps(0, 0, new float[2, 2, 2]);
        Flush("unsub.afterRemove");

        TerrainCallbacks.heightmapChanged += OnHeightmapChanged;
        TerrainCallbacks.textureChanged += OnTextureChanged;
        DestroyImmediate(go);
        DestroyImmediate(td);
    }
}
