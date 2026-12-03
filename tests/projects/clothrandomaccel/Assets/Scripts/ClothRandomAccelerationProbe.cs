using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

public class ClothRandomAccelerationProbe : MonoBehaviour
{
    const int N = 8;
    const int CenterIdx = 4 * (N + 1) + 4;
    const int BottomIdx = 8 * (N + 1) + 4;

    readonly StringBuilder m_Out = new StringBuilder();
    Material m_Material;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("ClothRandomAccelerationProbe").AddComponent<ClothRandomAccelerationProbe>();

    void Record(string key, object value)
    {
        string jsonVal = value switch
        {
            null => "null",
            bool b => b ? "true" : "false",
            int i => i.ToString(CultureInfo.InvariantCulture),
            float f => float.IsNaN(f) ? "\"NaN\"" : f.ToString("R", CultureInfo.InvariantCulture),
            double d => d.ToString("R", CultureInfo.InvariantCulture),
            string s => "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"",
            _ => "\"" + value + "\"",
        };
        m_Out.Append("{\"k\":\"").Append(key).Append("\",\"v\":").Append(jsonVal).Append("}\n");
    }

    void RecordVec(string prefix, Vector3 v)
    {
        Record(prefix + ".x", v.x);
        Record(prefix + ".y", v.y);
        Record(prefix + ".z", v.z);
    }

    static Mesh MakeHangingGrid()
    {
        var verts = new List<Vector3>((N + 1) * (N + 1));
        for (int j = 0; j <= N; j++)
            for (int i = 0; i <= N; i++)
                verts.Add(new Vector3(i / (float)N - 0.5f, -j / (float)N, 0f));
        var tris = new List<int>(N * N * 6);
        for (int j = 0; j < N; j++)
            for (int i = 0; i < N; i++)
            {
                int a = j * (N + 1) + i, b = a + 1, c = a + N + 1, d = c + 1;
                tris.AddRange(new[] { a, c, b, b, c, d });
            }
        var mesh = new Mesh { name = "hanging" };
        mesh.SetVertices(verts);
        mesh.SetTriangles(tris, 0);
        mesh.RecalculateNormals();
        mesh.RecalculateBounds();
        return mesh;
    }

    Cloth MakeCloth(string name, Vector3 pos, Quaternion rot)
    {
        var go = new GameObject(name);
        go.transform.SetPositionAndRotation(pos, rot);
        var smr = go.AddComponent<SkinnedMeshRenderer>();
        smr.sharedMesh = MakeHangingGrid();
        smr.sharedMaterial = m_Material;
        smr.updateWhenOffscreen = true;
        var cloth = go.AddComponent<Cloth>();
        var co = cloth.coefficients;
        for (int i = 0; i <= N; i++) co[i].maxDistance = 0f;
        cloth.coefficients = co;
        return cloth;
    }

    IEnumerator Start()
    {
        var dir = Environment.GetEnvironmentVariable("CLOTH_RANDOMACCEL_OUT") ?? "/tmp/clothrandomaccel";
        Directory.CreateDirectory(dir);
        float origFixedDt = Time.fixedDeltaTime;
        // Power-of-two fixed step (exact in float32 and float64) so every frame runs one FixedUpdate.
        Time.fixedDeltaTime = 1f / 64f;
        Time.captureDeltaTime = Time.fixedDeltaTime;
        yield return new WaitForFixedUpdate();
        yield return null;
        m_Material = new Material(Shader.Find("Standard"));

        // 1. Random acceleration only (useGravity = false) + UnityEngine.Random isolation check.
        {
            UnityEngine.Random.InitState(777);
            float expectedNext = UnityEngine.Random.value;
            UnityEngine.Random.InitState(777);

            var c = MakeCloth("random_only", new Vector3(0f, 2f, 0f), Quaternion.identity);
            c.useGravity = false;
            c.externalAcceleration = Vector3.zero;
            c.randomAcceleration = new Vector3(10f, 5f, 8f);
            int[] frames = { 1, 2, 3, 5, 10, 20 };
            for (int f = 1; f <= 20; f++)
            {
                yield return null;
                if (Array.IndexOf(frames, f) >= 0)
                {
                    var v = c.vertices;
                    RecordVec($"random_only.f{f}.center", v[CenterIdx]);
                    RecordVec($"random_only.f{f}.bottom", v[BottomIdx]);
                }
            }
            float afterNext = UnityEngine.Random.value;
            Record("random_only.unity_random_untouched", Mathf.Approximately(expectedNext, afterNext));
            Destroy(c.gameObject);
            yield return null;
        }

        // 2. Random + external + gravity.
        {
            var c = MakeCloth("random_plus_external", new Vector3(0f, 2f, 0f), Quaternion.identity);
            c.useGravity = true;
            c.externalAcceleration = new Vector3(4f, 0f, -3f);
            c.randomAcceleration = new Vector3(6f, 2f, 5f);
            int[] frames = { 1, 5, 10, 20 };
            for (int f = 1; f <= 20; f++)
            {
                yield return null;
                if (Array.IndexOf(frames, f) >= 0)
                {
                    var v = c.vertices;
                    RecordVec($"random_plus_external.f{f}.center", v[CenterIdx]);
                    RecordVec($"random_plus_external.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(c.gameObject);
            yield return null;
        }

        // 3. Rotated cloth frame (90 deg Y): local-space particle acceleration transform.
        {
            var c = MakeCloth("rotated_frame", new Vector3(0f, 2f, 0f), Quaternion.Euler(0f, 90f, 0f));
            c.useGravity = false;
            c.externalAcceleration = new Vector3(0f, 0f, 5f);
            c.randomAcceleration = new Vector3(4f, 2f, 6f);
            int[] frames = { 1, 5, 10 };
            for (int f = 1; f <= 10; f++)
            {
                yield return null;
                if (Array.IndexOf(frames, f) >= 0)
                {
                    var v = c.vertices;
                    RecordVec($"rotated_frame.f{f}.center", v[CenterIdx]);
                    RecordVec($"rotated_frame.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(c.gameObject);
            yield return null;
        }

        // 4. Negative randomAcceleration vector.
        {
            var c = MakeCloth("negative_random", new Vector3(0f, 2f, 0f), Quaternion.identity);
            c.useGravity = false;
            c.randomAcceleration = new Vector3(-8f, -4f, -6f);
            for (int f = 1; f <= 5; f++)
            {
                yield return null;
                if (f == 1 || f == 5)
                {
                    var v = c.vertices;
                    RecordVec($"negative_random.f{f}.center", v[CenterIdx]);
                    RecordVec($"negative_random.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(c.gameObject);
            yield return null;
        }

        // 5. Clearing acceleration back to zero clears NvCloth particle accelerations.
        {
            var c = MakeCloth("zero_clears", new Vector3(0f, 2f, 0f), Quaternion.identity);
            c.useGravity = false;
            c.externalAcceleration = new Vector3(0f, 0f, 10f);
            for (int f = 1; f <= 10; f++)
            {
                if (f == 6)
                {
                    c.externalAcceleration = Vector3.zero;
                    c.randomAcceleration = Vector3.zero;
                }
                yield return null;
                if (f == 5 || f == 10)
                {
                    var v = c.vertices;
                    RecordVec($"zero_clears.f{f}.center", v[CenterIdx]);
                    RecordVec($"zero_clears.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(c.gameObject);
            yield return null;
        }

        // 6. Zero-acceleration cloth advances RNG before subsequent random-acceleration cloth.
        {
            var cZero = MakeCloth("zero_advances_idle", new Vector3(0f, 2f, 0f), Quaternion.identity);
            cZero.useGravity = false;
            for (int f = 1; f <= 3; f++) yield return null;
            Destroy(cZero.gameObject);
            yield return null;

            var cNext = MakeCloth("zero_advances_next", new Vector3(0f, 2f, 0f), Quaternion.identity);
            cNext.useGravity = false;
            cNext.randomAcceleration = new Vector3(10f, 5f, 8f);
            for (int f = 1; f <= 5; f++)
            {
                yield return null;
                if (f == 1 || f == 5)
                {
                    var v = cNext.vertices;
                    RecordVec($"zero_advances.f{f}.center", v[CenterIdx]);
                    RecordVec($"zero_advances.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(cNext.gameObject);
            yield return null;
        }

        // 7. Two cloths stepping in the same frame draw independently.
        {
            var a = MakeCloth("two_a", new Vector3(-2f, 2f, 0f), Quaternion.identity);
            var b = MakeCloth("two_b", new Vector3(2f, 2f, 0f), Quaternion.identity);
            a.useGravity = false;
            b.useGravity = false;
            a.randomAcceleration = new Vector3(8f, 4f, 6f);
            b.randomAcceleration = new Vector3(8f, 4f, 6f);
            for (int f = 1; f <= 5; f++)
            {
                yield return null;
                if (f == 1 || f == 5)
                {
                    RecordVec($"two_cloths.f{f}.a.bottom", a.vertices[BottomIdx]);
                    RecordVec($"two_cloths.f{f}.b.bottom", b.vertices[BottomIdx]);
                }
            }
            Destroy(a.gameObject);
            Destroy(b.gameObject);
            yield return null;
        }

        // 8. Bone-skinned cloth with rotated rootBone and unrotated transform.
        {
            var c = MakeCloth("bones_rotated", new Vector3(0f, 2f, 0f), Quaternion.identity);
            var smr = c.GetComponent<SkinnedMeshRenderer>();
            var mesh = smr.sharedMesh;
            var bone = new GameObject("root_bone").transform;
            bone.SetParent(c.transform, false);
            bone.localRotation = Quaternion.Euler(0f, 90f, 0f);
            var weights = new BoneWeight[mesh.vertexCount];
            for (int i = 0; i < weights.Length; i++) weights[i] = new BoneWeight { boneIndex0 = 0, weight0 = 1f };
            mesh.boneWeights = weights;
            mesh.bindposes = new[] { Matrix4x4.identity };
            smr.bones = new[] { bone };
            smr.rootBone = bone;
            c.useGravity = false;
            c.externalAcceleration = new Vector3(0f, 0f, 5f);
            c.randomAcceleration = new Vector3(3f, 1f, 4f);
            for (int f = 1; f <= 5; f++)
            {
                yield return null;
                if (f == 1 || f == 5)
                {
                    var v = c.vertices;
                    RecordVec($"bones_rotated.f{f}.center", v[CenterIdx]);
                    RecordVec($"bones_rotated.f{f}.bottom", v[BottomIdx]);
                }
            }
            Destroy(c.gameObject);
            yield return null;
        }

        // 9. Multi-fixed-step frame (captureDeltaTime = 2 * fixedDeltaTime): verifies per-step vs per-frame RNG draw.
        {
            Time.captureDeltaTime = 2f * Time.fixedDeltaTime;
            var c = MakeCloth("multi_step", new Vector3(0f, 2f, 0f), Quaternion.identity);
            c.useGravity = false;
            c.randomAcceleration = new Vector3(10f, 5f, 8f);
            for (int f = 1; f <= 3; f++)
            {
                yield return null;
                var v = c.vertices;
                RecordVec($"multi_step.f{f}.center", v[CenterIdx]);
                RecordVec($"multi_step.f{f}.bottom", v[BottomIdx]);
            }
            Destroy(c.gameObject);
            Time.captureDeltaTime = Time.fixedDeltaTime;
            yield return null;
        }

        Time.fixedDeltaTime = origFixedDt;
        Record("complete", true);
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
