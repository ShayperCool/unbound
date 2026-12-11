using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Writes values.jsonl into $MODEL_DUP_SPLIT_OUT (tests/value_probe.py): hierarchy order, unique
/// node names, GameObject and Mesh file IDs under nodeNameCollisionStrategy 0/1 and legacy metas,
/// plus vertex counts, normals, tangents, and vertex colors for calculated-normal/tangent meshes.
/// </summary>
public class ModelDupSplitProbe : MonoBehaviour
{
    static StreamWriter output;
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    static void Row(string key, string value) =>
        output.Write("{\"k\":\"" + key + "\",\"v\":\"" + value + "\"}\n");

    static string F(float v)
    {
        if (Mathf.Abs(v) < 0.00005f) v = 0f;
        return v.ToString("F4", Inv);
    }

    static string V3(Vector3 v) => $"{F(v.x)},{F(v.y)},{F(v.z)}";
    static string V4(Vector4 v) => $"{F(v.x)},{F(v.y)},{F(v.z)},{F(v.w)}";
    static string C32(Color32 c) => $"{c.r},{c.g},{c.b},{c.a}";

    static void WalkHierarchy(string model, Transform t, string prefix, List<string> order, bool dumpGeometry)
    {
        string path = prefix == "" ? "." : prefix;
        order.Add(path);
        AssetDatabase.TryGetGUIDAndLocalFileIdentifier(t.gameObject, out _, out long goFid);
        var key = $"node/{model}/{path}";
        Row(key + "/goFid", goFid.ToString(Inv));
        Row(key + "/pos", V3(t.localPosition));

        var mf = t.GetComponent<MeshFilter>();
        if (mf != null && mf.sharedMesh != null)
        {
            var mesh = mf.sharedMesh;
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(mesh, out _, out long mFid);
            Row(key + "/mesh", $"{mesh.name} fid={mFid} verts={mesh.vertexCount} tris={mesh.triangles.Length / 3}");
            if (dumpGeometry)
            {
                var verts = mesh.vertices;
                var norms = mesh.normals;
                var tangs = mesh.tangents;
                var cols = mesh.colors32;
                Row(key + "/counts", $"v={verts.Length} n={norms.Length} t={tangs.Length} c={cols.Length}");
                for (int i = 0; i < verts.Length; i++)
                {
                    string n = i < norms.Length ? V3(norms[i]) : "-";
                    string tg = i < tangs.Length ? V4(tangs[i]) : "-";
                    string c = i < cols.Length ? C32(cols[i]) : "-";
                    Row($"{key}/v{i}", $"p=({V3(verts[i])}) n=({n}) t=({tg}) c=({c})");
                }
            }
        }

        for (int i = 0; i < t.childCount; i++)
        {
            var child = t.GetChild(i);
            string childPath = prefix == "" ? child.name : prefix + "/" + child.name;
            WalkHierarchy(model, child, childPath, order, dumpGeometry);
        }
    }

    static void ProbeModel(string model, bool dumpGeometry)
    {
        var path = "Assets/Models/" + model + ".fbx";
        var root = AssetDatabase.LoadAssetAtPath<GameObject>(path);
        var order = new List<string>();
        WalkHierarchy(model, root.transform, "", order, dumpGeometry);
        Row("order/" + model, string.Join(",", order));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        var dir = Environment.GetEnvironmentVariable("MODEL_DUP_SPLIT_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        try
        {
            Directory.CreateDirectory(dir);
            using (output = new StreamWriter(Path.Combine(dir, "values.jsonl")))
            {
                ProbeModel("CrossLocalSorted", false);
                ProbeModel("CrossLocalUnsorted", false);
                ProbeModel("CrossGlobalSorted", false);
                ProbeModel("CrossLegacyMeta", false);
                ProbeModel("CrossVer21201Override", false);
                ProbeModel("CrossVer21202Default", false);
                ProbeModel("SingleCollideGlobal", false);
                ProbeModel("SingleCollideLocal", false);
                ProbeModel("EmptyNameGlobal", false);
                ProbeModel("EmptyNameLocal", false);
                ProbeModel("SplitCalc", true);
                ProbeModel("SplitBentHard", true);
                ProbeModel("SplitBentSmooth", true);
                output.Write("{\"k\":\"complete\",\"v\":true}\n");
            }
            EditorApplication.Exit(0);
        }
        catch (Exception exception)
        {
            Debug.LogException(exception);
            EditorApplication.Exit(1);
        }
    }
}
