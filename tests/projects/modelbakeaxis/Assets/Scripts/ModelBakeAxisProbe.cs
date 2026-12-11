using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;

/// <summary>
/// Records hierarchy transforms, mesh geometry (vertices, normals, tangents, triangles, bounds,
/// bindposes, bone weights, blend shape frames), SkinnedMeshRenderer state (bones, rootBone,
/// localBounds, weights, BakeMesh), and AnimationClip statistics and sampled poses/deformations
/// for FBX models with bakeAxisConversion 0 vs 1.
/// Writes values.jsonl into $MODEL_BAKE_AXIS_OUT (tests/value_probe.py).
/// </summary>
public class ModelBakeAxisProbe : MonoBehaviour
{
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;
    readonly StringBuilder output = new StringBuilder();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Bootstrap() => new GameObject("ModelBakeAxisProbe").AddComponent<ModelBakeAxisProbe>();

    static string Q(string s) => "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
    static string F(float v) => (v == 0f ? 0f : v).ToString("R", Inv);
    static string L<T>(IEnumerable<T> items, Func<T, string> f) => "[" + string.Join(",", items.Select(f)) + "]";
    static string V3(Vector3 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)}]";
    static string V4(Vector4 v) => $"[{F(v.x)},{F(v.y)},{F(v.z)},{F(v.w)}]";
    static string Quat(Quaternion q) => $"[{F(q.x)},{F(q.y)},{F(q.z)},{F(q.w)}]";
    static string Mat4(Matrix4x4 m) => "[" + string.Join(",", Enumerable.Range(0, 16).Select(i => F(m[i]))) + "]";

    void Add(string k, string jsonValue) =>
        output.Append("{\"k\":").Append(Q(k)).Append(",\"v\":").Append(jsonValue).Append("}\n");

    static string PathOf(Transform t, Transform root) =>
        t == root ? "." : (t.parent == root ? t.name : PathOf(t.parent, root) + "/" + t.name);

    void Start()
    {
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
                Add(k + "/localPosition", V3(t.localPosition));
                Add(k + "/localRotation", Quat(t.localRotation));
                Add(k + "/localScale", V3(t.localScale));
                Add(k + "/localBasis", L(new[] { Vector3.right, Vector3.up, Vector3.forward }, v => V3(t.localRotation * v)));
                Add(k + "/worldPosition", V3(t.position));
                Add(k + "/worldBasis", L(new[] { Vector3.right, Vector3.up, Vector3.forward }, v => V3(t.TransformVector(v))));

                var filter = t.GetComponent<MeshFilter>();
                var skinned = t.GetComponent<SkinnedMeshRenderer>();
                var mesh = filter != null ? filter.sharedMesh : (skinned != null ? skinned.sharedMesh : null);
                if (mesh == null) continue;

                Add(k + "/vertices", L(mesh.vertices, V3));
                Add(k + "/normals", L(mesh.normals, V3));
                Add(k + "/tangents", L(mesh.tangents, V4));
                Add(k + "/indices", L(mesh.triangles, i => i.ToString(Inv)));
                Add(k + "/meshBounds", "[" + V3(mesh.bounds.center) + "," + V3(mesh.bounds.extents) + "]");
                if (filter != null)
                    Add(k + "/worldVertices", L(mesh.vertices, v => V3(t.TransformPoint(v))));

                if (skinned == null) continue;

                Add(k + "/rootBone", skinned.rootBone == null ? "null" : Q(PathOf(skinned.rootBone, root)));
                Add(k + "/bones", L(skinned.bones, b => b == null ? "null" : Q(PathOf(b, root))));
                Add(k + "/bindposes", L(mesh.bindposes, Mat4));
                Add(k + "/boneWeights", L(mesh.boneWeights, bw =>
                    $"[{bw.boneIndex0},{bw.boneIndex1},{bw.boneIndex2},{bw.boneIndex3},{F(bw.weight0)},{F(bw.weight1)},{F(bw.weight2)},{F(bw.weight3)}]"));
                Add(k + "/updateWhenOffscreen", skinned.updateWhenOffscreen ? "true" : "false");
                if (!skinned.updateWhenOffscreen)
                    Add(k + "/localBounds", "[" + V3(skinned.localBounds.center) + "," + V3(skinned.localBounds.extents) + "]");

                Add(k + "/blendShapeCount", mesh.blendShapeCount.ToString(Inv));
                if (mesh.blendShapeCount > 0)
                {
                    Add(k + "/blendShapeWeights", L(Enumerable.Range(0, mesh.blendShapeCount),
                        i => F(skinned.GetBlendShapeWeight(i))));
                    for (int s = 0; s < mesh.blendShapeCount; s++)
                    {
                        string sKey = $"{k}/shape/{s}";
                        Add(sKey + "/name", Q(mesh.GetBlendShapeName(s)));
                        int fc = mesh.GetBlendShapeFrameCount(s);
                        Add(sKey + "/frameCount", fc.ToString(Inv));
                        for (int fi = 0; fi < fc; fi++)
                        {
                            var dv = new Vector3[mesh.vertexCount];
                            var dn = new Vector3[mesh.vertexCount];
                            var dt = new Vector3[mesh.vertexCount];
                            mesh.GetBlendShapeFrameVertices(s, fi, dv, dn, dt);
                            string fKey = $"{sKey}/frame/{fi}";
                            Add(fKey + "/weight", F(mesh.GetBlendShapeFrameWeight(s, fi)));
                            Add(fKey + "/deltaVertices", L(dv, V3));
                            Add(fKey + "/deltaNormals", L(dn, V3));
                            Add(fKey + "/deltaTangents", L(dt, V3));
                        }
                    }
                }

                var baked = new Mesh();
                skinned.BakeMesh(baked);
                Add(k + "/bakedVertices", L(baked.vertices, V3));
                DestroyImmediate(baked);
            }

            var clips = Resources.LoadAll<AnimationClip>("Models/" + model.name)
                .Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                .OrderBy(c => c.name, StringComparer.Ordinal)
                .ToArray();
            Add(model.name + "/clipCount", clips.Length.ToString(Inv));

            var sampleTimes = new[] { 0f, 0.25f, 0.5f, 0.75f, 1f };
            var skinRenderers = instance.GetComponentsInChildren<SkinnedMeshRenderer>(true);

            foreach (var clip in clips)
            {
                string cKey = $"{model.name}/clip/{clip.name}";
                Add(cKey + "/length", F(clip.length));
                Add(cKey + "/frameRate", F(clip.frameRate));
                Add(cKey + "/hasMotionCurves", clip.hasMotionCurves ? "true" : "false");
                Add(cKey + "/hasRootCurves", clip.hasRootCurves ? "true" : "false");
                Add(cKey + "/averageSpeed", V3(clip.averageSpeed));

                foreach (float time in sampleTimes)
                {
                    clip.SampleAnimation(instance, time);
                    string tPrefix = $"{cKey}@{F(time)}";
                    foreach (var t in transforms)
                    {
                        string tk = $"{tPrefix}/{PathOf(t, root)}";
                        Add(tk + "/localPosition", V3(t.localPosition));
                        Add(tk + "/localScale", V3(t.localScale));
                        Add(tk + "/localBasis", L(new[] { Vector3.right, Vector3.up, Vector3.forward }, v => V3(t.localRotation * v)));
                    }
                    foreach (var sr in skinRenderers)
                    {
                        string sk = $"{tPrefix}/{PathOf(sr.transform, root)}";
                        var sm = sr.sharedMesh;
                        if (sm != null && sm.blendShapeCount > 0)
                        {
                            Add(sk + "/blendShapeWeights", L(Enumerable.Range(0, sm.blendShapeCount),
                                i => F(sr.GetBlendShapeWeight(i))));
                        }
                        if (time == 0.5f || time == 1f)
                        {
                            var baked = new Mesh();
                            sr.BakeMesh(baked);
                            Add(sk + "/bakedVertices", L(baked.vertices, V3));
                            DestroyImmediate(baked);
                        }
                    }
                }
            }

            DestroyImmediate(instance);
        }

        output.Append("{\"k\":\"complete\",\"v\":true}\n");
        var dir = Environment.GetEnvironmentVariable("MODEL_BAKE_AXIS_OUT");
        Directory.CreateDirectory(dir);
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), output.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
