using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

public class ClothInterCollisionProbe : MonoBehaviour
{
    const int N = 8;
    const int CenterIdx = 4 * (N + 1) + 4; // row 4, col 4 (vertex 40)
    const int BottomIdx = 8 * (N + 1) + 4; // row 8, col 4 (vertex 76)
    static readonly int[] SampleFrames = { 10, 20, 30 };

    readonly StringBuilder m_Out = new StringBuilder();
    Material m_Material;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot() => new GameObject("ClothInterCollisionProbe").AddComponent<ClothInterCollisionProbe>();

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

    Cloth MakeCloth(string name, Vector3 pos, Quaternion rot, int layer = 0)
    {
        var go = new GameObject(name) { layer = layer };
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

    IEnumerator RunPair(string name, bool toggle, float distance, float stiffness,
        Action<Cloth, Cloth> setup = null, Quaternion? rotA = null, Quaternion? rotB = null,
        int layerA = 0, int layerB = 0, float zB = 0.25f)
    {
        Physics.interCollisionSettingsToggle = toggle;
        Physics.interCollisionDistance = distance;
        Physics.interCollisionStiffness = stiffness;

        var a = MakeCloth(name + "_A", new Vector3(0f, 2f, 0f), rotA ?? Quaternion.identity, layerA);
        var b = MakeCloth(name + "_B", new Vector3(0f, 2f, zB), rotB ?? Quaternion.identity, layerB);
        b.externalAcceleration = new Vector3(0f, 0f, -6f);
        setup?.Invoke(a, b);

        for (int f = 1; f <= 30; f++)
        {
            yield return null;
            if (Array.IndexOf(SampleFrames, f) >= 0)
            {
                var va = a.vertices;
                var vb = b.vertices;
                RecordVec($"{name}.f{f}.a.center", va[CenterIdx]);
                RecordVec($"{name}.f{f}.a.bottom", va[BottomIdx]);
                RecordVec($"{name}.f{f}.b.center", vb[CenterIdx]);
                RecordVec($"{name}.f{f}.b.bottom", vb[BottomIdx]);
            }
        }

        DestroyImmediate(a.gameObject);
        DestroyImmediate(b.gameObject);
        yield return null;
    }

    IEnumerator Start()
    {
        var dir = Environment.GetEnvironmentVariable("CLOTH_INTERCOLLISION_OUT") ?? "/tmp/clothintercollision";
        Directory.CreateDirectory(dir);
        float origFixedDt = Time.fixedDeltaTime;
        // Power-of-two fixed step (exact in float32 and float64) so every frame runs one FixedUpdate.
        Time.fixedDeltaTime = 1f / 64f;
        Time.captureDeltaTime = Time.fixedDeltaTime;
        yield return new WaitForFixedUpdate();
        yield return null;
        m_Material = new Material(Shader.Find("Standard") ?? Shader.Find("Hidden/Internal-Colored"));

        bool origToggle = Physics.interCollisionSettingsToggle;
        float origDist = Physics.interCollisionDistance;
        float origStiff = Physics.interCollisionStiffness;
        Vector3 origClothGrav = Physics.clothGravity;
        Vector3 origGrav = Physics.gravity;

        Record("defaults.toggle", origToggle);
        Record("defaults.distance", origDist);
        Record("defaults.stiffness", origStiff);
        RecordVec("defaults.clothGravity", origClothGrav);

        try
        {
            // 1. Toggle off control: does interCollisionSettingsToggle=false disable inter-collision?
            yield return RunPair("toggle_off", false, 0.2f, 1f);

            // 2. Toggle on, full stiffness: B pushed into A should deflect A back and resist penetration.
            yield return RunPair("toggle_on_stiff1", true, 0.2f, 1f);

            // 3. Toggle on, lower stiffness (0.25): weaker deflection than stiffness 1.0.
            yield return RunPair("toggle_on_stiff025", true, 0.2f, 0.25f);

            // 4. Distance 0 with toggle on: disables inter-collision.
            yield return RunPair("distance_zero", true, 0f, 1f);

            // 5a. Layer collision matrix positive control: differing layers (8 vs 31) allowed to collide.
            yield return RunPair("layers_allowed", true, 0.2f, 1f, layerA: 8, layerB: 31);

            // 5b. Layer collision matrix: IgnoreLayerCollision(8, 9, true) disables inter-collision.
            Physics.IgnoreLayerCollision(8, 9, true);
            try
            {
                yield return RunPair("layers_ignored", true, 0.2f, 1f, layerA: 8, layerB: 9);
            }
            finally
            {
                Physics.IgnoreLayerCollision(8, 9, false);
            }

            // 5c. Layer collision matrix same-layer negative control: IgnoreLayerCollision(8, 8, true) disables inter-collision.
            Physics.IgnoreLayerCollision(8, 8, true);
            try
            {
                yield return RunPair("layers_same_ignored", true, 0.2f, 1f, layerA: 8, layerB: 8);
            }
            finally
            {
                Physics.IgnoreLayerCollision(8, 8, false);
            }

            // 6. SetSelfAndInterCollisionIndices subset: only top 3 rows (0..26) participate on A.
            yield return RunPair("indices_subset", true, 0.2f, 1f, (a, b) =>
            {
                var idx = new List<uint>();
                for (uint i = 0; i < 3 * (N + 1); i++) idx.Add(i);
                a.SetSelfAndInterCollisionIndices(idx);
            });

            // 7. Rotated cloth frames: world-space transform inter-collision (non-overlapping at t=0).
            yield return RunPair("rotated_frames", true, 0.2f, 1f,
                rotA: Quaternion.Euler(0f, 20f, 0f),
                rotB: Quaternion.Euler(0f, -20f, 0f),
                zB: 0.55f);

            // 8. Physics.clothGravity vs Physics.gravity.
            Physics.interCollisionSettingsToggle = false;
            Physics.gravity = new Vector3(0f, -9.81f, 0f);
            Physics.clothGravity = new Vector3(4f, -5f, 2f);
            {
                var c = MakeCloth("cloth_gravity", new Vector3(0f, 2f, 0f), Quaternion.identity);
                for (int f = 1; f <= 30; f++)
                {
                    yield return null;
                    if (Array.IndexOf(SampleFrames, f) >= 0)
                    {
                        var v = c.vertices;
                        RecordVec($"cloth_gravity.f{f}.bottom", v[BottomIdx]);
                    }
                }
                DestroyImmediate(c.gameObject);
                yield return null;
            }

            // 9. Physics.clothGravity changed live mid-simulation (frame 15).
            Physics.clothGravity = new Vector3(0f, -9.81f, 0f);
            {
                var c = MakeCloth("cloth_gravity_live", new Vector3(0f, 2f, 0f), Quaternion.identity);
                for (int f = 1; f <= 30; f++)
                {
                    if (f == 15) Physics.clothGravity = new Vector3(0f, 0f, 5f);
                    yield return null;
                    if (Array.IndexOf(SampleFrames, f) >= 0)
                    {
                        var v = c.vertices;
                        RecordVec($"cloth_gravity_live.f{f}.bottom", v[BottomIdx]);
                    }
                }
                DestroyImmediate(c.gameObject);
                yield return null;
            }
        }
        finally
        {
            Time.fixedDeltaTime = origFixedDt;
            Physics.interCollisionSettingsToggle = origToggle;
            Physics.interCollisionDistance = origDist;
            Physics.interCollisionStiffness = origStiff;
            Physics.clothGravity = origClothGrav;
            Physics.gravity = origGrav;
            if (m_Material != null) DestroyImmediate(m_Material);
        }

        Record("complete", true);
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }
}
