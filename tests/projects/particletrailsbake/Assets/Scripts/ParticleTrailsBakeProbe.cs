using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

/// <summary>
/// Measures ParticleSystem.GetTrails/SetTrails (and ParticleSystem.Trails) and
/// ParticleSystemRenderer.BakeMesh/BakeTrailsMesh/BakeTexture/BakeTrailsTexture
/// across transform options, camera arguments, non-uniform and negative scales,
/// scaling modes, simulation spaces, render modes, and pre-allocated textures.
/// </summary>
public sealed class ParticleTrailsBakeProbe : MonoBehaviour
{
    readonly StringBuilder m_Out = new StringBuilder();
    Camera m_MainCam;
    Camera m_AltCam;
    Mesh m_Tetra;
    Transform m_CustomSpace;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Boot()
    {
        var go = new GameObject("ParticleTrailsBakeProbe");
        DontDestroyOnLoad(go);
        go.AddComponent<ParticleTrailsBakeProbe>();
    }

    static string F(float v)
    {
        if (float.IsNaN(v)) return "\"NaN\"";
        if (float.IsPositiveInfinity(v)) return "\"Inf\"";
        if (float.IsNegativeInfinity(v)) return "\"-Inf\"";
        if (Mathf.Abs(v) < 1e-6f) v = 0f;
        return v.ToString("0.0000", CultureInfo.InvariantCulture);
    }

    static string Escape(string s)
    {
        if (s == null) return "null";
        return "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"";
    }

    void RecordRaw(string key, string jsonValue)
    {
        m_Out.Append("{\"k\":")
             .Append(Escape(key))
             .Append(",\"v\":")
             .Append(jsonValue)
             .Append("}\n");
    }

    void RecordInt(string key, int v) => RecordRaw(key, v.ToString(CultureInfo.InvariantCulture));
    void RecordString(string key, string v) => RecordRaw(key, Escape(v));

    void RecordFloats(string key, IList<float> values)
    {
        var sb = new StringBuilder();
        sb.Append('[');
        for (int i = 0; i < values.Count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(F(values[i]));
        }
        sb.Append(']');
        RecordRaw(key, sb.ToString());
    }

    void RecordInts(string key, IList<int> values)
    {
        var sb = new StringBuilder();
        sb.Append('[');
        for (int i = 0; i < values.Count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(values[i].ToString(CultureInfo.InvariantCulture));
        }
        sb.Append(']');
        RecordRaw(key, sb.ToString());
    }

    static string CatchException(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (Exception ex)
        {
            return ex.GetType().Name + ":" + ex.Message;
        }
    }

    static string CatchExceptionType(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (Exception ex)
        {
            return ex.GetType().Name;
        }
    }

    static Mesh MakeTetra()
    {
        var mesh = new Mesh { name = "tetra" };
        mesh.vertices = new[]
        {
            new Vector3(0.5f, 0f, 0f),
            new Vector3(0f, 1f, 0f),
            new Vector3(0f, 0f, 1.5f),
            new Vector3(-0.3f, -0.2f, -0.1f),
        };
        mesh.uv = new[]
        {
            new Vector2(0f, 0f),
            new Vector2(1f, 0f),
            new Vector2(0f, 1f),
            new Vector2(1f, 1f),
        };
        mesh.triangles = new[] { 0, 1, 2, 0, 3, 1, 1, 3, 2, 2, 3, 0 };
        mesh.RecalculateNormals();
        // Explicit deterministic tangents (orthogonal to each vertex normal, mixed handedness) so
        // mesh-bake tangent tests isolate ParticleSystemRenderer from Mesh.RecalculateTangents.
        var ns = mesh.normals;
        var explicitTangents = new Vector4[ns.Length];
        for (int i = 0; i < ns.Length; i++)
        {
            var n = ns[i];
            var seed = i % 2 == 0 ? Vector3.right : Vector3.up;
            var t = (seed - n * Vector3.Dot(n, seed)).normalized;
            explicitTangents[i] = new Vector4(t.x, t.y, t.z, i % 2 == 0 ? 1f : -1f);
        }
        mesh.tangents = explicitTangents;
        return mesh;
    }

    ParticleSystem MakeSystem(string name, Action<ParticleSystem, ParticleSystemRenderer> configure = null)
    {
        var go = new GameObject(name);
        var ps = go.AddComponent<ParticleSystem>();
        var r = go.GetComponent<ParticleSystemRenderer>();
        ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        ps.useAutoRandomSeed = false;
        ps.randomSeed = 42u;
        var m = ps.main;
        m.playOnAwake = false;
        m.loop = false;
        m.duration = 5f;
        m.startLifetime = 2f;
        m.startSpeed = 0f;
        m.startSize = 0.5f;
        m.maxParticles = 64;
        m.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
        var e = ps.emission;
        e.enabled = false;
        var sh = ps.shape;
        sh.enabled = false;
        configure?.Invoke(ps, r);
        return ps;
    }

    void Emit(ParticleSystem ps, Vector3 pos, Vector3 vel, float size = 0.5f, Vector3? rot3D = null,
        Vector3? size3D = null, float lifetime = 2f, uint seed = 1001u, Color32? color = null)
    {
        var ep = new ParticleSystem.EmitParams
        {
            position = pos,
            velocity = vel,
            startLifetime = lifetime,
            startColor = color ?? new Color32(220, 180, 140, 255),
            randomSeed = seed,
        };
        if (size3D.HasValue)
            ep.startSize3D = size3D.Value;
        else
            ep.startSize = size;
        if (rot3D.HasValue)
            ep.rotation3D = rot3D.Value;
        ps.Emit(ep, 1);
    }

    void RecordMesh(string key, Mesh mesh, bool includeTangents = false, bool includeIndices = false, int maxVerts = 24)
    {
        var verts = mesh.vertices;
        var norms = mesh.normals;
        var uvs = mesh.uv;
        var cols = mesh.colors32;
        var tris = mesh.triangles;
        var b = mesh.bounds;

        RecordInts(key + ".counts", new[] { verts.Length, tris.Length, norms.Length, uvs.Length, cols.Length });
        RecordFloats(key + ".bounds", new[] { b.center.x, b.center.y, b.center.z, b.size.x, b.size.y, b.size.z });

        if (verts.Length == 0) return;

        var posOut = new List<float>();
        var normOut = new List<float>();
        var uvOut = new List<float>();
        var colOut = new List<float>();

        int step = verts.Length <= maxVerts ? 1 : Math.Max(1, verts.Length / maxVerts);
        for (int i = 0; i < verts.Length; i += step)
        {
            var p = verts[i];
            posOut.Add(p.x); posOut.Add(p.y); posOut.Add(p.z);
            if (i < norms.Length)
            {
                var n = norms[i];
                normOut.Add(n.x); normOut.Add(n.y); normOut.Add(n.z);
            }
            if (i < uvs.Length)
            {
                var u = uvs[i];
                uvOut.Add(u.x); uvOut.Add(u.y);
            }
            if (i < cols.Length)
            {
                var c = cols[i];
                colOut.Add(c.r); colOut.Add(c.g); colOut.Add(c.b); colOut.Add(c.a);
            }
        }
        if ((verts.Length - 1) % step != 0)
        {
            int last = verts.Length - 1;
            var p = verts[last];
            posOut.Add(p.x); posOut.Add(p.y); posOut.Add(p.z);
            if (last < norms.Length)
            {
                var n = norms[last];
                normOut.Add(n.x); normOut.Add(n.y); normOut.Add(n.z);
            }
            if (last < uvs.Length)
            {
                var u = uvs[last];
                uvOut.Add(u.x); uvOut.Add(u.y);
            }
            if (last < cols.Length)
            {
                var c = cols[last];
                colOut.Add(c.r); colOut.Add(c.g); colOut.Add(c.b); colOut.Add(c.a);
            }
        }

        RecordFloats(key + ".pos", posOut);
        if (normOut.Count > 0) RecordFloats(key + ".norm", normOut);
        if (uvOut.Count > 0) RecordFloats(key + ".uv", uvOut);
        if (colOut.Count > 0) RecordFloats(key + ".col", colOut);

        if (includeTangents)
        {
            var tangents = new List<Vector4>();
            mesh.GetTangents(tangents);
            var tOut = new List<float>();
            for (int i = 0; i < tangents.Count; i += step)
            {
                var t = tangents[i];
                tOut.Add(t.x); tOut.Add(t.y); tOut.Add(t.z); tOut.Add(t.w);
            }
            RecordFloats(key + ".tan", tOut);
        }

        if (includeIndices)
        {
            int limit = Math.Min(tris.Length, 36);
            var idxOut = new int[limit];
            Array.Copy(tris, idxOut, limit);
            RecordInts(key + ".idx", idxOut);
        }
    }

    IEnumerator Start()
    {
        yield return null;

        // Destroy any scene cameras so Camera.main is strictly our deterministic camera.
        foreach (var c in FindObjectsByType<Camera>(FindObjectsSortMode.None))
            DestroyImmediate(c.gameObject);

        var mainCamGo = new GameObject("MainCam");
        mainCamGo.tag = "MainCamera";
        mainCamGo.transform.position = new Vector3(0f, 1f, -10f);
        mainCamGo.transform.LookAt(Vector3.zero, Vector3.up);
        m_MainCam = mainCamGo.AddComponent<Camera>();
        m_MainCam.fieldOfView = 60f;
        m_MainCam.aspect = 4f / 3f;

        var altCamGo = new GameObject("AltCam");
        altCamGo.transform.position = new Vector3(7f, 4f, -6f);
        altCamGo.transform.LookAt(new Vector3(1f, -1f, 2f), Vector3.up);
        m_AltCam = altCamGo.AddComponent<Camera>();
        m_AltCam.fieldOfView = 45f;
        m_AltCam.aspect = 4f / 3f;

        var customGo = new GameObject("CustomSpace");
        customGo.transform.position = new Vector3(-2f, 1.5f, 3f);
        customGo.transform.rotation = Quaternion.Euler(15f, -30f, 25f);
        customGo.transform.localScale = new Vector3(1.2f, 0.8f, 1.5f);
        m_CustomSpace = customGo.transform;

        m_Tetra = MakeTetra();

        try
        {
            RunTrailsApiTests();
            RunBakeMeshTests();
            RunBakeTrailsMeshTests();
            RunBakeTextureTests();
            RecordRaw("complete", "true");
        }
        catch (Exception ex)
        {
            Debug.LogException(ex);
            RecordString("fatal", ex.GetType().Name + ":" + ex.Message);
        }
        finally
        {
            DestroyImmediate(m_Tetra);
            DestroyImmediate(customGo);
            DestroyImmediate(altCamGo);
            DestroyImmediate(mainCamGo);

            string outDir = Environment.GetEnvironmentVariable("PARTICLE_TRAILS_BAKE_OUT");
            if (!string.IsNullOrEmpty(outDir))
            {
                Directory.CreateDirectory(outDir);
                File.WriteAllText(Path.Combine(outDir, "values.jsonl"), m_Out.ToString());
            }

#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit();
#endif
        }
    }

    // ------------------------------------------------------------------ 1. GetTrails / SetTrails / Trails struct

    ParticleSystem MakeTrailSystem(string name, bool worldSpace = false, bool dieWithParticles = true,
        ParticleSystemTrailMode mode = ParticleSystemTrailMode.PerParticle,
        ParticleSystemTrailTextureMode texMode = ParticleSystemTrailTextureMode.Stretch,
        float lifetime = 0.5f, float minVertexDistance = 0.05f)
    {
        return MakeSystem(name, (ps, r) =>
        {
            var tr = ps.trails;
            tr.enabled = true;
            tr.mode = mode;
            tr.ratio = 1f;
            tr.lifetime = lifetime;
            tr.minVertexDistance = minVertexDistance;
            tr.worldSpace = worldSpace;
            tr.dieWithParticles = dieWithParticles;
            tr.textureMode = texMode;
            tr.widthOverTrail = 0.25f;
            tr.sizeAffectsWidth = false;
            tr.sizeAffectsLifetime = false;
        });
    }

    void RunTrailsApiTests()
    {
        // 1a. default(Trails) capacity & SetTrails(default)
        {
            var ps = MakeTrailSystem("trails_default");
            var def = default(ParticleSystem.Trails);
            RecordInt("trails.default.capacity", def.capacity);
            RecordString("trails.default.setTrails", CatchException(() => ps.SetTrails(def)));
            DestroyImmediate(ps.gameObject);
        }

        // 1b. capacity setter: negative, presize, smaller-than-count, grow-on-populated, presized-larger-preserved
        {
            var tNeg = new ParticleSystem.Trails();
            RecordString("trails.capacity.negative", CatchExceptionType(() => tNeg.capacity = -1));

            var tPre = new ParticleSystem.Trails();
            tPre.capacity = 64;
            RecordInt("trails.capacity.presize", tPre.capacity);

            var ps = MakeTrailSystem("trails_cap");
            Emit(ps, Vector3.zero, new Vector3(2f, 0f, 0f), seed: 11u);
            Emit(ps, new Vector3(0f, 1f, 0f), new Vector3(0f, 2f, 0f), seed: 22u);
            for (int i = 0; i < 6; i++) ps.Simulate(0.05f, true, false, false);

            var tPop = ps.GetTrails();
            int popCount = ps.GetTrails(ref tPop);
            RecordInts("trails.capacity.populated", new[] { popCount, tPop.capacity });
            RecordString("trails.capacity.smallerThanCount", CatchExceptionType(() => tPop.capacity = 1));
            int targetGrow = tPop.capacity + 40;
            tPop.capacity = targetGrow;
            RecordInt("trails.capacity.growOnPopulated", tPop.capacity);

            var tBig = new ParticleSystem.Trails();
            tBig.capacity = 300;
            int bigCount = ps.GetTrails(ref tBig);
            RecordInts("trails.capacity.presizedLargerPreserved", new[] { bigCount, tBig.capacity });

            // Presized-never-filled Trails passed to SetTrails -> clears active trails, no error
            var meshBefore = new Mesh();
            var meshAfter = new Mesh();
            var r = ps.GetComponent<ParticleSystemRenderer>();
            r.BakeTrailsMesh(meshBefore, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            var tEmpty = new ParticleSystem.Trails();
            tEmpty.capacity = 64;
            string setErr = CatchException(() => ps.SetTrails(tEmpty));
            r.BakeTrailsMesh(meshAfter, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            var tAfter = ps.GetTrails();
            int afterCount = ps.GetTrails(ref tAfter);
            RecordString("trails.presizedEmpty.setTrailsErr", setErr);
            RecordInts("trails.presizedEmpty.counts", new[] { meshBefore.vertexCount, meshAfter.vertexCount, afterCount });

            DestroyImmediate(meshBefore);
            DestroyImmediate(meshAfter);
            DestroyImmediate(ps.gameObject);
        }

        // 1c. Disabled trails: fresh GetTrails & GetTrails(ref populated) preserves existing data
        {
            var disabled = MakeSystem("trails_disabled");
            var tFresh = disabled.GetTrails();
            int freshCount = disabled.GetTrails(ref tFresh);
            RecordInts("trails.disabled.fresh", new[] { freshCount, tFresh.capacity });

            var src = MakeTrailSystem("trails_disabled_src");
            Emit(src, Vector3.zero, new Vector3(3f, 0.5f, 0f), seed: 33u);
            for (int i = 0; i < 5; i++) src.Simulate(0.05f, true, false, false);
            var tKeep = src.GetTrails();
            int beforeCount = src.GetTrails(ref tKeep);
            int beforeCap = tKeep.capacity;

            int afterDisabledCount = disabled.GetTrails(ref tKeep);
            RecordInts("trails.disabled.preserveExisting", new[] { beforeCount, afterDisabledCount, beforeCap, tKeep.capacity });

            // Verify tKeep still restores cleanly onto a third enabled system
            var dst = MakeTrailSystem("trails_disabled_dst");
            var particles = new ParticleSystem.Particle[4];
            int pCount = src.GetParticles(particles);
            dst.SetParticles(particles, pCount);
            dst.SetPlaybackState(src.GetPlaybackState());
            dst.SetTrails(tKeep);
            var mSrc = new Mesh();
            var mDst = new Mesh();
            src.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mSrc, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mDst, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.disabled.preservedRestoreSrc", mSrc);
            RecordMesh("trails.disabled.preservedRestoreDst", mDst);

            DestroyImmediate(mSrc);
            DestroyImmediate(mDst);
            DestroyImmediate(dst.gameObject);
            DestroyImmediate(src.gameObject);
            DestroyImmediate(disabled.gameObject);
        }

        // 1d. Ribbon mode GetTrails & storage growth / non-shrinking
        {
            var rib = MakeTrailSystem("trails_ribbon", mode: ParticleSystemTrailMode.Ribbon);
            Emit(rib, new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), seed: 41u);
            Emit(rib, new Vector3(1f, 0.5f, 0f), new Vector3(1f, 0f, 0f), seed: 42u);
            Emit(rib, new Vector3(2f, 0f, 0.5f), new Vector3(1f, 0f, 0f), seed: 43u);
            for (int i = 0; i < 4; i++) rib.Simulate(0.05f, true, false, false);
            var tRib = rib.GetTrails();
            int ribCount = rib.GetTrails(ref tRib);
            RecordInts("trails.ribbon.getTrails", new[] { ribCount, tRib.capacity });
            DestroyImmediate(rib.gameObject);

            var ps = MakeTrailSystem("trails_growth");
            Emit(ps, Vector3.zero, new Vector3(2f, 0f, 0f), seed: 51u);
            Emit(ps, new Vector3(0f, 1f, 0f), new Vector3(2f, 0f, 0f), seed: 52u);
            for (int i = 0; i < 4; i++) ps.Simulate(0.05f, true, false, false);
            var t1 = ps.GetTrails();
            int c1 = ps.GetTrails(ref t1);

            Emit(ps, new Vector3(0f, 2f, 0f), new Vector3(2f, 0f, 0f), seed: 53u);
            Emit(ps, new Vector3(0f, 3f, 0f), new Vector3(2f, 0f, 0f), seed: 54u);
            Emit(ps, new Vector3(0f, 4f, 0f), new Vector3(2f, 0f, 0f), seed: 55u);
            for (int i = 0; i < 4; i++) ps.Simulate(0.05f, true, false, false);
            var t2 = ps.GetTrails();
            int c2 = ps.GetTrails(ref t2);

            ps.Clear();
            Emit(ps, Vector3.zero, new Vector3(2f, 0f, 0f), seed: 56u);
            ps.Simulate(0.05f, true, false, false);
            var t3 = ps.GetTrails();
            int c3 = ps.GetTrails(ref t3);
            RecordInts("trails.storage.growthAndNonShrink", new[] { c1, t1.capacity, c2, t2.capacity, c3, t3.capacity });
            DestroyImmediate(ps.gameObject);

            // Control: burst vs Emit, maxParticles 16 vs 64
            foreach (int maxP in new[] { 16, 64 })
            {
                var psB = MakeTrailSystem("trails_burst_" + maxP);
                var mB = psB.main; mB.maxParticles = maxP; mB.startSpeed = 2f;
                var eB = psB.emission; eB.enabled = true; eB.rateOverTime = 0f;
                eB.SetBursts(new[] { new ParticleSystem.Burst(0f, 1) });
                for (int i = 0; i < 4; i++) psB.Simulate(0.05f, true, i == 0, false);
                var tB = psB.GetTrails();
                int cB = psB.GetTrails(ref tB);
                RecordInts("trails.storage.burst." + maxP, new[] { cB, tB.capacity });
                DestroyImmediate(psB.gameObject);

                var psE = MakeTrailSystem("trails_emit_" + maxP);
                var mE = psE.main; mE.maxParticles = maxP;
                Emit(psE, Vector3.zero, new Vector3(2f, 0f, 0f), seed: 57u);
                for (int i = 0; i < 4; i++) psE.Simulate(0.05f, true, false, false);
                var tE = psE.GetTrails();
                int cE = psE.GetTrails(ref tE);
                RecordInts("trails.storage.emit." + maxP, new[] { cE, tE.capacity });
                DestroyImmediate(psE.gameObject);
            }
        }

        // 1e. Round-trip with Tile texture mode (preserves textureOffsets) + continuing simulation
        {
            var src = MakeTrailSystem("trails_tile_src", texMode: ParticleSystemTrailTextureMode.Tile, lifetime: 0.25f);
            Emit(src, Vector3.zero, new Vector3(3f, 0.5f, 0f), seed: 61u);
            Emit(src, new Vector3(0f, 1f, 0f), new Vector3(2f, -0.5f, 0.5f), seed: 62u);
            for (int i = 0; i < 10; i++) src.Simulate(0.05f, true, false, false);

            var particles = new ParticleSystem.Particle[8];
            int pCount = src.GetParticles(particles);
            var state = src.GetPlaybackState();
            var trails = src.GetTrails();

            var dst = MakeTrailSystem("trails_tile_dst", texMode: ParticleSystemTrailTextureMode.Tile, lifetime: 0.25f);
            dst.SetPlaybackState(state);
            dst.SetParticles(particles, pCount);
            dst.SetTrails(trails);

            var mSrc = new Mesh();
            var mDst = new Mesh();
            src.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mSrc, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mDst, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.roundtrip.tile.beforeSrc", mSrc);
            RecordMesh("trails.roundtrip.tile.beforeDst", mDst);

            // Continue simulating both for 3 more steps to verify textureOffsets and tail aging match
            for (int i = 0; i < 3; i++)
            {
                src.Simulate(0.05f, true, false, false);
                dst.Simulate(0.05f, true, false, false);
            }
            src.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mSrc, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mDst, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.roundtrip.tile.afterSrc", mSrc);
            RecordMesh("trails.roundtrip.tile.afterDst", mDst);

            DestroyImmediate(mSrc);
            DestroyImmediate(mDst);
            DestroyImmediate(dst.gameObject);
            DestroyImmediate(src.gameObject);
        }

        // 1f. Restore onto different index / trailsonly / trailsfirst / without SetPlaybackState
        {
            var src = MakeTrailSystem("trails_idx_src", lifetime: 0.4f);
            Emit(src, new Vector3(0f, 0f, 0f), new Vector3(2f, 0f, 0f), seed: 71u);
            Emit(src, new Vector3(0f, 1.5f, 0f), new Vector3(0f, 2f, 0f), seed: 72u);
            for (int i = 0; i < 6; i++) src.Simulate(0.05f, true, false, false);

            var particles = new ParticleSystem.Particle[4];
            int pCount = src.GetParticles(particles);
            var state = src.GetPlaybackState();
            var trails = src.GetTrails();

            // dropfirst: put particle[1] at slot 0, restore trails + playbackState
            {
                var dst = MakeTrailSystem("trails_idx_dropfirst", lifetime: 0.4f);
                dst.SetPlaybackState(state);
                dst.SetParticles(new[] { particles[1] }, 1);
                dst.SetTrails(trails);
                var m0 = new Mesh();
                var m1 = new Mesh();
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m0, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                dst.Simulate(0.05f, true, false, false);
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m1, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("trails.restore.dropfirst.before", m0);
                RecordMesh("trails.restore.dropfirst.after", m1);
                DestroyImmediate(m0); DestroyImmediate(m1); DestroyImmediate(dst.gameObject);
            }

            // trailsonly: restore trails onto a fresh system with 0 particles
            {
                var dst = MakeTrailSystem("trails_idx_trailsonly", lifetime: 0.4f);
                dst.SetTrails(trails);
                var m0 = new Mesh();
                var m1 = new Mesh();
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m0, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                dst.Simulate(0.05f, true, false, false);
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m1, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("trails.restore.trailsonly.before", m0);
                RecordMesh("trails.restore.trailsonly.after", m1);
                DestroyImmediate(m0); DestroyImmediate(m1); DestroyImmediate(dst.gameObject);
            }

            // trailsfirst: SetTrails before SetParticles
            {
                var dst = MakeTrailSystem("trails_idx_trailsfirst", lifetime: 0.4f);
                dst.SetTrails(trails);
                dst.SetParticles(particles, pCount);
                var m0 = new Mesh();
                var m1 = new Mesh();
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m0, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                dst.Simulate(0.05f, true, false, false);
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m1, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("trails.restore.trailsfirst.before", m0);
                RecordMesh("trails.restore.trailsfirst.after", m1);
                DestroyImmediate(m0); DestroyImmediate(m1); DestroyImmediate(dst.gameObject);
            }

            // noPlaybackState: dst has already simulated to t=0.6s, then SetParticles + SetTrails WITHOUT SetPlaybackState
            {
                var dst = MakeTrailSystem("trails_idx_noplayback", lifetime: 0.4f);
                for (int i = 0; i < 12; i++) dst.Simulate(0.05f, true, false, false);
                dst.SetParticles(particles, pCount);
                dst.SetTrails(trails);
                var m0 = new Mesh();
                var m1 = new Mesh();
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m0, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                dst.Simulate(0.05f, true, false, false);
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m1, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("trails.restore.noPlaybackState.before", m0);
                RecordMesh("trails.restore.noPlaybackState.after", m1);
                DestroyImmediate(m0); DestroyImmediate(m1); DestroyImmediate(dst.gameObject);
            }

            DestroyImmediate(src.gameObject);
        }

        // 1f2. Restore 1-particle capture onto 2-particle destination (slots beyond capture cleared)
        {
            var src = MakeTrailSystem("trails_fewer_src", lifetime: 0.4f);
            Emit(src, new Vector3(0f, 0f, 0f), new Vector3(2f, 0f, 0f), seed: 73u);
            for (int i = 0; i < 5; i++) src.Simulate(0.05f, true, false, false);
            var state = src.GetPlaybackState();
            var trails = src.GetTrails();

            var dst = MakeTrailSystem("trails_fewer_dst", lifetime: 0.4f);
            Emit(dst, new Vector3(0f, 0f, 0f), new Vector3(2f, 0f, 0f), seed: 73u);
            Emit(dst, new Vector3(0f, 1.5f, 0f), new Vector3(0f, 2f, 0f), seed: 74u);
            for (int i = 0; i < 5; i++) dst.Simulate(0.05f, true, false, false);

            dst.SetPlaybackState(state);
            dst.SetTrails(trails);
            var m0 = new Mesh();
            var m1 = new Mesh();
            dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m0, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            dst.Simulate(0.05f, true, false, false);
            dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m1, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.restore.fewerSlots.before", m0);
            RecordMesh("trails.restore.fewerSlots.after", m1);
            DestroyImmediate(m0); DestroyImmediate(m1);
            DestroyImmediate(dst.gameObject);
            DestroyImmediate(src.gameObject);
        }

        // 1f3. GetTrails immediately after Emit (before first Simulate, inactive-configured so Play never ran)
        foreach (int emitCount in new[] { 1, 65 })
        {
            var go = new GameObject("trails_after_emit_" + emitCount);
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            ps.useAutoRandomSeed = false; ps.randomSeed = 42u;
            var m = ps.main; m.playOnAwake = false; m.maxParticles = 512; m.startLifetime = 2f; m.startSpeed = 1f;
            var e = ps.emission; e.enabled = false;
            var sh = ps.shape; sh.enabled = false;
            var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.PerParticle; tr.ratio = 1f;
            go.SetActive(true);
            ps.Emit(emitCount);
            var td = new ParticleSystem.Trails();
            int sz = ps.GetTrails(ref td);
            RecordInts("trails.storage.afterEmit." + emitCount, new[] { sz, td.capacity });
            DestroyImmediate(go);
        }

        // 1f4. Emit(int) seeds initial trail point immediately while Emit(EmitParams, int) waits for Simulate
        foreach (bool useParams in new[] { false, true })
        {
            string kind = useParams ? "params" : "count";
            var go = new GameObject("trails_emit_kind_" + kind);
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            ps.useAutoRandomSeed = false; ps.randomSeed = 42u;
            var m = ps.main; m.playOnAwake = false; m.maxParticles = 64; m.startLifetime = 2f; m.startSpeed = 3f; m.startSize = 0.5f;
            var e = ps.emission; e.enabled = false;
            var sh = ps.shape; sh.enabled = false;
            var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.PerParticle; tr.ratio = 1f;
            tr.lifetime = 1f; tr.minVertexDistance = 0.05f; tr.widthOverTrail = 0.5f;
            go.SetActive(true);
            var r = ps.GetComponent<ParticleSystemRenderer>();

            if (useParams)
            {
                var ep = new ParticleSystem.EmitParams
                {
                    position = Vector3.zero,
                    velocity = new Vector3(0f, 0f, 3f),
                    startSize = 0.5f,
                    startLifetime = 2f,
                    startColor = Color.white,
                };
                ps.Emit(ep, 1);
            }
            else ps.Emit(1);

            for (int step = 0; step <= 3; step++)
            {
                if (step > 0) ps.Simulate(0.05f, false, false, false);
                var mesh = new Mesh();
                r.BakeTrailsMesh(mesh, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh($"trails.emit.{kind}.s{step}", mesh);
                DestroyImmediate(mesh);
                Texture2D vt = null, it = null;
                int idx = r.BakeTrailsTexture(ref vt, ref it, m_MainCam, ParticleSystemBakeTextureOptions.Default);
                RecordInts($"trails.emit.{kind}.tex.s{step}", new[]
                {
                    idx,
                    vt != null ? vt.width : 0, vt != null ? vt.height : 0,
                    it != null ? it.width : 0, it != null ? it.height : 0,
                });
                if (vt != null) DestroyImmediate(vt);
                if (it != null) DestroyImmediate(it);
            }
            DestroyImmediate(go);
        }

        // 1f5. Manual Emit grows trail texture capacity and retains it across Clear()
        foreach (int burst in new[] { 1, 33, 65, 127 })
        {
            var go = new GameObject("trails_clear_cap_" + burst);
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            ps.useAutoRandomSeed = false; ps.randomSeed = 42u;
            var m = ps.main; m.playOnAwake = false; m.maxParticles = 512; m.startLifetime = 2f; m.startSpeed = 3f; m.startSize = 0.5f;
            var e = ps.emission; e.enabled = false;
            var sh = ps.shape; sh.enabled = false;
            var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.PerParticle; tr.ratio = 1f;
            tr.lifetime = 1f; tr.minVertexDistance = 0.05f; tr.widthOverTrail = 0.5f;

            ps.Emit(burst);
            ps.Clear();
            ps.Emit(1);
            for (int step = 0; step < 3; step++) ps.Simulate(0.05f, false, false, false);
            Texture2D vt = null, it = null;
            int idx = ps.GetComponent<ParticleSystemRenderer>().BakeTrailsTexture(ref vt, ref it, m_MainCam, ParticleSystemBakeTextureOptions.Default);
            RecordInts("trails.emit.afterClear.tex." + burst, new[]
            {
                idx,
                vt != null ? vt.width : 0, vt != null ? vt.height : 0,
                it != null ? it.width : 0, it != null ? it.height : 0,
            });
            if (vt != null) DestroyImmediate(vt);
            if (it != null) DestroyImmediate(it);
            DestroyImmediate(go);
        }

        // 1f6. Play reservation includes rateOverDistance, and direct Simulate reserves too
        {
            var goDist = new GameObject("trails_reserve_dist");
            goDist.SetActive(false);
            var psDist = goDist.AddComponent<ParticleSystem>();
            var md = psDist.main; md.playOnAwake = false; md.maxParticles = 300; md.startLifetime = 2f; md.startSpeed = 1f;
            var ed = psDist.emission; ed.enabled = true; ed.rateOverTime = 0f; ed.rateOverDistance = 50f;
            var td = psDist.trails; td.enabled = true; td.mode = ParticleSystemTrailMode.PerParticle; td.ratio = 1f;
            goDist.SetActive(true);
            psDist.Play();
            psDist.Emit(1);
            var bufDist = new ParticleSystem.Trails();
            int szDist = psDist.GetTrails(ref bufDist);
            RecordInts("trails.reserve.rateOverDistance", new[] { szDist, bufDist.capacity, psDist.particleCount });
            DestroyImmediate(goDist);

            var goSim = new GameObject("trails_reserve_sim");
            goSim.SetActive(false);
            var psSim = goSim.AddComponent<ParticleSystem>();
            var ms = psSim.main; ms.playOnAwake = false; ms.maxParticles = 300; ms.startLifetime = 2f; ms.startSpeed = 1f;
            var es = psSim.emission; es.enabled = true; es.rateOverTime = 50f; es.rateOverDistance = 0f;
            var ts = psSim.trails; ts.enabled = true; ts.mode = ParticleSystemTrailMode.PerParticle; ts.ratio = 1f;
            goSim.SetActive(true);
            psSim.Simulate(0.021f, false, true, false);
            var bufSim = new ParticleSystem.Trails();
            int szSim = psSim.GetTrails(ref bufSim);
            RecordInts("trails.reserve.simulate", new[] { szSim, bufSim.capacity, psSim.particleCount });
            DestroyImmediate(goSim);
        }

        // 1f7. Moving a paused local emitter leaves its world-space trail head stationary until SetParticles
        {
            var go = new GameObject("trails_paused_move");
            var ps = go.AddComponent<ParticleSystem>();
            ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
            var m = ps.main; m.playOnAwake = false; m.simulationSpace = ParticleSystemSimulationSpace.Local;
            m.startSpeed = 2f; m.startLifetime = 5f;
            var e = ps.emission; e.enabled = false;
            var sh = ps.shape; sh.enabled = false;
            var tr = ps.trails; tr.enabled = true; tr.worldSpace = true; tr.minVertexDistance = 0.1f; tr.lifetime = 1f;
            var r = ps.GetComponent<ParticleSystemRenderer>();
            ps.Emit(1);
            ps.Simulate(0.1f, false, false, false);
            ps.Simulate(0.1f, false, false, false);
            var mesh = new Mesh();
            r.BakeTrailsMesh(mesh, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.pausedMove.before", mesh);

            go.transform.position = new Vector3(3f, 2f, 1f);
            r.BakeTrailsMesh(mesh, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.pausedMove.afterMove", mesh);

            var arr = new ParticleSystem.Particle[1];
            ps.GetParticles(arr);
            ps.SetParticles(arr, 1);
            r.BakeTrailsMesh(mesh, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.pausedMove.afterSetParticles", mesh);

            DestroyImmediate(mesh);
            DestroyImmediate(go);
        }

        // 1f8. Mixed manual Emit + automatic burst reserves aligned batch capacity for GetTrails and PerParticle BakeTexture
        foreach (var (tag, emitBefore, burstCount) in new[] { ("mixed255", 1, 255), ("burst256", 0, 256), ("emit256", 256, 0) })
        {
            var go = new GameObject("trails_reserve_" + tag);
            go.SetActive(false);
            var ps = go.AddComponent<ParticleSystem>();
            var m = ps.main; m.playOnAwake = false; m.maxParticles = 1000; m.startLifetime = 2f;
            var e = ps.emission; e.enabled = true; e.rateOverTime = 0f;
            if (burstCount > 0) e.SetBursts(new[] { new ParticleSystem.Burst(0f, burstCount) });
            var tr = ps.trails; tr.enabled = true; tr.mode = ParticleSystemTrailMode.PerParticle; tr.ratio = 1f;
            go.SetActive(true);
            var r = ps.GetComponent<ParticleSystemRenderer>();
            ps.Play();
            if (emitBefore > 0) ps.Emit(emitBefore);
            ps.Simulate(0.05f, false, false, false);
            var td = new ParticleSystem.Trails();
            int gt = ps.GetTrails(ref td);
            Texture2D vt = null;
            r.BakeTexture(ref vt, m_MainCam, ParticleSystemBakeTextureOptions.PerParticle);
            RecordInts("trails.reserve." + tag, new[] { ps.particleCount, gt, vt != null ? vt.width : 0, vt != null ? vt.height : 0 });
            if (vt != null) DestroyImmediate(vt);
            DestroyImmediate(go);
        }

        // 1g. dieWithParticles false/true + worldSpace false/true carrier round-trip
        foreach (bool dieWith in new[] { false, true })
        {
            foreach (bool worldSpace in new[] { false, true })
            {
                string tag = $"trails.diewith.{(dieWith ? "die" : "keep")}.{(worldSpace ? "ws" : "ls")}";
                var src = MakeTrailSystem(tag + "_src", worldSpace: worldSpace, dieWithParticles: dieWith, lifetime: 1.5f);
                src.transform.position = new Vector3(1f, 0.5f, -0.5f);
                Emit(src, Vector3.zero, new Vector3(2f, 0.5f, 0f), lifetime: 0.2f, seed: 81u);
                for (int i = 0; i < 6; i++) src.Simulate(0.05f, true, false, false); // t=0.30 > lifetime 0.20, trail lifetime 0.30 still alive

                var particles = new ParticleSystem.Particle[4];
                int pCount = src.GetParticles(particles);
                var trails = src.GetTrails();
                int tCount = src.GetTrails(ref trails);
                RecordInts(tag + ".counts", new[] { pCount, tCount });

                var mSrc = new Mesh();
                src.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mSrc, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh(tag + ".src", mSrc);

                var dst = MakeTrailSystem(tag + "_dst", worldSpace: worldSpace, dieWithParticles: dieWith, lifetime: 1.5f);
                dst.transform.position = src.transform.position;
                dst.SetPlaybackState(src.GetPlaybackState());
                dst.SetParticles(particles, pCount);
                dst.SetTrails(trails);
                var mDst = new Mesh();
                dst.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mDst, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh(tag + ".dst", mDst);

                DestroyImmediate(mSrc);
                DestroyImmediate(mDst);
                DestroyImmediate(dst.gameObject);
                DestroyImmediate(src.gameObject);
            }
        }

        // 1h. Post-step ratio < 1 with shifted indices (dropfirst), dynamic ratio toggle, and animated trail lifetime curve
        {
            var ps = MakeTrailSystem("trails_ratio_dropfirst", lifetime: 0.6f, minVertexDistance: 0.05f);
            var tr = ps.trails; tr.ratio = 0.5f;
            for (int i = 0; i < 6; i++)
                Emit(ps, new Vector3(0f, i * 0.4f, 0f), new Vector3(1.5f + i * 0.2f, 0.1f, 0f), lifetime: 1.5f, seed: (uint)(901 + i));
            for (int step = 0; step < 6; step++) ps.Simulate(0.05f, true, false, false);

            var saved = new ParticleSystem.Particle[8];
            int count = ps.GetParticles(saved);
            var state = ps.GetPlaybackState();
            var captured = ps.GetTrails();
            var fewer = new ParticleSystem.Particle[count - 1];
            Array.Copy(saved, 1, fewer, 0, fewer.Length);
            ps.SetParticles(fewer, fewer.Length);
            ps.SetPlaybackState(state);
            ps.SetTrails(captured);

            var rdr = ps.GetComponent<ParticleSystemRenderer>();
            for (int step = 0; step < 3; step++)
            {
                ps.Simulate(0.05f, true, false, false);
                var m = new Mesh();
                rdr.BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("trails.ratio.dropfirst.poststep." + step, m);
                DestroyImmediate(m);
            }
            DestroyImmediate(ps.gameObject);
        }

        {
            var ps = MakeTrailSystem("trails_ratio_dynamic", lifetime: 0.4f, minVertexDistance: 0.02f);
            var tr = ps.trails; tr.ratio = 0f;
            for (int i = 0; i < 4; i++)
                Emit(ps, new Vector3(0f, i * 0.5f, 0f), new Vector3(2f, 0f, 0f), lifetime: 2f, seed: (uint)(920 + i));
            for (int step = 0; step < 2; step++) ps.Simulate(0.05f, true, false, false);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();
            var m = new Mesh();
            rdr.BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.ratio.dynamic.zero", m);

            tr.ratio = 1f;
            for (int step = 0; step < 3; step++) ps.Simulate(0.05f, true, false, false);
            rdr.BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.ratio.dynamic.raised", m);

            tr.ratio = 0f;
            for (int step = 0; step < 3; step++) ps.Simulate(0.05f, true, false, false);
            rdr.BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("trails.ratio.dynamic.lowered", m);
            DestroyImmediate(m);
            DestroyImmediate(ps.gameObject);
        }

        {
            var ps = MakeTrailSystem("trails_lifetime_curve", lifetime: 1f, minVertexDistance: 0.02f);
            var tr = ps.trails;
            tr.lifetime = new ParticleSystem.MinMaxCurve(1f, new AnimationCurve(new Keyframe(0f, 0.8f), new Keyframe(1f, 0.15f)));
            tr.sizeAffectsLifetime = true;
            var sol = ps.sizeOverLifetime;
            sol.enabled = true;
            sol.size = new ParticleSystem.MinMaxCurve(1f, new AnimationCurve(new Keyframe(0f, 1f), new Keyframe(1f, 0.4f)));
            Emit(ps, Vector3.zero, new Vector3(2f, 0.3f, 0f), size: 1f, lifetime: 1f, seed: 940u);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();
            for (int step = 1; step <= 12; step++)
            {
                ps.Simulate(0.05f, true, false, false);
                if (step == 4 || step == 8 || step == 12)
                {
                    var m = new Mesh();
                    rdr.BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
                    RecordMesh("trails.lifetime.curve." + step, m);
                    DestroyImmediate(m);
                }
            }
            DestroyImmediate(ps.gameObject);
        }
    }

    // ------------------------------------------------------------------ 2. BakeMesh

    void RunBakeMeshTests()
    {
        // 2a. Null argument checks
        {
            var ps = MakeSystem("bakemesh_null");
            var r = ps.GetComponent<ParticleSystemRenderer>();
            var mesh = new Mesh();
            RecordString("bakemesh.nullMesh", CatchExceptionType(() => r.BakeMesh(null)));
            RecordString("bakemesh.nullCam", CatchExceptionType(() => r.BakeMesh(mesh, (Camera)null)));
            DestroyImmediate(mesh);
            DestroyImmediate(ps.gameObject);
        }

        var parent = new GameObject("BakeMeshParent");
        parent.transform.position = new Vector3(1f, -0.5f, 0.25f);
        parent.transform.rotation = Quaternion.Euler(5f, -10f, 8f);
        parent.transform.localScale = new Vector3(1.5f, 0.5f, 2f);

        // 2b. Options matrix & obsolete useTransform overloads & camera overloads
        {
            var ps = MakeSystem("bakemesh_opts", (s, r) =>
            {
                var m = s.main;
                m.simulationSpace = ParticleSystemSimulationSpace.Local;
                m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                m.startRotation3D = true;
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_Tetra;
                r.alignment = ParticleSystemRenderSpace.Local;
            });
            ps.transform.SetParent(parent.transform, false);
            ps.transform.localPosition = new Vector3(2f, -1.5f, 3f);
            ps.transform.localRotation = Quaternion.Euler(20f, 35f, 15f);
            ps.transform.localScale = new Vector3(2f, 0.5f, 3f);

            Emit(ps, new Vector3(-0.4f, 0.3f, 0.2f), new Vector3(1.5f, 0.2f, -0.4f),
                rot3D: new Vector3(15f, 25f, 35f), size3D: new Vector3(0.4f, 0.6f, 0.8f), seed: 101u);
            ps.Simulate(0.1f, true, false, false);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();

            var opts = new (string, ParticleSystemBakeMeshOptions)[]
            {
                ("default", ParticleSystemBakeMeshOptions.Default),
                ("rotScale", ParticleSystemBakeMeshOptions.BakeRotationAndScale),
                ("pos", ParticleSystemBakeMeshOptions.BakePosition),
                ("both", ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition),
            };
            foreach (var (name, opt) in opts)
            {
                var mesh = new Mesh();
                rdr.BakeMesh(mesh, m_MainCam, opt);
                RecordMesh("bakemesh.opts." + name, mesh, includeTangents: true, includeIndices: true);
                DestroyImmediate(mesh);
            }

            // Obsolete useTransform overloads (2-arg and 3-arg) and default camera overloads
#pragma warning disable 618
            {
                var m = new Mesh(); rdr.BakeMesh(m, false); RecordMesh("bakemesh.obsolete.useFalse2", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeMesh(m, true); RecordMesh("bakemesh.obsolete.useTrue2", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeMesh(m, m_AltCam, false); RecordMesh("bakemesh.obsolete.useFalse3", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeMesh(m, m_AltCam, true); RecordMesh("bakemesh.obsolete.useTrue3", m); DestroyImmediate(m);
            }
#pragma warning restore 618
            {
                var m = new Mesh(); rdr.BakeMesh(m, ParticleSystemBakeMeshOptions.BakePosition); RecordMesh("bakemesh.defaultCam.pos", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeMesh(m, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale); RecordMesh("bakemesh.altCam.rotScale", m); DestroyImmediate(m);
            }
            DestroyImmediate(ps.gameObject);
        }

        // 2c. Mesh render mode: alignments x scaling modes x simulation spaces x options (with non-uniform scale, pivot, flip)
        var alignments = new[]
        {
            ParticleSystemRenderSpace.View,
            ParticleSystemRenderSpace.World,
            ParticleSystemRenderSpace.Local,
            ParticleSystemRenderSpace.Facing,
            ParticleSystemRenderSpace.Velocity,
        };
        var scalingModes = new[]
        {
            ParticleSystemScalingMode.Hierarchy,
            ParticleSystemScalingMode.Local,
            ParticleSystemScalingMode.Shape,
        };
        var simSpaces = new[]
        {
            ParticleSystemSimulationSpace.Local,
            ParticleSystemSimulationSpace.World,
            ParticleSystemSimulationSpace.Custom,
        };
        var bakeOpts = new (string, ParticleSystemBakeMeshOptions)[]
        {
            ("def", ParticleSystemBakeMeshOptions.Default),
            ("rs", ParticleSystemBakeMeshOptions.BakeRotationAndScale),
            ("pos", ParticleSystemBakeMeshOptions.BakePosition),
            ("both", ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition),
        };

        foreach (var align in alignments)
        {
            foreach (var scaleMode in scalingModes)
            {
                foreach (var simSpace in simSpaces)
                {
                    // Keep probe size focused: test all 3 simSpaces for Hierarchy/Local, and Local/World for Shape
                    if (scaleMode == ParticleSystemScalingMode.Shape && simSpace == ParticleSystemSimulationSpace.Custom)
                        continue;

                    string prefix = $"bakemesh.mesh.{align}.{scaleMode}.{simSpace}";
                    var ps = MakeSystem(prefix, (s, r) =>
                    {
                        var m = s.main;
                        m.simulationSpace = simSpace;
                        if (simSpace == ParticleSystemSimulationSpace.Custom)
                            m.customSimulationSpace = m_CustomSpace;
                        m.scalingMode = scaleMode;
                        m.startRotation3D = true;
                        r.renderMode = ParticleSystemRenderMode.Mesh;
                        r.mesh = m_Tetra;
                        r.alignment = align;
                        r.pivot = new Vector3(0.4f, -0.2f, 0.3f);
                        r.flip = new Vector3(1f, 0f, 0f);
                    });
                    ps.transform.SetParent(parent.transform, false);
                    ps.transform.localPosition = new Vector3(2f, -1.5f, 3f);
                    ps.transform.localRotation = Quaternion.Euler(20f, 35f, 15f);
                    ps.transform.localScale = new Vector3(2f, 0.5f, 3f);

                    Emit(ps, new Vector3(-0.3f, 0.25f, 0.1f), new Vector3(1.5f, 0.8f, -0.6f),
                        rot3D: new Vector3(15f, 25f, 35f), size3D: new Vector3(0.3f, 0.5f, 0.7f), seed: 201u);
                    ps.Simulate(0.1f, true, false, false);
                    var rdr = ps.GetComponent<ParticleSystemRenderer>();

                    foreach (var (oname, opt) in bakeOpts)
                    {
                        var mesh = new Mesh();
                        rdr.BakeMesh(mesh, m_AltCam, opt);
                        RecordMesh($"{prefix}.{oname}", mesh, includeTangents: oname == "rs", includeIndices: oname == "def");
                        DestroyImmediate(mesh);
                    }
                    DestroyImmediate(ps.gameObject);
                }
            }
        }

        // 2d. Billboard / HorizontalBillboard / VerticalBillboard / Stretch (plain & freeform) with non-uniform scale & all 4 options
        var billCases = new (string, ParticleSystemRenderMode, ParticleSystemRenderSpace, bool)[]
        {
            ("billView", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.View, false),
            ("billWorld", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.World, false),
            ("billLocal", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Local, false),
            ("billFacing", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Facing, false),
            ("horiz", ParticleSystemRenderMode.HorizontalBillboard, ParticleSystemRenderSpace.View, false),
            ("vert", ParticleSystemRenderMode.VerticalBillboard, ParticleSystemRenderSpace.View, false),
            ("stretchPlain", ParticleSystemRenderMode.Stretch, ParticleSystemRenderSpace.View, false),
            ("stretchFree", ParticleSystemRenderMode.Stretch, ParticleSystemRenderSpace.View, true),
        };
        foreach (var (cname, mode, align, freeform) in billCases)
        {
            foreach (var scaleMode in scalingModes)
            {
                foreach (var simSpace in new[] { ParticleSystemSimulationSpace.Local, ParticleSystemSimulationSpace.World })
                {
                    string prefix = $"bakemesh.{cname}.{scaleMode}.{simSpace}";
                    var ps = MakeSystem(prefix, (s, r) =>
                    {
                        var m = s.main;
                        m.simulationSpace = simSpace;
                        m.scalingMode = scaleMode;
                        m.startRotation3D = true;
                        r.renderMode = mode;
                        r.alignment = align;
                        r.lengthScale = 2f;
                        r.velocityScale = 0.25f;
                        r.freeformStretching = freeform;
                        r.rotateWithStretchDirection = true;
                    });
                    ps.transform.SetParent(parent.transform, false);
                    ps.transform.localPosition = new Vector3(2f, -1.5f, 3f);
                    ps.transform.localRotation = Quaternion.Euler(20f, 35f, 15f);
                    ps.transform.localScale = new Vector3(2f, 0.5f, 3f);

                    Emit(ps, new Vector3(-0.3f, 0.25f, 0.1f), new Vector3(1.5f, 0.8f, -0.6f),
                        rot3D: new Vector3(10f, 20f, 30f), size3D: new Vector3(0.4f, 0.6f, 0.8f), seed: 301u);
                    ps.Simulate(0.1f, true, false, false);
                    var rdr = ps.GetComponent<ParticleSystemRenderer>();

                    foreach (var (oname, opt) in bakeOpts)
                    {
                        var mesh = new Mesh();
                        rdr.BakeMesh(mesh, m_AltCam, opt);
                        RecordMesh($"{prefix}.{oname}", mesh);
                        DestroyImmediate(mesh);
                    }
                    DestroyImmediate(ps.gameObject);
                }
            }
        }

        // 2e. Negative scale cases (child (-2, 1, 0.5) under parent (1, -1.5, 1) and unparented (-2, 1, 0.5))
        var negParent = new GameObject("BakeMeshNegParent");
        negParent.transform.localScale = new Vector3(1f, -1.5f, 1f);
        foreach (bool useNegParent in new[] { false, true })
        {
            string pTag = useNegParent ? "negParent" : "negSelf";
            var negCases = new (string, ParticleSystemRenderMode, ParticleSystemRenderSpace)[]
            {
                ("bill", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.View),
                ("stretch", ParticleSystemRenderMode.Stretch, ParticleSystemRenderSpace.View),
                ("meshView", ParticleSystemRenderMode.Mesh, ParticleSystemRenderSpace.View),
                ("meshWorld", ParticleSystemRenderMode.Mesh, ParticleSystemRenderSpace.World),
                ("meshLocal", ParticleSystemRenderMode.Mesh, ParticleSystemRenderSpace.Local),
            };
            foreach (var (cname, mode, align) in negCases)
            {
                foreach (var scaleMode in new[] { ParticleSystemScalingMode.Hierarchy, ParticleSystemScalingMode.Local })
                {
                    string prefix = $"bakemesh.neg.{pTag}.{cname}.{scaleMode}";
                    var ps = MakeSystem(prefix, (s, r) =>
                    {
                        var m = s.main;
                        m.simulationSpace = ParticleSystemSimulationSpace.Local;
                        m.scalingMode = scaleMode;
                        m.startRotation3D = true;
                        r.renderMode = mode;
                        if (mode == ParticleSystemRenderMode.Mesh) r.mesh = m_Tetra;
                        r.alignment = align;
                        r.lengthScale = 2f;
                    });
                    if (useNegParent) ps.transform.SetParent(negParent.transform, false);
                    ps.transform.localPosition = new Vector3(1.5f, -1f, 2f);
                    ps.transform.localRotation = Quaternion.Euler(15f, 30f, -10f);
                    ps.transform.localScale = new Vector3(-2f, 1f, 0.5f);

                    Emit(ps, new Vector3(0.2f, -0.1f, 0.3f), new Vector3(1.2f, 0.5f, 0.4f),
                        rot3D: new Vector3(12f, 22f, 32f), size3D: new Vector3(0.4f, 0.5f, 0.6f), seed: 401u);
                    ps.Simulate(0.1f, true, false, false);
                    var rdr = ps.GetComponent<ParticleSystemRenderer>();

                    foreach (var (oname, opt) in bakeOpts)
                    {
                        var mesh = new Mesh();
                        rdr.BakeMesh(mesh, m_AltCam, opt);
                        RecordMesh($"{prefix}.{oname}", mesh, includeTangents: mode == ParticleSystemRenderMode.Mesh, includeIndices: true);
                        DestroyImmediate(mesh);
                    }
                    DestroyImmediate(ps.gameObject);
                }
            }
        }
        DestroyImmediate(negParent);
        DestroyImmediate(parent);

        // 2f. Fractional flip on Mesh and Billboard across seeds 1..4
        foreach (uint seed in new uint[] { 1u, 2u, 3u, 4u })
        {
            var psM = MakeSystem("bakemesh_flip_mesh_" + seed, (s, r) =>
            {
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_Tetra;
                r.alignment = ParticleSystemRenderSpace.World;
                r.flip = new Vector3(0.5f, 0.5f, 0.5f);
            });
            Emit(psM, Vector3.zero, Vector3.zero, size: 1f, seed: seed);
            var mm = new Mesh();
            psM.GetComponent<ParticleSystemRenderer>().BakeMesh(mm, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("bakemesh.flipFrac.mesh.s" + seed, mm);
            DestroyImmediate(mm);
            DestroyImmediate(psM.gameObject);

            var psB = MakeSystem("bakemesh_flip_bill_" + seed, (s, r) =>
            {
                r.renderMode = ParticleSystemRenderMode.Billboard;
                r.alignment = ParticleSystemRenderSpace.View;
                r.flip = new Vector3(0.5f, 0.5f, 0f);
            });
            Emit(psB, Vector3.zero, Vector3.zero, size: 1f, seed: seed);
            var mb = new Mesh();
            psB.GetComponent<ParticleSystemRenderer>().BakeMesh(mb, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("bakemesh.flipFrac.bill.s" + seed, mb);
            DestroyImmediate(mb);
            DestroyImmediate(psB.gameObject);
        }

        // 2g. Negative-scale freeform stretch control
        {
            var ps = MakeSystem("bakemesh_neg_stretchFree", (s, r) =>
            {
                var m = s.main;
                m.simulationSpace = ParticleSystemSimulationSpace.Local;
                m.scalingMode = ParticleSystemScalingMode.Local;
                r.renderMode = ParticleSystemRenderMode.Stretch;
                r.freeformStretching = true;
                r.rotateWithStretchDirection = true;
                r.lengthScale = 4f;
                r.velocityScale = 0.5f;
            });
            ps.transform.localScale = new Vector3(-2f, 1f, 0.5f);
            Emit(ps, Vector3.zero, new Vector3(0f, 2f, 0f), size: 1f, seed: 411u);
            var mf = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mf, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("bakemesh.neg.stretchFree.def", mf);
            ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mf, m_MainCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
            RecordMesh("bakemesh.neg.stretchFree.rs", mf);
            DestroyImmediate(mf);
            DestroyImmediate(ps.gameObject);
        }

        // 2h. Singular scale (0, 1, 0.5) mesh normals and tangents across alignments
        foreach (var align in new[] { ParticleSystemRenderSpace.View, ParticleSystemRenderSpace.World, ParticleSystemRenderSpace.Local })
        {
            foreach (var scaleMode in new[] { ParticleSystemScalingMode.Local, ParticleSystemScalingMode.Hierarchy })
            {
                string prefix = $"bakemesh.singular.{align}.{scaleMode}";
                var ps = MakeSystem(prefix, (s, r) =>
                {
                    var m = s.main;
                    m.simulationSpace = ParticleSystemSimulationSpace.Local;
                    m.scalingMode = scaleMode;
                    r.renderMode = ParticleSystemRenderMode.Mesh;
                    r.mesh = m_Tetra;
                    r.alignment = align;
                });
                ps.transform.localScale = new Vector3(0f, 1f, 0.5f);
                Emit(ps, Vector3.zero, Vector3.zero, size: 1f, seed: 421u);
                var ms = new Mesh();
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(ms, m_AltCam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh(prefix + ".def", ms, includeTangents: true);
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(ms, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
                RecordMesh(prefix + ".rs", ms, includeTangents: true);
                DestroyImmediate(ms);
                DestroyImmediate(ps.gameObject);
            }
        }

        // 2h2. Small, large, and extreme anisotropic Hierarchy scales on Local-aligned Mesh (both sides of singular cutoff + rotated child under collapsed parent)
        foreach (var (sTag, sVec) in new[]
        {
            ("0001", new Vector3(0.001f, 0.001f, 0.001f)),
            ("00003", new Vector3(0.0003f, 0.0003f, 0.0003f)),
            ("200000", new Vector3(200000f, 200000f, 200000f)),
            ("anisoTiny", new Vector3(1e-13f, 1f, 0.5f)),
            ("anisoDrop525e7", new Vector3(5.25e-7f, 1f, 0.5f)),
            ("anisoKeep540e7", new Vector3(5.40e-7f, 1f, 0.5f)),
            ("anisoDrop580e7", new Vector3(5.80e-7f, 1f, 0.25f)),
            ("anisoKeep610e7", new Vector3(6.10e-7f, 1f, 0.25f)),
            ("anisoKeep7e7", new Vector3(7e-7f, 1f, 0.5f)),
            ("anisoHuge", new Vector3(1e15f, 1f, 0.5f)),
        })
        {
            var ps = MakeSystem("bakemesh_small_scale_" + sTag, (s, r) =>
            {
                var m = s.main;
                m.simulationSpace = ParticleSystemSimulationSpace.Local;
                m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_Tetra;
                r.alignment = ParticleSystemRenderSpace.Local;
            });
            ps.transform.localScale = sVec;
            Emit(ps, Vector3.zero, Vector3.zero, size: 1f, seed: 422u);
            var ms = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeMesh(ms, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
            RecordMesh("bakemesh.smallScale.Local.Hierarchy." + sTag + ".rs", ms, includeTangents: true);
            DestroyImmediate(ms);
            DestroyImmediate(ps.gameObject);
        }

        foreach (var (rTag, pScale, cScale) in new[]
        {
            ("rotParentZero", new Vector3(0f, 1f, 0.5f), Vector3.one),
            ("rotParentTiny", new Vector3(1e-8f, 1f, 0.5f), Vector3.one),
            ("rotParentZeroChildScale", new Vector3(0f, 1f, 0.5f), new Vector3(2f, 0.5f, 3f)),
        })
        {
            var pGo = new GameObject("bakemesh_parent_" + rTag);
            pGo.transform.localScale = pScale;
            var ps = MakeSystem("bakemesh_child_" + rTag, (s, r) =>
            {
                var m = s.main;
                m.simulationSpace = ParticleSystemSimulationSpace.Local;
                m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                r.renderMode = ParticleSystemRenderMode.Mesh;
                r.mesh = m_Tetra;
                r.alignment = ParticleSystemRenderSpace.Local;
            });
            ps.transform.SetParent(pGo.transform, false);
            ps.transform.localRotation = Quaternion.Euler(15f, 30f, -25f);
            ps.transform.localScale = cScale;
            Emit(ps, Vector3.zero, Vector3.zero, size: 1f, seed: 423u);
            var ms = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeMesh(ms, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
            RecordMesh("bakemesh.smallScale.Local.Hierarchy." + rTag + ".rs", ms, includeTangents: true);
            DestroyImmediate(ms);
            DestroyImmediate(pGo);
        }

        // 2i. VerticalBillboard & Billboard with camera pointing away (depth <= 0) vs facing camera
        {
            var awayGo = new GameObject("AwayCam");
            awayGo.transform.position = new Vector3(7f, 4f, -6f);
            awayGo.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
            var awayCam = awayGo.AddComponent<Camera>();
            awayCam.fieldOfView = 60f;
            awayCam.aspect = 4f / 3f;

            var frontGo = new GameObject("FrontCam");
            frontGo.transform.position = new Vector3(7f, 4f, -6f);
            frontGo.transform.LookAt(Vector3.zero, Vector3.up);
            var frontCam = frontGo.AddComponent<Camera>();
            frontCam.fieldOfView = 60f;
            frontCam.aspect = 4f / 3f;

            foreach (var mode in new[] { ParticleSystemRenderMode.VerticalBillboard, ParticleSystemRenderMode.Billboard })
            {
                foreach (float sz in new[] { 2f, 200f })
                {
                    var ps = MakeSystem($"bakemesh_cam_{mode}_{sz}", (s, r) =>
                    {
                        r.renderMode = mode;
                        r.minParticleSize = 0f;
                        r.maxParticleSize = 0.5f;
                    });
                    Emit(ps, Vector3.zero, Vector3.zero, size: sz, seed: 431u);
                    var m = new Mesh();
                    string tag = $"bakemesh.camClamp.{(mode == ParticleSystemRenderMode.VerticalBillboard ? "vert" : "bill")}.s{(int)sz}";
                    ps.GetComponent<ParticleSystemRenderer>().BakeMesh(m, awayCam, ParticleSystemBakeMeshOptions.Default);
                    RecordMesh(tag + ".away", m);
                    ps.GetComponent<ParticleSystemRenderer>().BakeMesh(m, frontCam, ParticleSystemBakeMeshOptions.Default);
                    RecordMesh(tag + ".front", m);
                    DestroyImmediate(m);
                    DestroyImmediate(ps.gameObject);
                }
            }
            DestroyImmediate(awayGo);
            DestroyImmediate(frontGo);
        }

        // 2j. Velocity-aligned billboard under both perspective and orthographic cameras + sheared Hierarchy Local billboard
        {
            foreach (bool ortho in new[] { false, true })
            {
                var camGo = new GameObject("VelCam_" + ortho);
                camGo.transform.position = new Vector3(0f, 1f, -10f);
                camGo.transform.LookAt(Vector3.zero, Vector3.up);
                var cam = camGo.AddComponent<Camera>();
                cam.fieldOfView = 60f;
                cam.aspect = 4f / 3f;
                cam.orthographic = ortho;
                cam.orthographicSize = 5f;

                var ps = MakeSystem("bakemesh_vel_" + ortho, (s, r) =>
                {
                    var m = s.main; m.startRotation3D = true; m.startSize3D = true;
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    r.alignment = ParticleSystemRenderSpace.Velocity;
                    r.pivot = new Vector3(0.25f, -0.5f, 0.4f);
                });
                ps.transform.localScale = new Vector3(2f, 1f, 0.5f);
                Emit(ps, Vector3.zero, new Vector3(0.1f, 3f, 0.5f), rot3D: new Vector3(31f, 39f, 55f), size3D: new Vector3(1f, 2f, 0.5f), seed: 441u);
                var mesh = new Mesh();
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("bakemesh.billVelocity." + (ortho ? "ortho" : "persp"), mesh, includeTangents: true);
                DestroyImmediate(mesh);
                DestroyImmediate(ps.gameObject);
                DestroyImmediate(camGo);
            }

            var shearParent = new GameObject("ShearParent");
            shearParent.transform.localScale = new Vector3(10f, 1f, 1f);
            var psShear = MakeSystem("bakemesh_shear_local", (s, r) =>
            {
                var m = s.main; m.scalingMode = ParticleSystemScalingMode.Hierarchy;
                r.renderMode = ParticleSystemRenderMode.Billboard;
                r.alignment = ParticleSystemRenderSpace.Local;
            });
            psShear.transform.SetParent(shearParent.transform, false);
            psShear.transform.localRotation = Quaternion.Euler(0f, 0f, 45f);
            Emit(psShear, Vector3.zero, Vector3.zero, size: 2f, seed: 442u);
            var shearMesh = new Mesh();
            psShear.GetComponent<ParticleSystemRenderer>().BakeMesh(shearMesh, m_MainCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
            RecordMesh("bakemesh.billHierarchyShear", shearMesh);
            DestroyImmediate(shearMesh);
            DestroyImmediate(shearParent);
        }

        // 2k. Stationary Velocity-aligned billboard falls back to world axes under an oblique camera
        {
            var camGo = new GameObject("ObliqueCam");
            camGo.transform.position = new Vector3(2f, 3f, -5f);
            camGo.transform.LookAt(Vector3.zero, Vector3.up);
            var cam = camGo.AddComponent<Camera>();
            cam.fieldOfView = 60f;
            cam.aspect = 4f / 3f;

            foreach (bool withRot in new[] { false, true })
            {
                var ps = MakeSystem("bakemesh_vel0_" + withRot, (s, r) =>
                {
                    var m = s.main; m.startSize3D = true; m.startRotation3D = true; m.startSpeed = 0f;
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    r.alignment = ParticleSystemRenderSpace.Velocity;
                    r.pivot = new Vector3(0.3f, -0.4f, 1.2f);
                });
                Emit(ps, Vector3.zero, Vector3.zero,
                    rot3D: withRot ? new Vector3(20f, 35f, 50f) : Vector3.zero,
                    size3D: new Vector3(0.5f, 2f, 0.8f), seed: 443u);
                var mesh = new Mesh();
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("bakemesh.billVelocity.stationary." + (withRot ? "rot3d" : "norot"), mesh, includeTangents: true);
                DestroyImmediate(mesh);
                DestroyImmediate(ps.gameObject);
            }

            // Small nonzero, overflow, and near-parallel +Z/-Z velocities (vs zero/exact-Z fallback)
            foreach (var (vTag, vel) in new[]
            {
                ("smallY1e8", new Vector3(0f, 1e-8f, 0f)),
                ("smallY1e6", new Vector3(0f, 1e-6f, 0f)),
                ("overflow1e20", new Vector3(0f, 1e20f, 0f)),
                ("nearZpos", new Vector3(1e-5f, 2e-5f, 1f)),
                ("nearZneg", new Vector3(1e-5f, 2e-5f, -1f)),
                ("exactZpos", new Vector3(0f, 0f, 1f)),
                ("exactZneg", new Vector3(0f, 0f, -1f)),
            })
            {
                var ps = MakeSystem("bakemesh_vel_edge_" + vTag, (s, r) =>
                {
                    var m = s.main; m.startSpeed = 0f; m.startSize = 2f;
                    r.renderMode = ParticleSystemRenderMode.Billboard;
                    r.alignment = ParticleSystemRenderSpace.Velocity;
                });
                Emit(ps, Vector3.zero, vel, size: 2f, seed: 445u);
                var mesh = new Mesh();
                ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
                RecordMesh("bakemesh.billVelocity.edge." + vTag, mesh);
                DestroyImmediate(mesh);
                DestroyImmediate(ps.gameObject);
            }

            // 2l. Spherical normalDirection blend across World, Velocity, View, Horizontal and Vertical with zero and nonzero pivot
            var sphereCases = new (string, ParticleSystemRenderMode, ParticleSystemRenderSpace, Vector3)[]
            {
                ("world", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.World, Vector3.zero),
                ("velocity", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.Velocity, new Vector3(0.1f, 3f, 0.5f)),
                ("view", ParticleSystemRenderMode.Billboard, ParticleSystemRenderSpace.View, Vector3.zero),
                ("horiz", ParticleSystemRenderMode.HorizontalBillboard, ParticleSystemRenderSpace.View, Vector3.zero),
                ("vert", ParticleSystemRenderMode.VerticalBillboard, ParticleSystemRenderSpace.View, Vector3.zero),
            };
            foreach (var (name, mode, align, vel) in sphereCases)
            {
                foreach (bool usePivot in new[] { false, true })
                {
                    foreach (float nd in new[] { 0.25f, 1f })
                    {
                        var ps = MakeSystem($"bakemesh_sph_{name}_{usePivot}_{nd}", (s, r) =>
                        {
                            var m = s.main; m.startSize3D = true; m.startSpeed = 0f;
                            r.renderMode = mode;
                            r.alignment = align;
                            r.pivot = usePivot ? new Vector3(0.3f, -0.4f, 1.2f) : Vector3.zero;
                            r.normalDirection = nd;
                        });
                        Emit(ps, Vector3.zero, vel, size3D: new Vector3(0.5f, 2f, 0.8f), seed: 444u);
                        var mesh = new Mesh();
                        ps.GetComponent<ParticleSystemRenderer>().BakeMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
                        RecordMesh($"bakemesh.spherical.{name}.piv{(usePivot ? "1" : "0")}.nd{(nd < 0.5f ? "025" : "100")}", mesh);
                        DestroyImmediate(mesh);
                        DestroyImmediate(ps.gameObject);
                    }
                }
            }

            DestroyImmediate(camGo);
        }
    }

    // ------------------------------------------------------------------ 3. BakeTrailsMesh

    void RunBakeTrailsMeshTests()
    {
        // 3a. Null argument checks
        {
            var ps = MakeTrailSystem("baketrails_null");
            var r = ps.GetComponent<ParticleSystemRenderer>();
            var mesh = new Mesh();
            RecordString("baketrails.nullMesh", CatchExceptionType(() => r.BakeTrailsMesh(null)));
            RecordString("baketrails.nullCam", CatchExceptionType(() => r.BakeTrailsMesh(mesh, (Camera)null)));
            DestroyImmediate(mesh);
            DestroyImmediate(ps.gameObject);
        }

        // 3a2. Lit trail moving along +Z under both perspective and orthographic projection (normals + tangents)
        foreach (bool ortho in new[] { false, true })
        {
            var camGo = new GameObject("LitTrailCam_" + ortho);
            camGo.transform.position = new Vector3(0f, 1f, -10f);
            camGo.transform.LookAt(Vector3.zero, Vector3.up);
            var cam = camGo.AddComponent<Camera>();
            cam.fieldOfView = 60f;
            cam.aspect = 4f / 3f;
            cam.orthographic = ortho;
            cam.orthographicSize = 5f;

            var ps = MakeSystem("baketrails_litaxis_" + ortho, (s, r) =>
            {
                var t = s.trails; t.enabled = true; t.minVertexDistance = 0f;
                t.generateLightingData = true;
            });
            Emit(ps, Vector3.zero, Vector3.forward, seed: 505u);
            ps.Simulate(0.05f, false, false, false);
            ps.Simulate(0.05f, false, false, false);
            var mesh = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(mesh, cam, ParticleSystemBakeMeshOptions.Default);
            RecordMesh("baketrails.litAxis." + (ortho ? "ortho" : "persp"), mesh, includeTangents: true);
            DestroyImmediate(mesh);
            DestroyImmediate(ps.gameObject);
            DestroyImmediate(camGo);
        }

        var parent = new GameObject("BakeTrailsParent");
        parent.transform.position = new Vector3(1f, -0.5f, 0.25f);
        parent.transform.rotation = Quaternion.Euler(5f, -10f, 8f);
        parent.transform.localScale = new Vector3(1.5f, 0.5f, 2f);

        var bakeOpts = new (string, ParticleSystemBakeMeshOptions)[]
        {
            ("def", ParticleSystemBakeMeshOptions.Default),
            ("rs", ParticleSystemBakeMeshOptions.BakeRotationAndScale),
            ("pos", ParticleSystemBakeMeshOptions.BakePosition),
            ("both", ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition),
        };

        // 3b. Obsolete useTransform overloads & camera overloads
        {
            var ps = MakeTrailSystem("baketrails_opts", worldSpace: false, lifetime: 0.6f);
            ps.transform.SetParent(parent.transform, false);
            ps.transform.localPosition = new Vector3(2f, -1.5f, 3f);
            ps.transform.localRotation = Quaternion.Euler(20f, 35f, 15f);
            ps.transform.localScale = new Vector3(2f, 0.5f, 3f);

            Emit(ps, Vector3.zero, new Vector3(2f, 0.6f, -0.4f), seed: 501u);
            for (int i = 0; i < 5; i++) ps.Simulate(0.05f, true, false, false);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();

#pragma warning disable 618
            {
                var m = new Mesh(); rdr.BakeTrailsMesh(m, false); RecordMesh("baketrails.obsolete.useFalse2", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeTrailsMesh(m, true); RecordMesh("baketrails.obsolete.useTrue2", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeTrailsMesh(m, m_AltCam, false); RecordMesh("baketrails.obsolete.useFalse3", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeTrailsMesh(m, m_AltCam, true); RecordMesh("baketrails.obsolete.useTrue3", m); DestroyImmediate(m);
            }
#pragma warning restore 618
            {
                var m = new Mesh(); rdr.BakeTrailsMesh(m, ParticleSystemBakeMeshOptions.BakePosition); RecordMesh("baketrails.defaultCam.pos", m); DestroyImmediate(m);
                m = new Mesh(); rdr.BakeTrailsMesh(m, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale); RecordMesh("baketrails.altCam.rotScale", m); DestroyImmediate(m);
            }
            DestroyImmediate(ps.gameObject);
        }

        // 3c. PerParticle (worldSpace false/true) & Ribbon x simSpace (Local, World, Custom) x scalingMode x options x non-uniform & negative scale
        var trailConfigs = new (string, ParticleSystemTrailMode, bool)[]
        {
            ("ppLocal", ParticleSystemTrailMode.PerParticle, false),
            ("ppWorld", ParticleSystemTrailMode.PerParticle, true),
            ("ribbon", ParticleSystemTrailMode.Ribbon, false),
        };
        var scales = new (string, Vector3)[]
        {
            ("nonunif", new Vector3(2f, 0.5f, 3f)),
            ("neg", new Vector3(-2f, 1f, 0.5f)),
        };

        foreach (var (tName, tMode, ws) in trailConfigs)
        {
            foreach (var simSpace in new[] { ParticleSystemSimulationSpace.Local, ParticleSystemSimulationSpace.World, ParticleSystemSimulationSpace.Custom })
            {
                foreach (var scaleMode in new[] { ParticleSystemScalingMode.Hierarchy, ParticleSystemScalingMode.Local, ParticleSystemScalingMode.Shape })
                {
                    if (scaleMode == ParticleSystemScalingMode.Shape && simSpace != ParticleSystemSimulationSpace.Local)
                        continue;

                    foreach (var (sName, scl) in scales)
                    {
                        if (sName == "neg" && (simSpace == ParticleSystemSimulationSpace.Custom || scaleMode == ParticleSystemScalingMode.Shape))
                            continue;

                        string prefix = $"baketrails.{tName}.{simSpace}.{scaleMode}.{sName}";
                        var ps = MakeTrailSystem(prefix, worldSpace: ws, mode: tMode, lifetime: 0.6f);
                        var main = ps.main;
                        main.simulationSpace = simSpace;
                        if (simSpace == ParticleSystemSimulationSpace.Custom)
                            main.customSimulationSpace = m_CustomSpace;
                        main.scalingMode = scaleMode;

                        ps.transform.SetParent(parent.transform, false);
                        ps.transform.localPosition = new Vector3(2f, -1.5f, 3f);
                        ps.transform.localRotation = Quaternion.Euler(20f, 35f, 15f);
                        ps.transform.localScale = scl;

                        if (tMode == ParticleSystemTrailMode.Ribbon)
                        {
                            Emit(ps, new Vector3(0f, 0f, 0f), new Vector3(1f, 0.3f, 0f), seed: 601u);
                            Emit(ps, new Vector3(0.8f, 0.4f, 0.2f), new Vector3(1f, 0.3f, 0f), seed: 602u);
                            Emit(ps, new Vector3(1.6f, -0.2f, 0.5f), new Vector3(1f, 0.3f, 0f), seed: 603u);
                        }
                        else
                        {
                            Emit(ps, new Vector3(0.1f, -0.2f, 0.3f), new Vector3(2f, 0.6f, -0.4f), seed: 604u);
                        }
                        for (int i = 0; i < 4; i++) ps.Simulate(0.05f, true, false, false);
                        var rdr = ps.GetComponent<ParticleSystemRenderer>();

                        foreach (var (oname, opt) in bakeOpts)
                        {
                            var mesh = new Mesh();
                            rdr.BakeTrailsMesh(mesh, m_AltCam, opt);
                            RecordMesh($"{prefix}.{oname}", mesh, includeIndices: oname == "rs", maxVerts: 16);
                            DestroyImmediate(mesh);
                        }
                        DestroyImmediate(ps.gameObject);
                    }
                }
            }
        }

        // 3d. Large trail bakes (>256 indices, plus 16-bit vs 32-bit index format boundary at 65534 vs 65536 vertices)
        {
            var ps = MakeTrailSystem("baketrails_large_pp", lifetime: 2f, minVertexDistance: 0.01f);
            ps.transform.SetParent(parent.transform, false);
            ps.transform.localPosition = new Vector3(1.5f, -0.5f, 2f);
            ps.transform.localRotation = Quaternion.Euler(10f, 25f, -5f);
            ps.transform.localScale = new Vector3(1.2f, 0.8f, 1.5f);
            for (int i = 0; i < 20; i++)
                Emit(ps, new Vector3(0f, (i - 10) * 0.2f, 0f), new Vector3(1.5f, 0.1f, 0f), lifetime: 3f, seed: (uint)(1100 + i));
            for (int step = 0; step < 10; step++) ps.Simulate(0.05f, true, false, false);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();
            foreach (var (tag, opt) in new[] { ("def", ParticleSystemBakeMeshOptions.Default), ("both", ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition) })
            {
                var m = new Mesh();
                rdr.BakeTrailsMesh(m, m_AltCam, opt);
                RecordLargeTrailMesh("baketrails.large.pp." + tag, m);
                DestroyImmediate(m);
            }
            DestroyImmediate(ps.gameObject);
        }

        {
            var ps = MakeTrailSystem("baketrails_large_ribbon", mode: ParticleSystemTrailMode.Ribbon, lifetime: 2f, minVertexDistance: 0.01f);
            var main = ps.main; main.maxParticles = 128;
            ps.transform.SetParent(parent.transform, false);
            ps.transform.localPosition = new Vector3(1.5f, -0.5f, 2f);
            ps.transform.localRotation = Quaternion.Euler(10f, 25f, -5f);
            ps.transform.localScale = new Vector3(1.2f, 0.8f, 1.5f);
            var arr = new ParticleSystem.Particle[60];
            for (int i = 0; i < arr.Length; i++)
            {
                arr[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 0.15f, Mathf.Sin(i * 0.2f) * 0.5f, 0f),
                    velocity = Vector3.zero,
                    startLifetime = 10f,
                    remainingLifetime = 10f - i * 0.05f,
                    startSize = 0.5f,
                    startColor = new Color32(200, 180, 140, 255),
                    randomSeed = (uint)(1200 + i),
                };
            }
            ps.SetParticles(arr, arr.Length);
            var rdr = ps.GetComponent<ParticleSystemRenderer>();
            foreach (var (tag, opt) in new[] { ("def", ParticleSystemBakeMeshOptions.Default), ("both", ParticleSystemBakeMeshOptions.BakeRotationAndScale | ParticleSystemBakeMeshOptions.BakePosition) })
            {
                var m = new Mesh();
                rdr.BakeTrailsMesh(m, m_AltCam, opt);
                RecordLargeTrailMesh("baketrails.large.ribbon." + tag, m);
                DestroyImmediate(m);
            }
            DestroyImmediate(ps.gameObject);
        }

        foreach (var (tag, count) in new[] { ("idx16", 32767), ("idx32", 32768) })
        {
            var ps = MakeTrailSystem("baketrails_large_ribbon_" + tag, mode: ParticleSystemTrailMode.Ribbon, lifetime: 2f, minVertexDistance: 0.01f);
            var main = ps.main; main.maxParticles = count + 16;
            var arr = new ParticleSystem.Particle[count];
            for (int i = 0; i < count; i++)
            {
                arr[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 0.01f, (i & 1) * 0.05f, 0f),
                    velocity = Vector3.zero,
                    startLifetime = 1000f,
                    remainingLifetime = 1000f - i * 0.01f,
                    startSize = 0.25f,
                    startColor = new Color32(255, 255, 255, 255),
                    randomSeed = (uint)(2000 + i),
                };
            }
            ps.SetParticles(arr, count);
            var m = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordLargeTrailMesh("baketrails.large.ribbon." + tag, m);
            DestroyImmediate(m);
            DestroyImmediate(ps.gameObject);
        }

        {
            const int count = 16384;
            var ps = MakeTrailSystem("baketrails_large_pp_idx32", mode: ParticleSystemTrailMode.PerParticle, lifetime: 2f, minVertexDistance: 0f);
            var main = ps.main; main.maxParticles = count + 16;
            for (int i = 0; i < count; i++)
            {
                var ep = new ParticleSystem.EmitParams
                {
                    position = new Vector3((i % 128) * 0.1f, (i / 128) * 0.1f, 0f),
                    velocity = new Vector3(1f, 0f, 0f),
                    startLifetime = 2f,
                    startSize = 0.2f,
                    startColor = new Color32(255, 255, 255, 255),
                    randomSeed = (uint)(40000 + i),
                };
                ps.Emit(ep, 1);
            }
            ps.Simulate(0.05f, true, false, false);
            var m = new Mesh();
            ps.GetComponent<ParticleSystemRenderer>().BakeTrailsMesh(m, m_MainCam, ParticleSystemBakeMeshOptions.Default);
            RecordLargeTrailMesh("baketrails.large.pp.idx32", m);
            DestroyImmediate(m);
            DestroyImmediate(ps.gameObject);
        }

        DestroyImmediate(parent);
    }

    void RecordLargeTrailMesh(string key, Mesh mesh)
    {
        var sub = mesh.GetSubMesh(0);
        var b = mesh.bounds;
        var sb = sub.bounds;
        var verts = mesh.vertices;
        var tris = mesh.triangles;
        RecordInts(key + ".meta", new[]
        {
            (int)mesh.indexFormat,
            mesh.vertexCount,
            (int)mesh.GetIndexCount(0),
            sub.vertexCount,
            sub.indexCount,
        });
        RecordFloats(key + ".bounds", new[] { b.center.x, b.center.y, b.center.z, b.size.x, b.size.y, b.size.z });
        RecordFloats(key + ".subbounds", new[] { sb.center.x, sb.center.y, sb.center.z, sb.size.x, sb.size.y, sb.size.z });
        if (verts.Length > 0)
        {
            int[] sampleVerts = { 0, 1, verts.Length / 2 - 1, verts.Length / 2, verts.Length - 2, verts.Length - 1 };
            var pos = new List<float>(sampleVerts.Length * 3);
            foreach (int idx in sampleVerts)
            {
                int v = Mathf.Clamp(idx, 0, verts.Length - 1);
                var p = verts[v];
                pos.Add(p.x); pos.Add(p.y); pos.Add(p.z);
            }
            RecordFloats(key + ".pos", pos);
        }
        if (tris.Length > 0)
        {
            int headLen = Math.Min(12, tris.Length);
            var head = new int[headLen];
            Array.Copy(tris, 0, head, 0, headLen);
            RecordInts(key + ".idxHead", head);

            int tailLen = Math.Min(12, tris.Length);
            var tail = new int[tailLen];
            Array.Copy(tris, tris.Length - tailLen, tail, 0, tailLen);
            RecordInts(key + ".idxTail", tail);
        }
    }

    // ------------------------------------------------------------------ 4. BakeTexture & BakeTrailsTexture

    void RecordTextureSlice(string key, Texture2D tex, int bakedFloatCount, int extraTailFloats = 0, int tailStartFloat = -1)
    {
        if (tex == null)
        {
            RecordInts(key + ".meta", new[] { 0, 0, 0 });
            return;
        }
        RecordInts(key + ".meta", new[] { tex.width, tex.height, (int)tex.format });
        var pixels = tex.GetPixels();
        var floats = new float[pixels.Length * 4];
        for (int i = 0; i < pixels.Length; i++)
        {
            floats[i * 4 + 0] = pixels[i].r;
            floats[i * 4 + 1] = pixels[i].g;
            floats[i * 4 + 2] = pixels[i].b;
            floats[i * 4 + 3] = pixels[i].a;
        }
        int headCount = Math.Min(bakedFloatCount, 24);
        var head = new List<float>(headCount);
        for (int i = 0; i < headCount && i < floats.Length; i++) head.Add(floats[i]);
        RecordFloats(key + ".head", head);

        if (extraTailFloats > 0)
        {
            int tailStart = tailStartFloat >= 0 ? tailStartFloat : Math.Max(0, bakedFloatCount);
            if (tailStart < floats.Length)
            {
                int tailLen = Math.Min(extraTailFloats, floats.Length - tailStart);
                var tail = new List<float>(tailLen + 4);
                for (int i = 0; i < tailLen; i++) tail.Add(floats[tailStart + i]);
                for (int i = Math.Max(0, floats.Length - 4); i < floats.Length; i++) tail.Add(floats[i]);
                RecordFloats(key + ".tail", tail);
            }
        }
    }

    static Texture2D MakeSentinelTexture(int width, int height)
    {
        var tex = new Texture2D(width, height, TextureFormat.RGBAFloat, false);
        var cols = new Color[width * height];
        for (int i = 0; i < cols.Length; i++)
            cols[i] = new Color(77.25f, -33.5f, 12.75f, 99.0f);
        tex.SetPixels(cols);
        tex.Apply(false, false);
        return tex;
    }

    void RunBakeTextureTests()
    {
        var ps = MakeTrailSystem("baketex_sys", worldSpace: false, lifetime: 0.6f);
        var main = ps.main;
        main.simulationSpace = ParticleSystemSimulationSpace.Local;
        main.scalingMode = ParticleSystemScalingMode.Hierarchy;
        main.startRotation3D = true;
        ps.transform.position = new Vector3(2f, -1.5f, 3f);
        ps.transform.rotation = Quaternion.Euler(20f, 35f, 15f);
        ps.transform.localScale = new Vector3(2f, 0.5f, 3f);

        var rdr = ps.GetComponent<ParticleSystemRenderer>();
        rdr.renderMode = ParticleSystemRenderMode.Mesh;
        rdr.mesh = m_Tetra;
        rdr.alignment = ParticleSystemRenderSpace.Local;

        Emit(ps, new Vector3(-0.3f, 0.25f, 0.1f), new Vector3(2f, 0.6f, -0.4f),
            rot3D: new Vector3(15f, 25f, 35f), size3D: new Vector3(0.4f, 0.6f, 0.8f), seed: 701u);
        for (int i = 0; i < 4; i++) ps.Simulate(0.05f, true, false, false);

        var texOpts = new (string, ParticleSystemBakeTextureOptions, bool)[]
        {
            ("pvDef", ParticleSystemBakeTextureOptions.PerVertex, false),
            ("pvRS", ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale, false),
            ("pvPos", ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakePosition, false),
            ("pvBoth", ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale | ParticleSystemBakeTextureOptions.BakePosition, false),
            ("ppRS", ParticleSystemBakeTextureOptions.PerParticle | ParticleSystemBakeTextureOptions.BakeRotationAndScale | ParticleSystemBakeTextureOptions.IncludeParticleIndices, true),
            ("ppPos", ParticleSystemBakeTextureOptions.PerParticle | ParticleSystemBakeTextureOptions.BakePosition | ParticleSystemBakeTextureOptions.IncludeParticleIndices, true),
        };

        // 4a. Fresh null textures across options (sample only written baked data, not uninitialized padding)
        foreach (var (oname, opt, perParticleIdx) in texOpts)
        {
            Texture2D vt = null, it = null;
            int n = rdr.BakeTexture(ref vt, ref it, m_AltCam, opt);
            RecordInt("baketex.mesh." + oname + ".n", n);
            RecordTextureSlice("baketex.mesh." + oname + ".v", vt, 24);
            // 16-bit PerVertex packs 2 indices per RFloat pixel (n/2 pixels = 2*n RGBA floats);
            // IncludeParticleIndices writes n RGFloat pixels (n*4 RGBA floats).
            int idxFloats = perParticleIdx ? Math.Min(n * 4, 24) : Math.Min((n / 2) * 4, 24);
            RecordTextureSlice("baketex.mesh." + oname + ".i", it, idxFloats);
            if (vt != null) DestroyImmediate(vt);
            if (it != null) DestroyImmediate(it);
        }

        // 4b. Pre-filled larger textures passed into BakeTexture (verify deterministic sentinel tail preservation!)
        {
            var vt = MakeSentinelTexture(32, 32);
            var it = MakeSentinelTexture(32, 32);
            var refMesh = new Mesh();
            rdr.BakeMesh(refMesh, m_AltCam, ParticleSystemBakeMeshOptions.BakeRotationAndScale);
            int vertCount = refMesh.vertexCount;
            DestroyImmediate(refMesh);

            int n = rdr.BakeTexture(ref vt, ref it, m_AltCam,
                ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale);
            RecordInts("baketex.prefilled.mesh.counts", new[] { n, vertCount });
            // vt is RGBAFloat (4 floats/pixel); 4 vertices * 13 floats = 52 floats, tail starts well past at 200
            RecordTextureSlice("baketex.prefilled.mesh.v", vt, 24, extraTailFloats: 16, tailStartFloat: 200);
            // it is RGBAFloat (4 floats/pixel); 12 uint16 indices packed into 6 floats; tail starts past 12 floats at 16
            RecordTextureSlice("baketex.prefilled.mesh.i", it, 6, extraTailFloats: 16, tailStartFloat: 16);
            DestroyImmediate(vt);
            DestroyImmediate(it);
        }

        // 4c. Mesh BakeTexture without indices texture (throws InvalidOperationException) & undersized textures (must resize)
        {
            var vt0 = MakeSentinelTexture(2, 2);
            RecordString("baketex.mesh.noIndicesTex", CatchExceptionType(() =>
                rdr.BakeTexture(ref vt0, m_AltCam,
                    ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale)));
            DestroyImmediate(vt0);

            var vt = MakeSentinelTexture(2, 2);
            var it = MakeSentinelTexture(2, 2);
            int n = rdr.BakeTexture(ref vt, ref it, m_AltCam,
                ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale);
            RecordInt("baketex.undersized.mesh.n", n);
            RecordTextureSlice("baketex.undersized.mesh.v", vt, 24);
            RecordTextureSlice("baketex.undersized.mesh.i", it, 6);
            DestroyImmediate(vt);
            DestroyImmediate(it);
        }

        // 4d. BakeTrailsTexture: options + pre-filled larger texture sentinel tail
        foreach (var (oname, opt) in new[]
        {
            ("def", ParticleSystemBakeTextureOptions.Default),
            ("rs", ParticleSystemBakeTextureOptions.BakeRotationAndScale),
            ("pos", ParticleSystemBakeTextureOptions.BakePosition),
            ("both", ParticleSystemBakeTextureOptions.BakeRotationAndScale | ParticleSystemBakeTextureOptions.BakePosition),
        })
        {
            Texture2D vt = null, it = null;
            int n = rdr.BakeTrailsTexture(ref vt, ref it, m_AltCam, opt);
            RecordInt("baketex.trails." + oname + ".n", n);
            RecordTextureSlice("baketex.trails." + oname + ".v", vt, 24);
            RecordTextureSlice("baketex.trails." + oname + ".i", it, Math.Min(n * 4, 24));
            if (vt != null) DestroyImmediate(vt);
            if (it != null) DestroyImmediate(it);
        }

        {
            var vt = MakeSentinelTexture(32, 32);
            var it = MakeSentinelTexture(32, 32);
            int n = rdr.BakeTrailsTexture(ref vt, ref it, m_AltCam,
                ParticleSystemBakeTextureOptions.BakeRotationAndScale | ParticleSystemBakeTextureOptions.BakePosition);
            RecordInt("baketex.prefilled.trails.n", n);
            RecordTextureSlice("baketex.prefilled.trails.v", vt, 24, extraTailFloats: 16, tailStartFloat: 400);
            RecordTextureSlice("baketex.prefilled.trails.i", it, Math.Min(n, 24), extraTailFloats: 16, tailStartFloat: n + 16);
            DestroyImmediate(vt);
            DestroyImmediate(it);
        }

        DestroyImmediate(ps.gameObject);

        // 4e. BakeTrailsTexture beyond 256 indices (PerParticle & Ribbon, PerVertex & PerParticle, and pre-allocated texture reuse/resize)
        foreach (var (tag, pCount, steps) in new[] { ("med", 5, 10), ("big", 20, 10) })
        {
            var tps = MakeTrailSystem("baketex_large_pp_" + tag, lifetime: 2f, minVertexDistance: 0.01f);
            var tm = tps.main; tm.maxParticles = 64;
            for (int i = 0; i < pCount; i++)
                Emit(tps, new Vector3(0f, i * 0.3f, 0f), new Vector3(1.5f, 0.1f, 0f), lifetime: 3f, seed: (uint)(1500 + i));
            for (int s = 0; s < steps; s++) tps.Simulate(0.05f, true, false, false);
            var trdr = tps.GetComponent<ParticleSystemRenderer>();
            var refMesh = new Mesh();
            trdr.BakeTrailsMesh(refMesh, m_AltCam, ParticleSystemBakeMeshOptions.Default);
            int vCount = refMesh.vertexCount;
            DestroyImmediate(refMesh);
            foreach (var (oname, opt, perVert) in new[]
            {
                ("pv", ParticleSystemBakeTextureOptions.PerVertex, true),
                ("pp", ParticleSystemBakeTextureOptions.Default, false),
            })
            {
                Texture2D vt = null, it = null;
                int n = trdr.BakeTrailsTexture(ref vt, ref it, m_AltCam, opt);
                RecordInt($"baketex.trails.large.pp.{tag}.{oname}.n", n);
                int vFloats = (perVert ? vCount : vCount / 2) * 6;
                RecordRFloatSlice($"baketex.trails.large.pp.{tag}.{oname}.v", vt, vFloats);
                RecordRFloatSlice($"baketex.trails.large.pp.{tag}.{oname}.i", it, n);
                if (vt != null) DestroyImmediate(vt);
                if (it != null) DestroyImmediate(it);
            }
            DestroyImmediate(tps.gameObject);
        }

        foreach (var (tag, count, cap) in new[] { ("354", 60, 64), ("594", 100, 128) })
        {
            var tps = MakeTrailSystem("baketex_large_ribbon_" + tag, mode: ParticleSystemTrailMode.Ribbon, lifetime: 2f, minVertexDistance: 0.01f);
            var tm = tps.main; tm.maxParticles = cap;
            tps.transform.position = new Vector3(1f, -0.5f, 2f);
            tps.transform.rotation = Quaternion.Euler(10f, 20f, -5f);
            tps.transform.localScale = new Vector3(1.5f, 0.75f, 2f);
            var arr = new ParticleSystem.Particle[count];
            for (int i = 0; i < count; i++)
            {
                arr[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 0.1f, Mathf.Sin(i * 0.25f) * 0.4f, 0f),
                    velocity = Vector3.zero,
                    startLifetime = 10f,
                    remainingLifetime = 10f - i * 0.05f,
                    startSize = 0.4f,
                    startColor = new Color32(210, 170, 130, 255),
                    randomSeed = (uint)(1600 + i),
                };
            }
            tps.SetParticles(arr, count);
            var trdr = tps.GetComponent<ParticleSystemRenderer>();
            foreach (var (oname, opt, perVert) in new[]
            {
                ("pv", ParticleSystemBakeTextureOptions.PerVertex, true),
                ("pp", ParticleSystemBakeTextureOptions.Default, false),
                ("pvBoth", ParticleSystemBakeTextureOptions.PerVertex | ParticleSystemBakeTextureOptions.BakeRotationAndScale | ParticleSystemBakeTextureOptions.BakePosition, true),
            })
            {
                Texture2D vt = null, it = null;
                int n = trdr.BakeTrailsTexture(ref vt, ref it, m_AltCam, opt);
                RecordInt($"baketex.trails.large.ribbon.{tag}.{oname}.n", n);
                int vFloats = (perVert ? count * 2 : count) * 6;
                RecordRFloatSlice($"baketex.trails.large.ribbon.{tag}.{oname}.v", vt, vFloats);
                RecordRFloatSlice($"baketex.trails.large.ribbon.{tag}.{oname}.i", it, n);
                if (vt != null) DestroyImmediate(vt);
                if (it != null) DestroyImmediate(it);
            }
            DestroyImmediate(tps.gameObject);
        }

        // Pre-allocated RFloat(16,16) reuse vs resize boundary around 256 indices & buffer capacity
        foreach (var (tag, count, maxP) in new[] { ("fit252_cap64", 43, 64), ("grow258_cap64", 44, 64), ("fit252_cap128", 43, 128) })
        {
            var tps = MakeTrailSystem("baketex_reuse_" + tag, mode: ParticleSystemTrailMode.Ribbon, lifetime: 2f, minVertexDistance: 0.01f);
            var tm = tps.main; tm.maxParticles = maxP;
            var arr = new ParticleSystem.Particle[count];
            for (int i = 0; i < count; i++)
            {
                arr[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 0.1f, 0f, 0f),
                    velocity = Vector3.zero,
                    startLifetime = 10f,
                    remainingLifetime = 10f - i * 0.05f,
                    startSize = 0.4f,
                    startColor = new Color32(255, 255, 255, 255),
                    randomSeed = (uint)(1800 + i),
                };
            }
            tps.SetParticles(arr, count);
            var trdr = tps.GetComponent<ParticleSystemRenderer>();
            var vt = new Texture2D(36, 36, TextureFormat.RFloat, false);
            var it = new Texture2D(16, 16, TextureFormat.RFloat, false);
            int n = trdr.BakeTrailsTexture(ref vt, ref it, m_MainCam, ParticleSystemBakeTextureOptions.PerVertex);
            RecordInt($"baketex.trails.reuse.{tag}.n", n);
            RecordRFloatSlice($"baketex.trails.reuse.{tag}.v", vt, count * 2 * 6);
            RecordRFloatSlice($"baketex.trails.reuse.{tag}.i", it, n);
            DestroyImmediate(vt);
            DestroyImmediate(it);
            DestroyImmediate(tps.gameObject);
        }

        // Pre-allocated sentinel RGBAFloat(32,32) with >256 indices preserves sentinel tail
        {
            const int count = 60;
            var tps = MakeTrailSystem("baketex_reuse_sentinel354", mode: ParticleSystemTrailMode.Ribbon, lifetime: 2f, minVertexDistance: 0.01f);
            var tm = tps.main; tm.maxParticles = 64;
            var arr = new ParticleSystem.Particle[count];
            for (int i = 0; i < count; i++)
            {
                arr[i] = new ParticleSystem.Particle
                {
                    position = new Vector3(i * 0.1f, Mathf.Sin(i * 0.25f) * 0.4f, 0f),
                    velocity = Vector3.zero,
                    startLifetime = 10f,
                    remainingLifetime = 10f - i * 0.05f,
                    startSize = 0.4f,
                    startColor = new Color32(255, 255, 255, 255),
                    randomSeed = (uint)(1900 + i),
                };
            }
            tps.SetParticles(arr, count);
            var trdr = tps.GetComponent<ParticleSystemRenderer>();
            var vt = MakeSentinelTexture(48, 48);
            var it = MakeSentinelTexture(32, 32);
            int n = trdr.BakeTrailsTexture(ref vt, ref it, m_MainCam, ParticleSystemBakeTextureOptions.PerVertex);
            RecordInt("baketex.trails.reuse.sentinel354.n", n);
            RecordTextureSlice("baketex.trails.reuse.sentinel354.v", vt, 24, extraTailFloats: 16, tailStartFloat: count * 2 * 6 + 64);
            RecordTextureSlice("baketex.trails.reuse.sentinel354.i", it, 24, extraTailFloats: 16, tailStartFloat: n + 32);
            DestroyImmediate(vt);
            DestroyImmediate(it);
            DestroyImmediate(tps.gameObject);
        }
    }

    void RecordRFloatSlice(string key, Texture2D tex, int writtenFloats)
    {
        if (tex == null)
        {
            RecordInts(key + ".meta", new[] { 0, 0, 0 });
            return;
        }
        RecordInts(key + ".meta", new[] { tex.width, tex.height, (int)tex.format });
        var pixels = tex.GetPixels();
        int total = pixels.Length;
        int n = Math.Min(writtenFloats, total);
        int headLen = Math.Min(n, 24);
        var head = new List<float>(headLen);
        for (int i = 0; i < headLen; i++) head.Add(pixels[i].r);
        RecordFloats(key + ".head", head);
        if (n > 0)
        {
            int endLen = Math.Min(n, 24);
            int start = n - endLen;
            var end = new List<float>(endLen);
            for (int i = start; i < n; i++) end.Add(pixels[i].r);
            RecordFloats(key + ".end", end);
        }
    }
}
