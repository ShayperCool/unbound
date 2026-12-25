using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;

/// <summary>
/// Records SkinnedMeshRenderer bones, rootBone, localBounds, Mesh bindposes and boneWeights,
/// BakeMesh deformation, and posed unpacked-prefab GPU pixel readback (4x4 tile RGB means plus
/// PNG snapshot) across ModelImporter meshes.optimizeBones and rootBone selection controls.
/// Writes values.jsonl and unpacked_posed.png into $MODEL_BONE_ORDER_OUT (tests/value_probe.py).
/// </summary>
public class ModelBoneOrderProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder output = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Bootstrap() => new GameObject("ModelBoneOrderProbe").AddComponent<ModelBoneOrderProbe>();

    static string Q(string s) => "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
    static string F(float v) => (v == 0f ? 0f : v).ToString("R", Inv);
    static string L<T>(IEnumerable<T> items, Func<T, string> f) => "[" + string.Join(",", items.Select(f)) + "]";
    static string V3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";
    static string Mat4(Matrix4x4 m) => "[" + string.Join(",", Enumerable.Range(0, 16).Select(i => F(m[i]))) + "]";

    void Add(string k, string jsonValue) =>
        output.Append("{\"k\":").Append(Q(k)).Append(",\"v\":").Append(jsonValue).Append("}\n");

    static string PathOf(Transform t, Transform root) =>
        t == root ? "." : (t.parent == root ? t.name : PathOf(t.parent, root) + "/" + t.name);

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable("MODEL_BONE_ORDER_OUT");
        Directory.CreateDirectory(dir);

        var models = Resources.LoadAll<GameObject>("Models")
            .OrderBy(m => m.name, StringComparer.Ordinal)
            .ToArray();
        Add("modelCount", models.Length.ToString(Inv));

        foreach (var model in models)
        {
            var instance = Instantiate(model);
            var root = instance.transform;
            var transforms = instance.GetComponentsInChildren<Transform>(true);
            Add(model.name + "/nodes", L(transforms.Select(t => PathOf(t, root)), Q));

            foreach (var t in transforms)
            {
                var k = model.name + "/" + PathOf(t, root);
                var filter = t.GetComponent<MeshFilter>();
                var skinned = t.GetComponent<SkinnedMeshRenderer>();
                if (filter != null)
                {
                    Add(k + "/rendererKind", Q("MeshRenderer"));
                    var mesh = filter.sharedMesh;
                    if (mesh != null)
                    {
                        Add(k + "/vertexCount", mesh.vertexCount.ToString(Inv));
                        Add(k + "/bindposeCount", mesh.bindposes.Length.ToString(Inv));
                    }
                    continue;
                }
                if (skinned == null) continue;

                Add(k + "/rendererKind", Q("SkinnedMeshRenderer"));
                var sm = skinned.sharedMesh;
                Add(k + "/rootBone", skinned.rootBone == null ? "null" : Q(PathOf(skinned.rootBone, root)));
                Add(k + "/bones", L(skinned.bones, b => b == null ? "null" : Q(PathOf(b, root))));
                Add(k + "/localBounds", "[" + V3(skinned.localBounds.center) + "," + V3(skinned.localBounds.extents) + "]");

                if (sm != null)
                {
                    Add(k + "/bindposes", L(sm.bindposes, Mat4));
                    Add(k + "/boneWeights", L(sm.boneWeights, bw =>
                        $"[{bw.boneIndex0},{bw.boneIndex1},{bw.boneIndex2},{bw.boneIndex3},{F(bw.weight0)},{F(bw.weight1)},{F(bw.weight2)},{F(bw.weight3)}]"));
                }

                var baked = new Mesh();
                skinned.BakeMesh(baked);
                Add(k + "/bakedVertices", L(baked.vertices, V3));
                DestroyImmediate(baked);
            }

            DestroyImmediate(instance);
        }

        // Unpacked multi-mesh prefab referencing MultiSubset_OptOff submeshes under an explicit pose.
        var unpackedAsset = Resources.Load<GameObject>("UnpackedMultiMesh");
        Add("unpacked/loaded", unpackedAsset != null ? "true" : "false");
        if (unpackedAsset != null)
        {
            var unpacked = Instantiate(unpackedAsset);
            var uRoot = unpacked.transform;
            var spine = uRoot.Find("Hips/Spine");
            var head = uRoot.Find("Hips/Spine/Head");
            var legL = uRoot.Find("Hips/LegL");
            if (spine != null) spine.localRotation = Quaternion.Euler(0f, 0f, 35f);
            if (head != null) head.localRotation = Quaternion.Euler(0f, 0f, -25f);
            if (legL != null)
            {
                legL.localPosition += new Vector3(0.4f, 0.3f, 0f);
                legL.localRotation = Quaternion.Euler(0f, 0f, 40f);
            }

            var partA = uRoot.Find("PartA")?.GetComponent<SkinnedMeshRenderer>();
            var partB = uRoot.Find("PartB")?.GetComponent<SkinnedMeshRenderer>();
            foreach (var pair in new[] { ("PartA", partA, Color.red), ("PartB", partB, Color.green) })
            {
                var name = pair.Item1;
                var sr = pair.Item2;
                Add("unpacked/" + name + "/hasMesh", (sr != null && sr.sharedMesh != null) ? "true" : "false");
                if (sr == null || sr.sharedMesh == null) continue;

                Add("unpacked/" + name + "/bones", L(sr.bones, b => b == null ? "null" : Q(PathOf(b, uRoot))));
                Add("unpacked/" + name + "/bindposeCount", sr.sharedMesh.bindposes.Length.ToString(Inv));

                var baked = new Mesh();
                sr.BakeMesh(baked);
                Add("unpacked/" + name + "/bakedVertices", L(baked.vertices, V3));
                DestroyImmediate(baked);

                var mat = new Material(Shader.Find("Unlit/Color"));
                mat.color = pair.Item3;
                sr.sharedMaterial = mat;
            }

            // Headless GPU pixel readback of the posed unpacked prefab.
            const int size = 64;
            var rt = new RenderTexture(size, size, 24, RenderTextureFormat.ARGB32);
            rt.antiAliasing = 1;
            rt.Create();

            var camGo = new GameObject("ProbeCamera");
            camGo.transform.position = new Vector3(0f, 0.8f, -5f);
            camGo.transform.rotation = Quaternion.identity;
            var cam = camGo.AddComponent<Camera>();
            cam.orthographic = true;
            cam.orthographicSize = 2.2f;
            cam.nearClipPlane = 0.1f;
            cam.farClipPlane = 20f;
            cam.clearFlags = CameraClearFlags.SolidColor;
            cam.backgroundColor = new Color(0.1f, 0.1f, 0.25f, 1f);
            cam.targetTexture = rt;
            cam.Render();

            var prev = RenderTexture.active;
            RenderTexture.active = rt;
            var tex = new Texture2D(size, size, TextureFormat.RGBA32, false);
            tex.ReadPixels(new Rect(0, 0, size, size), 0, 0);
            tex.Apply();
            RenderTexture.active = prev;

            File.WriteAllBytes(Path.Combine(dir, "unpacked_posed.png"), tex.EncodeToPNG());

            var pixels = tex.GetPixels32();
            const int tiles = 4;
            const int tileSize = size / tiles;
            double globalR = 0, globalG = 0, globalB = 0;
            for (int ty = 0; ty < tiles; ty++)
            {
                for (int tx = 0; tx < tiles; tx++)
                {
                    double tr = 0, tg = 0, tb = 0;
                    for (int dy = 0; dy < tileSize; dy++)
                    {
                        for (int dx = 0; dx < tileSize; dx++)
                        {
                            var p = pixels[(ty * tileSize + dy) * size + (tx * tileSize + dx)];
                            tr += p.r;
                            tg += p.g;
                            tb += p.b;
                        }
                    }
                    double n = tileSize * tileSize;
                    globalR += tr;
                    globalG += tg;
                    globalB += tb;
                    Add($"unpacked/renderTile/{tx}_{ty}",
                        $"[{F((float)(tr / n))},{F((float)(tg / n))},{F((float)(tb / n))}]");
                }
            }
            double total = size * size;
            Add("unpacked/renderGlobalRgb",
                $"[{F((float)(globalR / total))},{F((float)(globalG / total))},{F((float)(globalB / total))}]");

            cam.targetTexture = null;
            DestroyImmediate(tex);
            rt.Release();
            DestroyImmediate(rt);
            DestroyImmediate(camGo);
            DestroyImmediate(unpacked);
        }

        output.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), output.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
