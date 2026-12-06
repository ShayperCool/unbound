using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Measures Unity 6000.0.71f1 3D Particle World collision voxel-cache scheduling and staleness:
/// 1. Per-frame ray budget rounding up to multiples of four (QualitySettings.particleRaycastBudget).
/// 2. Budget sharing across active systems vs stopped-empty and paused systems.
/// 3. Four-particle newborn collision chunks advancing the rolling ray offset vs SetParticles.
/// 4. Simulate() after Play() always using a zero ray budget (reading only cached planes).
/// 5. Stale cached planes when colliders move away, disable, deactivate, or are destroyed
///    (bounces, GetCollisionEvents, and OnParticleCollision delivery).
/// 6. Moved collider within sweep reach refreshing the cached plane on the next query frame
///    (High vs Medium vs Low) and multi-frame rolling budget pressure.
/// 7. voxelSize clamping to >= 1e-4, mid-flight voxelSize changes preserving cached entries,
///    and 4-voxel sweep reach scaling with voxelSize.
/// Writes values.jsonl into $PARTICLECOLLISIONCACHE_OUT (tests/value_probe.py).
/// </summary>
public class ParticleCollisionCacheProbe : MonoBehaviour
{
    const string Variable = "PARTICLECOLLISIONCACHE_OUT";

    static StreamWriter s_Output;
    static readonly List<ParticleCollisionEvent> s_Events = new List<ParticleCollisionEvent>();
    static readonly ParticleSystem.Particle[] s_Buf = new ParticleSystem.Particle[32];

    static string F(float v) => float.IsNaN(v) ? "null" : v.ToString("R", CultureInfo.InvariantCulture);
    static string S(string v) => "\"" + (v ?? "none").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
    static void Row(string key, string json) => s_Output.Write("{\"k\":" + S(key) + ",\"v\":" + json + "}\n");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("ParticleCollisionCacheProbe").AddComponent<ParticleCollisionCacheProbe>();
    }

    class CollisionListener : MonoBehaviour
    {
        public int Count;
        void OnParticleCollision(GameObject other) => Count++;
    }

    IEnumerator Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        s_Output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));

        int origBudget = QualitySettings.particleRaycastBudget;
        Physics.simulationMode = SimulationMode.Script;
        Time.captureDeltaTime = 0.02f;
        yield return null;

        yield return RunBudgetRounding();
        yield return RunBudgetSharing();
        yield return RunNewbornChunks();
        yield return RunSimulateZeroBudget();
        yield return RunStaleColliders();
        yield return RunMovedRefreshAndRolling();
        yield return RunVoxelSizeControls();

        QualitySettings.particleRaycastBudget = origBudget;
        Time.captureDeltaTime = 0f;

        s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
        s_Output.Dispose();
        s_Output = null;
        EditorApplication.Exit(0);
    }

    static GameObject MakeBox(string name, Vector3 pos, Vector3 size)
    {
        var go = new GameObject(name);
        go.transform.position = pos;
        go.AddComponent<BoxCollider>().size = size;
        return go;
    }

    static ParticleSystem MakeSpreadSystem(string name, ParticleSystemCollisionQuality quality, int count,
        float height, float speed, float voxelSize, bool useBurst, float spreadRadius = 20f)
    {
        var go = new GameObject(name);
        go.SetActive(false);
        go.transform.SetPositionAndRotation(new Vector3(0f, height, 0f),
            useBurst ? Quaternion.Euler(180f, 0f, 0f) : Quaternion.Euler(90f, 0f, 0f));
        var ps = go.AddComponent<ParticleSystem>();
        ps.useAutoRandomSeed = false;
        ps.randomSeed = 12345u;
        var main = ps.main;
        main.playOnAwake = false;
        main.loop = false;
        main.startLifetime = 5f;
        main.startSpeed = speed;
        main.startSize = 0.2f;
        main.simulationSpace = ParticleSystemSimulationSpace.World;
        main.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
        var shape = ps.shape;
        shape.enabled = useBurst;
        if (useBurst)
        {
            shape.shapeType = ParticleSystemShapeType.SingleSidedEdge;
            shape.radius = spreadRadius;
            shape.radiusMode = ParticleSystemShapeMultiModeValue.BurstSpread;
        }
        var emission = ps.emission;
        emission.rateOverTime = 0f;
        if (useBurst)
            emission.SetBursts(new[] { new ParticleSystem.Burst(0f, (short)count) });
        var c = ps.collision;
        c.enabled = true;
        c.type = ParticleSystemCollisionType.World;
        c.mode = ParticleSystemCollisionMode.Collision3D;
        c.quality = quality;
        c.voxelSize = voxelSize;
        c.bounce = 1f;
        c.dampen = 0f;
        c.lifetimeLoss = 0f;
        go.SetActive(true);
        if (!useBurst)
        {
            var seeded = new ParticleSystem.Particle[count];
            for (int i = 0; i < count; i++)
            {
                seeded[i] = new ParticleSystem.Particle
                {
                    position = new Vector3((i - count / 2) * 3f, height, 0f),
                    velocity = new Vector3(0f, -speed, 0f),
                    startLifetime = 5f,
                    remainingLifetime = 5f,
                    startSize = 0.2f,
                    randomSeed = (uint)(1000 + i),
                };
            }
            ps.SetParticles(seeded, count);
        }
        return ps;
    }

    static ParticleSystem MakeSingleColumnSystem(string name, ParticleSystemCollisionQuality quality, int count,
        float height, float speed, float voxelSize, bool sendMessages = false)
    {
        var go = new GameObject(name);
        go.SetActive(false);
        go.transform.SetPositionAndRotation(new Vector3(0f, height, 0f), Quaternion.Euler(90f, 0f, 0f));
        var ps = go.AddComponent<ParticleSystem>();
        ps.useAutoRandomSeed = false;
        ps.randomSeed = 777u;
        var main = ps.main;
        main.playOnAwake = false;
        main.loop = false;
        main.startLifetime = 5f;
        main.startSpeed = speed;
        main.startSize = 0.2f;
        main.simulationSpace = ParticleSystemSimulationSpace.World;
        main.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
        var shape = ps.shape;
        shape.enabled = false;
        var emission = ps.emission;
        emission.rateOverTime = 0f;
        emission.SetBursts(new[] { new ParticleSystem.Burst(0f, (short)count) });
        var c = ps.collision;
        c.enabled = true;
        c.type = ParticleSystemCollisionType.World;
        c.mode = ParticleSystemCollisionMode.Collision3D;
        c.quality = quality;
        c.voxelSize = voxelSize;
        c.bounce = 1f;
        c.dampen = 0f;
        c.lifetimeLoss = 0f;
        c.sendCollisionMessages = sendMessages;
        go.SetActive(true);
        return ps;
    }

    static string BouncedSlotsJson(ParticleSystem ps)
    {
        int n = ps.GetParticles(s_Buf);
        var sb = new StringBuilder("[");
        bool first = true;
        for (int i = 0; i < n; i++)
        {
            if (s_Buf[i].velocity.y > 0f)
            {
                if (!first) sb.Append(',');
                sb.Append(i);
                first = false;
            }
        }
        sb.Append(']');
        return sb.ToString();
    }

    static string ParticlesYVyJson(ParticleSystem ps)
    {
        int n = ps.GetParticles(s_Buf);
        var sb = new StringBuilder("[");
        for (int i = 0; i < n; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append('[').Append(F(s_Buf[i].position.y)).Append(',').Append(F(s_Buf[i].velocity.y)).Append(']');
        }
        sb.Append(']');
        return sb.ToString();
    }

    static void Cleanup(params GameObject[] objects)
    {
        for (int i = 0; i < objects.Length; i++)
            if (objects[i] != null) DestroyImmediate(objects[i]);
        Physics.SyncTransforms();
    }

    // 1. Per-frame ray budget rounding up to multiples of four.
    IEnumerator RunBudgetRounding()
    {
        int[] budgets = { 0, 1, 2, 3, 4, 5, 8, 9 };
        foreach (int budget in budgets)
        {
            QualitySettings.particleRaycastBudget = budget;
            var box = MakeBox("box_round", new Vector3(0f, -1f, 0f), new Vector3(200f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_round_" + budget, ParticleSystemCollisionQuality.Medium,
                count: 12, height: 0.45f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            ps.Play();
            yield return null; // frame 0 queries slots [0..rounded)
            QualitySettings.particleRaycastBudget = 0;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 1; f < 9; f++) yield return null;

            Row("budget_round/b" + budget + "/slots", BouncedSlotsJson(ps));
            Row("budget_round/b" + budget + "/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }
    }

    // 2. Active vs stopped-empty vs paused vs playing extra system under budget = 2.
    IEnumerator RunBudgetSharing()
    {
        string[] modes = { "none", "stopped_empty", "paused", "playing" };
        foreach (string mode in modes)
        {
            QualitySettings.particleRaycastBudget = 2;
            var box = MakeBox("box_share", new Vector3(0f, -1f, 0f), new Vector3(200f, 2f, 20f));
            Physics.SyncTransforms();
            var lowA = MakeSpreadSystem("share_lowA", ParticleSystemCollisionQuality.Low,
                count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            var lowB = MakeSpreadSystem("share_lowB", ParticleSystemCollisionQuality.Low,
                count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            ParticleSystem extra = null;
            if (mode != "none")
            {
                extra = MakeSpreadSystem("share_extra", ParticleSystemCollisionQuality.Medium,
                    count: 4, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            }
            lowA.Play();
            lowB.Play();
            if (extra != null)
            {
                if (mode == "stopped_empty")
                {
                    extra.Clear();
                }
                else if (mode == "paused")
                {
                    extra.Play();
                    extra.Pause();
                }
                else if (mode == "playing")
                {
                    extra.Play();
                }
            }
            for (int f = 0; f < 5; f++) yield return null;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 26; f++) yield return null;

            Row("budget_share/" + mode + "/lowA", BouncedSlotsJson(lowA));
            Row("budget_share/" + mode + "/lowB", BouncedSlotsJson(lowB));
            Cleanup(lowA.gameObject, lowB.gameObject, extra != null ? extra.gameObject : null, box);
        }
    }

    // 3. Newborn 4-particle chunks advancing rolling ray offset vs SetParticles.
    IEnumerator RunNewbornChunks()
    {
        QualitySettings.particleRaycastBudget = 4096;
        int[] burstCounts = { 1, 4, 5, 6, 8, 9, 10 };
        foreach (int count in burstCounts)
        {
            var box = MakeBox("box_chunk", new Vector3(0f, -1f, 0f), new Vector3(200f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_burst_" + count, ParticleSystemCollisionQuality.Low,
                count: count, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: true);
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 26; f++) yield return null;

            Row("newborn_chunks/burst" + count + "/slots", BouncedSlotsJson(ps));
            Row("newborn_chunks/burst" + count + "/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }

        // Control: SetParticles(6) before Play skips newborn chunking so frame 4 queries [0..5].
        {
            var box = MakeBox("box_set6", new Vector3(0f, -1f, 0f), new Vector3(200f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_set6", ParticleSystemCollisionQuality.Low,
                count: 6, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, useBurst: false);
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 26; f++) yield return null;

            Row("newborn_chunks/set6/slots", BouncedSlotsJson(ps));
            Row("newborn_chunks/set6/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }
    }

    // 4. Simulate() always passes a zero ray budget, even right after Play() had rays assigned.
    IEnumerator RunSimulateZeroBudget()
    {
        QualitySettings.particleRaycastBudget = 4096;

        // 4a. Seed 1 particle before Play so frame 0 receives rays, with box out of reach (nothing
        // cached), pause, move box in reach, Simulate -> zero rays, falls through at vy = -5.
        {
            var box = MakeBox("box_sim_miss", new Vector3(0f, -50f, 0f), new Vector3(20f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_sim_miss", ParticleSystemCollisionQuality.Medium,
                count: 1, height: 1.5f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            ps.Play();
            yield return null;
            ps.Pause();
            box.transform.position = new Vector3(0f, -1f, 0f);
            Physics.SyncTransforms();
            for (int s = 0; s < 25; s++) ps.Simulate(0.02f, true, false, false);
            Row("simulate_zero/after_play_uncached/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }

        // 4b. Seed 1 particle before Play with box in reach (frame 0 queries and caches plane),
        // pause, move box away, Simulate -> collides with cached plane and bounces at vy = +5.
        {
            var box = MakeBox("box_sim_hit", new Vector3(0f, -1f, 0f), new Vector3(20f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_sim_hit", ParticleSystemCollisionQuality.Medium,
                count: 1, height: 0.8f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            ps.Play();
            yield return null;
            ps.Pause();
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int s = 0; s < 12; s++) ps.Simulate(0.02f, true, false, false);
            Row("simulate_zero/after_play_cached/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }
    }

    // 5. Stale cached plane when collider moves away, disables, deactivates, or is destroyed.
    IEnumerator RunStaleColliders()
    {
        QualitySettings.particleRaycastBudget = 4096;
        string[] actions = { "moved", "disabled", "deactivated", "destroyed" };
        foreach (string action in actions)
        {
            var box = MakeBox("box_stale_" + action, new Vector3(0f, -1f, 0f), new Vector3(20f, 2f, 20f));
            var boxListener = box.AddComponent<CollisionListener>();
            Physics.SyncTransforms();
            var ps = MakeSingleColumnSystem("ps_stale_" + action, ParticleSystemCollisionQuality.Low,
                count: 2, height: 1.5f, speed: 3.2f, voxelSize: 0.5f, sendMessages: true);
            var psListener = ps.gameObject.AddComponent<CollisionListener>();
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;

            if (action == "moved")
            {
                box.transform.position = new Vector3(0f, -50f, 0f);
                Physics.SyncTransforms();
            }
            else if (action == "disabled")
            {
                box.GetComponent<BoxCollider>().enabled = false;
                Physics.SyncTransforms();
            }
            else if (action == "deactivated")
            {
                box.SetActive(false);
                Physics.SyncTransforms();
            }
            else if (action == "destroyed")
            {
                DestroyImmediate(box);
                Physics.SyncTransforms();
            }

            int eventCount = 0;
            for (int f = 5; f < 28; f++)
            {
                yield return null;
                if (box != null) eventCount += ps.GetCollisionEvents(box, s_Events);
            }
            Row("stale_collider/" + action + "/slots", BouncedSlotsJson(ps));
            Row("stale_collider/" + action + "/yvy", ParticlesYVyJson(ps));
            Row("stale_collider/" + action + "/events", "[" + eventCount + "," + (boxListener != null ? boxListener.Count : 0) + "," + psListener.Count + "]");
            Cleanup(ps.gameObject, box);
        }
    }

    // 6. Moved collider within sweep reach refreshes cache on next query frame + rolling budget window.
    IEnumerator RunMovedRefreshAndRolling()
    {
        QualitySettings.particleRaycastBudget = 4096;
        ParticleSystemCollisionQuality[] qualities =
        {
            ParticleSystemCollisionQuality.High,
            ParticleSystemCollisionQuality.Medium,
            ParticleSystemCollisionQuality.Low,
        };
        foreach (var q in qualities)
        {
            var box = MakeBox("box_refresh_" + q, new Vector3(0f, -1f, 0f), new Vector3(20f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSingleColumnSystem("ps_refresh_" + q, q,
                count: 2, height: 1.5f, speed: 3.2f, voxelSize: 0.5f);
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;
            // Move box top from y = 0 down to y = -0.35 (within 4-voxel reach = 2.0).
            box.transform.position = new Vector3(0f, -1.35f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 32; f++) yield return null;

            Row("moved_refresh/" + q.ToString().ToLowerInvariant() + "/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }

        // Multi-frame rolling budget: budget = 4 over 12 spread particles in Medium across 2 frames -> [0..7].
        {
            QualitySettings.particleRaycastBudget = 4;
            var box = MakeBox("box_rolling", new Vector3(0f, -1f, 0f), new Vector3(200f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSpreadSystem("ps_rolling", ParticleSystemCollisionQuality.Medium,
                count: 12, height: 0.8f, speed: 5f, voxelSize: 0.5f, useBurst: false);
            ps.Play();
            yield return null; // frame 0 queries [0..3]
            yield return null; // frame 1 queries [4..7]
            QualitySettings.particleRaycastBudget = 0;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 2; f < 12; f++) yield return null;

            Row("rolling_budget/two_frames/slots", BouncedSlotsJson(ps));
            Row("rolling_budget/two_frames/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }
    }

    // 7. voxelSize clamping, mid-flight voxelSize change preserving cache, and 4-voxel sweep reach.
    IEnumerator RunVoxelSizeControls()
    {
        QualitySettings.particleRaycastBudget = 4096;

        // 7a. Clamping readback.
        {
            var ps = MakeSingleColumnSystem("ps_vclamp", ParticleSystemCollisionQuality.Low,
                count: 1, height: 1f, speed: 1f, voxelSize: 0.5f);
            var c = ps.collision;
            c.voxelSize = -1f;
            float vNeg = c.voxelSize;
            c.voxelSize = 0f;
            float vZero = c.voxelSize;
            c.voxelSize = 0.00005f;
            float vTiny = c.voxelSize;
            c.voxelSize = float.NegativeInfinity;
            float vNegInf = c.voxelSize;
            c.voxelSize = float.NaN;
            bool vNan = float.IsNaN(c.voxelSize);
            c.voxelSize = 0.5f;
            float vHalf = c.voxelSize;
            Row("voxel_size/clamp", "[" + F(vNeg) + "," + F(vZero) + "," + F(vTiny) + "," + F(vNegInf) + "," + (vNan ? "true" : "false") + "," + F(vHalf) + "]");
            Cleanup(ps.gameObject);
        }

        // 7b. Mid-flight voxelSize change 0.5 -> 1.0 at origin preserves cached voxel (0, 0, 0).
        {
            var box = MakeBox("box_vchange", new Vector3(0f, -1f, 0f), new Vector3(20f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSingleColumnSystem("ps_vchange", ParticleSystemCollisionQuality.Low,
                count: 1, height: 0.45f, speed: 2.0f, voxelSize: 0.5f);
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            var c = ps.collision;
            c.voxelSize = 1.0f;
            for (int f = 5; f < 16; f++) yield return null;

            Row("voxel_size/change_origin/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }

        // 7c. Sweep reach = 4 * voxelSize: at height 1.5, voxelSize 0.25 (reach 1.0) misses on frame 4;
        // voxelSize 0.5 (reach 2.0) hits and caches on frame 4.
        foreach (float vs in new[] { 0.25f, 0.5f })
        {
            var box = MakeBox("box_vreach", new Vector3(0f, -1f, 0f), new Vector3(20f, 2f, 20f));
            Physics.SyncTransforms();
            var ps = MakeSingleColumnSystem("ps_vreach", ParticleSystemCollisionQuality.Low,
                count: 1, height: 1.5f, speed: 3.2f, voxelSize: vs);
            ps.Play();
            for (int f = 0; f < 5; f++) yield return null;
            box.transform.position = new Vector3(0f, -50f, 0f);
            Physics.SyncTransforms();
            for (int f = 5; f < 26; f++) yield return null;

            Row("voxel_size/reach_" + vs.ToString(CultureInfo.InvariantCulture) + "/yvy", ParticlesYVyJson(ps));
            Cleanup(ps.gameObject, box);
        }
    }
}
