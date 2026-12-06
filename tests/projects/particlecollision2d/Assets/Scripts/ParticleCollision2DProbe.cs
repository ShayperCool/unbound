using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;
using UnityEngine.Tilemaps;

/// <summary>
/// Measures Unity 6000.0.71f1 2D Particle World collision parity:
/// 1. System-wide maxCollisionShapes (0/1/2/3/N, combined system AABB across multiple particles,
///    radiusScale expansion, filtered shapes not consuming budget, multi-shape PolygonCollider2D
///    and CompositeCollider2D Outlines/Polygons, bounce/dampen/lifetimeLoss/killSpeed response,
///    Medium quality voxel cache).
/// 2. TilemapCollider2D (standalone Grid and Sprite ramp tiles, per-tile maxCollisionShapes
///    counting, Kinematic/Dynamic Rigidbody2D attachment and colliderForce, CompositeCollider2D
///    Polygons/Outlines merge, OnParticleCollision and GetCollisionEvents targets, and live
///    Tilemap.SetTile edits both with explicit ProcessTilemapChanges and automatic PlayerLoop
///    processing).
/// Writes values.jsonl into $PARTICLECOLLISION2D_OUT (tests/value_probe.py).
/// </summary>
public class ParticleCollision2DProbe : MonoBehaviour
{
    const string Variable = "PARTICLECOLLISION2D_OUT";
    const float Step = 0.025f;
    const int LayerA = 8, LayerB = 9;

    static StreamWriter s_Output;
    static readonly List<ParticleCollisionEvent> s_Events = new List<ParticleCollisionEvent>();
    static readonly ParticleSystem.Particle[] s_ParticleBuf = new ParticleSystem.Particle[32];

    Tile m_GridTile;
    Tile m_RampTile;
    Texture2D m_SpriteTex;
    Sprite m_RampSprite;

    static string F(float v) => float.IsNaN(v) ? "null" : v.ToString("R", CultureInfo.InvariantCulture);
    static string S(string v) => "\"" + (v ?? "none").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
    static void Row(string key, string json) => s_Output.Write("{\"k\":" + S(key) + ",\"v\":" + json + "}\n");

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("ParticleCollision2DProbe").AddComponent<ParticleCollision2DProbe>();
    }

    class CollisionListener : MonoBehaviour
    {
        public readonly List<string> Others = new List<string>();
        void OnParticleCollision(GameObject other) => Others.Add(other != null ? other.name : "null");
    }

    IEnumerator Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        s_Output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));

        Physics2D.simulationMode = SimulationMode2D.Script;
        Physics2D.defaultContactOffset = 0.01f;
        Physics2D.baumgarteScale = 0.2f;
        Physics2D.maxLinearCorrection = 0.2f;

        CreateTileAssets();

        RunMaxShapesBoxes();
        RunMaxShapesCombinedAabb();
        RunMaxShapesRadiusExpand();
        RunMaxShapesFilteredBudget();
        RunMaxShapesMultiShape();
        RunMaxShapesResponse();
        RunTilemapStandalone();
        RunTilemapRigidbody();
        RunTilemapComposite();
        RunTilemapLiveExplicit();

        yield return RunPlayedScenarios();

        CleanupTileAssets();

        s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
        s_Output.Dispose();
        s_Output = null;
        EditorApplication.Exit(0);
    }

    void CreateTileAssets()
    {
        m_GridTile = ScriptableObject.CreateInstance<Tile>();
        m_GridTile.colliderType = Tile.ColliderType.Grid;

        m_SpriteTex = new Texture2D(16, 16, TextureFormat.RGBA32, false);
        var px = new Color32[16 * 16];
        for (int i = 0; i < px.Length; i++) px[i] = new Color32(255, 255, 255, 255);
        m_SpriteTex.SetPixels32(px);
        m_SpriteTex.Apply(false, false);

        m_RampSprite = Sprite.Create(m_SpriteTex, new Rect(0, 0, 16, 16), new Vector2(0.5f, 0.5f), 16f);
        // OverridePhysicsShape expects vertices in sprite rect pixel space ([0, 16] with pivot (8, 8) and ppu 16),
        // producing a 45-degree triangular ramp spanning (0, 0)-(1, 0)-(1, 1) in tile space.
        m_RampSprite.OverridePhysicsShape(new List<Vector2[]>
        {
            new[] { new Vector2(0f, 0f), new Vector2(16f, 0f), new Vector2(16f, 16f) },
        });

        m_RampTile = ScriptableObject.CreateInstance<Tile>();
        m_RampTile.sprite = m_RampSprite;
        m_RampTile.colliderType = Tile.ColliderType.Sprite;
    }

    void CleanupTileAssets()
    {
        if (m_GridTile != null) DestroyImmediate(m_GridTile);
        if (m_RampTile != null) DestroyImmediate(m_RampTile);
        if (m_RampSprite != null) DestroyImmediate(m_RampSprite);
        if (m_SpriteTex != null) DestroyImmediate(m_SpriteTex);
    }

    static ParticleSystem MakeSystem(string name, Action<ParticleSystem.CollisionModule> configure = null)
    {
        var go = new GameObject(name);
        go.SetActive(false);
        var ps = go.AddComponent<ParticleSystem>();
        var main = ps.main;
        main.startLifetime = 10f;
        main.startSpeed = 0f;
        main.startSize = 0.2f;
        main.simulationSpace = ParticleSystemSimulationSpace.World;
        main.cullingMode = ParticleSystemCullingMode.AlwaysSimulate;
        main.loop = false;
        main.duration = 5f;
        var emission = ps.emission;
        emission.rateOverTime = 0f;
        var shape = ps.shape;
        shape.enabled = false;
        var c = ps.collision;
        c.enabled = true;
        c.type = ParticleSystemCollisionType.World;
        c.mode = ParticleSystemCollisionMode.Collision2D;
        c.quality = ParticleSystemCollisionQuality.High;
        c.bounce = 1f;
        c.dampen = 0f;
        c.lifetimeLoss = 0f;
        c.sendCollisionMessages = true;
        configure?.Invoke(c);
        go.SetActive(true);
        ps.Simulate(0f, true, true, false);
        return ps;
    }

    static ParticleSystem.Particle MakeParticle(Vector3 pos, Vector3 vel, float size = 0.2f, float life = 1f, uint seed = 1) =>
        new ParticleSystem.Particle
        {
            position = pos,
            velocity = vel,
            startLifetime = life,
            remainingLifetime = life,
            startSize = size,
            startColor = Color.white,
            randomSeed = seed,
        };

    static BoxCollider2D MakeBox(string name, Vector2 pos, Vector2 size, int layer = 0)
    {
        var go = new GameObject(name) { layer = layer };
        go.transform.position = new Vector3(pos.x, pos.y, 0f);
        var box = go.AddComponent<BoxCollider2D>();
        box.size = size;
        return box;
    }

    static (GameObject gridGo, Tilemap map, TilemapCollider2D col) MakeTilemap(string name, Vector3 origin, Vector3Int[] cells, Tile tile, bool process = true)
    {
        var gridGo = new GameObject(name + "_grid");
        gridGo.transform.position = origin;
        var grid = gridGo.AddComponent<Grid>();
        grid.cellSize = Vector3.one;

        var mapGo = new GameObject(name);
        mapGo.transform.SetParent(gridGo.transform, false);
        var map = mapGo.AddComponent<Tilemap>();
        for (int i = 0; i < cells.Length; i++) map.SetTile(cells[i], tile);
        var col = mapGo.AddComponent<TilemapCollider2D>();
        if (process) col.ProcessTilemapChanges();
        return (gridGo, map, col);
    }

    static string ParticlesJson(ParticleSystem ps)
    {
        int n = ps.GetParticles(s_ParticleBuf);
        var sb = new StringBuilder("[");
        sb.Append(n);
        for (int i = 0; i < n; i++)
        {
            var p = s_ParticleBuf[i];
            sb.Append(',').Append(F(p.position.x)).Append(',').Append(F(p.position.y)).Append(',').Append(F(p.position.z))
              .Append(',').Append(F(p.velocity.x)).Append(',').Append(F(p.velocity.y))
              .Append(',').Append(F(p.remainingLifetime));
        }
        sb.Append(']');
        return sb.ToString();
    }

    static string EventsJson(ParticleSystem ps, GameObject target)
    {
        s_Events.Clear();
        int n = ps.GetCollisionEvents(target, s_Events);
        // Unity does not specify the order of multiple particle hits on one target in a step;
        // sort canonically by collider name and contact coordinates while keeping every hit's values.
        s_Events.Sort((a, b) =>
        {
            string na = a.colliderComponent != null ? a.colliderComponent.GetType().Name + ":" + a.colliderComponent.name : "none";
            string nb = b.colliderComponent != null ? b.colliderComponent.GetType().Name + ":" + b.colliderComponent.name : "none";
            int cmp = string.CompareOrdinal(na, nb);
            if (cmp != 0) return cmp;
            cmp = a.intersection.x.CompareTo(b.intersection.x);
            if (cmp != 0) return cmp;
            cmp = a.intersection.y.CompareTo(b.intersection.y);
            if (cmp != 0) return cmp;
            cmp = a.velocity.x.CompareTo(b.velocity.x);
            return cmp != 0 ? cmp : a.velocity.y.CompareTo(b.velocity.y);
        });
        var sb = new StringBuilder("[");
        sb.Append(n);
        for (int i = 0; i < n; i++)
        {
            var e = s_Events[i];
            string compName = e.colliderComponent != null ? e.colliderComponent.GetType().Name + ":" + e.colliderComponent.name : "none";
            sb.Append(',').Append(S(compName))
              .Append(',').Append(F(e.intersection.x)).Append(',').Append(F(e.intersection.y)).Append(',').Append(F(e.intersection.z))
              .Append(',').Append(F(e.normal.x)).Append(',').Append(F(e.normal.y))
              .Append(',').Append(F(e.velocity.x)).Append(',').Append(F(e.velocity.y));
        }
        sb.Append(']');
        return sb.ToString();
    }

    static void Cleanup(params UnityEngine.Object[] objs)
    {
        for (int i = 0; i < objs.Length; i++)
            if (objs[i] != null) DestroyImmediate(objs[i]);
        Physics2D.SyncTransforms();
    }

    // ------------------------------------------------------------------ 1. maxCollisionShapes 0/1/2/3
    void RunMaxShapesBoxes()
    {
        foreach (int cap in new[] { 0, 1, 2, 3 })
        {
            var a = MakeBox("boxA", new Vector2(-3f, 0f), new Vector2(2f, 0.2f));
            var b = MakeBox("boxB", new Vector2(0f, 0f), new Vector2(2f, 0.2f));
            var c = MakeBox("boxC", new Vector2(3f, 0f), new Vector2(2f, 0.2f));
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_boxes_" + cap, m => m.maxCollisionShapes = cap);
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(-3f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 1),
                MakeParticle(new Vector3(0f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 2),
                MakeParticle(new Vector3(3f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 3),
            });
            ps.Simulate(Step, false, false, false);

            string pfx = "maxshapes/boxes/cap" + cap;
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/evA", EventsJson(ps, a.gameObject));
            Row(pfx + "/evB", EventsJson(ps, b.gameObject));
            Row(pfx + "/evC", EventsJson(ps, c.gameObject));
            Cleanup(ps.gameObject, a.gameObject, b.gameObject, c.gameObject);
        }
    }

    // ------------------------------------------------------------------ 2. Combined system AABB control
    void RunMaxShapesCombinedAabb()
    {
        foreach (bool midFirst in new[] { false, true })
        {
            string order = midFirst ? "mid_first" : "left_first";
            foreach (int cap in new[] { 1, 2, 3 })
            {
                BoxCollider2D left, mid, right;
                if (midFirst)
                {
                    mid = MakeBox("boxMid", new Vector2(0f, 0f), new Vector2(1f, 0.2f));
                    left = MakeBox("boxLeft", new Vector2(-4f, 0f), new Vector2(2f, 0.2f));
                    right = MakeBox("boxRight", new Vector2(4f, 0f), new Vector2(2f, 0.2f));
                }
                else
                {
                    left = MakeBox("boxLeft", new Vector2(-4f, 0f), new Vector2(2f, 0.2f));
                    mid = MakeBox("boxMid", new Vector2(0f, 0f), new Vector2(1f, 0.2f));
                    right = MakeBox("boxRight", new Vector2(4f, 0f), new Vector2(2f, 0.2f));
                }
                Physics2D.SyncTransforms();

                var ps = MakeSystem("ps_aabb_" + order + "_" + cap, m => m.maxCollisionShapes = cap);
                // Only two particles at x = -4 and x = +4; neither particle touches boxMid (x = 0),
                // but the system-wide combined AABB spans [-4.1, +4.1] and overlaps boxMid.
                ps.SetParticles(new[]
                {
                    MakeParticle(new Vector3(-4f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 10),
                    MakeParticle(new Vector3(4f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 11),
                });
                ps.Simulate(Step, false, false, false);

                string pfx = "maxshapes/combined_aabb/" + order + "/cap" + cap;
                Row(pfx + "/particles", ParticlesJson(ps));
                Row(pfx + "/evLeft", EventsJson(ps, left.gameObject));
                Row(pfx + "/evMid", EventsJson(ps, mid.gameObject));
                Row(pfx + "/evRight", EventsJson(ps, right.gameObject));
                Cleanup(ps.gameObject, left.gameObject, mid.gameObject, right.gameObject);
            }
        }
    }

    // ------------------------------------------------------------------ 3. radiusScale & max particle radius AABB expansion
    void RunMaxShapesRadiusExpand()
    {
        foreach (float rScale in new[] { 1f, 0.5f })
        {
            foreach (int cap in new[] { 1, 2 })
            {
                var floor = MakeBox("floor", new Vector2(2f, 0f), new Vector2(2f, 0.2f));
                // Distractor at y = 1.05: particle 0 at (-2, 0.6) has radius 0.5*rScale.
                // With rScale=1, maxRadius=0.5 expands system AABB upper Y to 1.1 (overlaps distractor at y=0.95..1.15).
                // With rScale=0.5, maxRadius=0.25 expands system AABB upper Y to 0.85 (misses distractor fat AABB 0.85? place at 1.25 -> lower 1.15, fat lower 1.05).
                var distractor = MakeBox("distractor", new Vector2(-2f, 1.25f), new Vector2(1f, 0.2f));
                Physics2D.SyncTransforms();

                var ps = MakeSystem("ps_rad", m => { m.maxCollisionShapes = cap; m.radiusScale = rScale; });
                ps.SetParticles(new[]
                {
                    MakeParticle(new Vector3(-2f, 0.6f, 0f), new Vector3(0f, -1f, 0f), size: 1.0f, seed: 20),
                    MakeParticle(new Vector3(2f, 0.3f, 0f), new Vector3(0f, -10f, 0f), size: 0.2f, seed: 21),
                });
                ps.Simulate(Step, false, false, false);

                string pfx = "maxshapes/radius_expand/r" + F(rScale) + "/cap" + cap;
                Row(pfx + "/particles", ParticlesJson(ps));
                Row(pfx + "/evFloor", EventsJson(ps, floor.gameObject));
                Cleanup(ps.gameObject, floor.gameObject, distractor.gameObject);
            }
        }
    }

    // ------------------------------------------------------------------ 4. Filtered shapes do not consume budget
    void RunMaxShapesFilteredBudget()
    {
        foreach (bool enableDynamic in new[] { false, true })
        {
            // Create validBox FIRST so Box2D's broadphase visits dynBox, layerBox, and trigBox BEFORE validBox.
            var valid = MakeBox("validBox", new Vector2(3f, 0f), new Vector2(2f, 0.2f), LayerA);
            var trig = MakeBox("trigBox", new Vector2(-3f, 0f), new Vector2(2f, 0.2f), LayerA);
            trig.isTrigger = true;
            var otherLayer = MakeBox("layerBox", new Vector2(-1f, 0f), new Vector2(2f, 0.2f), LayerB);
            var dynBox = MakeBox("dynBox", new Vector2(1f, 0f), new Vector2(2f, 0.2f), LayerA);
            var dynRb = dynBox.gameObject.AddComponent<Rigidbody2D>();
            dynRb.bodyType = RigidbodyType2D.Dynamic;
            dynRb.gravityScale = 0f;
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_filter", m =>
            {
                m.maxCollisionShapes = 1;
                m.collidesWith = 1 << LayerA;
                m.enableDynamicColliders = enableDynamic;
            });
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(-3f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 30),
                MakeParticle(new Vector3(-1f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 31),
                MakeParticle(new Vector3(1f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 32),
                MakeParticle(new Vector3(3f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 33),
            });
            ps.Simulate(Step, false, false, false);

            string pfx = "maxshapes/filtered/dyn" + (enableDynamic ? "1" : "0");
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/evDyn", EventsJson(ps, dynBox.gameObject));
            Row(pfx + "/evValid", EventsJson(ps, valid.gameObject));
            Cleanup(ps.gameObject, trig.gameObject, otherLayer.gameObject, dynBox.gameObject, valid.gameObject);
        }
    }

    // ------------------------------------------------------------------ 5. Multi-shape PolygonCollider2D and CompositeCollider2D
    void RunMaxShapesMultiShape()
    {
        // Multi-path PolygonCollider2D (2 disjoint triangles -> 2 shapes).
        foreach (int cap in new[] { 1, 2 })
        {
            var go = new GameObject("poly2");
            var poly = go.AddComponent<PolygonCollider2D>();
            poly.pathCount = 2;
            poly.SetPath(0, new[] { new Vector2(-3f, -0.2f), new Vector2(-1f, -0.2f), new Vector2(-2f, 0.1f) });
            poly.SetPath(1, new[] { new Vector2(1f, -0.2f), new Vector2(3f, -0.2f), new Vector2(2f, 0.1f) });
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_poly_" + cap, m => m.maxCollisionShapes = cap);
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(-2f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 40),
                MakeParticle(new Vector3(2f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 41),
            });
            ps.Simulate(Step, false, false, false);

            string pfx = "maxshapes/poly/cap" + cap;
            Row(pfx + "/shapeCount", poly.shapeCount.ToString(CultureInfo.InvariantCulture));
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/events", EventsJson(ps, go));
            Cleanup(ps.gameObject, go);
        }

        // CompositeCollider2D (Polygons vs Outlines) merging two boxes.
        foreach (var geom in new[] { CompositeCollider2D.GeometryType.Polygons, CompositeCollider2D.GeometryType.Outlines })
        {
            string gname = geom == CompositeCollider2D.GeometryType.Polygons ? "polygons" : "outlines";
            foreach (int cap in new[] { 1, 2, 4, 16 })
            {
                var parent = new GameObject("comp_" + gname);
                var rb = parent.AddComponent<Rigidbody2D>();
                rb.bodyType = RigidbodyType2D.Static;
                var comp = parent.AddComponent<CompositeCollider2D>();
                comp.geometryType = geom;
                foreach (float cx in new[] { -1.5f, 1.5f })
                {
                    var child = new GameObject("part");
                    child.transform.SetParent(parent.transform, false);
                    child.transform.localPosition = new Vector3(cx, 0f, 0f);
                    var b = child.AddComponent<BoxCollider2D>();
                    b.size = new Vector2(2f, 0.2f);
                    b.compositeOperation = Collider2D.CompositeOperation.Merge;
                }
                comp.GenerateGeometry();
                Physics2D.SyncTransforms();

                var ps = MakeSystem("ps_comp", m => m.maxCollisionShapes = cap);
                ps.SetParticles(new[]
                {
                    MakeParticle(new Vector3(-1.5f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 42),
                    MakeParticle(new Vector3(1.5f, 0.3f, 0f), new Vector3(0f, -10f, 0f), seed: 43),
                });
                ps.Simulate(Step, false, false, false);

                string pfx = "maxshapes/composite/" + gname + "/cap" + cap;
                Row(pfx + "/shapeCount", comp.shapeCount.ToString(CultureInfo.InvariantCulture));
                Row(pfx + "/particles", ParticlesJson(ps));
                Row(pfx + "/events", EventsJson(ps, parent));
                Cleanup(ps.gameObject, parent);
            }
        }
    }

    // ------------------------------------------------------------------ 6. Response: bounce/dampen/lifetimeLoss/killSpeed
    void RunMaxShapesResponse()
    {
        var box = MakeBox("respBox", new Vector2(0f, 0f), new Vector2(6f, 0.2f));
        Physics2D.SyncTransforms();

        // Bounce, dampen, lifetimeLoss.
        {
            var ps = MakeSystem("ps_resp", m =>
            {
                m.bounce = 0.5f;
                m.dampen = 0.25f;
                m.lifetimeLoss = 0.4f;
                m.radiusScale = 1.5f;
            });
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0f, 0.4f, 0f), new Vector3(4f, -12f, 0f), size: 0.2f, life: 2f, seed: 50),
            });
            ps.Simulate(Step, false, false, false);
            Row("maxshapes/response/bounce_dampen_loss/particles", ParticlesJson(ps));
            Row("maxshapes/response/bounce_dampen_loss/events", EventsJson(ps, box.gameObject));
            Cleanup(ps.gameObject);
        }

        // minKillSpeed and maxKillSpeed.
        {
            var ps = MakeSystem("ps_kill", m =>
            {
                m.bounce = 1f;
                m.minKillSpeed = 5f;
                m.maxKillSpeed = 15f;
            });
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(-1.5f, 0.25f, 0f), new Vector3(0f, -4f, 0f), size: 0.2f, life: 2f, seed: 51),  // speed 4 < 5 -> killed
                MakeParticle(new Vector3(0f, 0.3f, 0f), new Vector3(0f, -10f, 0f), size: 0.2f, life: 2f, seed: 52),     // speed 10 -> survives
                MakeParticle(new Vector3(1.5f, 0.4f, 0f), new Vector3(0f, -20f, 0f), size: 0.2f, life: 2f, seed: 53),   // speed 20 > 15 -> killed
            });
            ps.Simulate(Step, false, false, false);
            Row("maxshapes/response/kill_speed/step1", ParticlesJson(ps));
            ps.Simulate(Step, false, false, false);
            Row("maxshapes/response/kill_speed/step2", ParticlesJson(ps));
            Cleanup(ps.gameObject);
        }

        Cleanup(box.gameObject);
    }

    // ------------------------------------------------------------------ 7. Standalone TilemapCollider2D
    void RunTilemapStandalone()
    {
        var fourCells = new[]
        {
            new Vector3Int(0, 0, 0), new Vector3Int(1, 0, 0), new Vector3Int(2, 0, 0), new Vector3Int(3, 0, 0),
        };

        // Per-tile shape counting against maxCollisionShapes 0..4 on 4 Grid tiles.
        foreach (int cap in new[] { 0, 1, 2, 3, 4 })
        {
            var (gridGo, map, col) = MakeTilemap("tm_row", Vector3.zero, fourCells, m_GridTile);
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_tm_row_" + cap, m => m.maxCollisionShapes = cap);
            // Tile centers are (0.5, 0.5), (1.5, 0.5), (2.5, 0.5), (3.5, 0.5); top face at y = 1.0.
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 60),
                MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 61),
                MakeParticle(new Vector3(2.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 62),
                MakeParticle(new Vector3(3.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 63),
            });
            ps.Simulate(Step, false, false, false);

            string pfx = "tilemap/standalone/cap" + cap;
            Row(pfx + "/shapeCount", col.shapeCount.ToString(CultureInfo.InvariantCulture));
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/events", EventsJson(ps, col.gameObject));
            Cleanup(ps.gameObject, gridGo);
        }

        // Top face, side face, bounce/dampen/lifetimeLoss, and kill speed on a Grid tile.
        {
            var (gridGo, map, col) = MakeTilemap("tm_faces", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_tm_faces", m =>
            {
                m.bounce = 0.8f;
                m.dampen = 0.1f;
                m.lifetimeLoss = 0.25f;
                m.minKillSpeed = 2f;
                m.maxKillSpeed = 18f;
            });
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(2f, -10f, 0f), life: 2f, seed: 64),   // top face
                MakeParticle(new Vector3(-0.2f, 0.5f, 0f), new Vector3(10f, 0f, 0f), life: 2f, seed: 65),   // left side face (x=0)
                MakeParticle(new Vector3(0.5f, 1.35f, 0f), new Vector3(0f, -20f, 0f), life: 2f, seed: 66),  // killed by maxKillSpeed
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/standalone/faces/step1", ParticlesJson(ps));
            Row("tilemap/standalone/faces/events", EventsJson(ps, col.gameObject));
            ps.Simulate(Step, false, false, false);
            Row("tilemap/standalone/faces/step2", ParticlesJson(ps));
            Cleanup(ps.gameObject, gridGo);
        }

        // Sprite collider type (45-degree triangular ramp tile).
        {
            var (gridGo, map, col) = MakeTilemap("tm_ramp", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_RampTile);
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_tm_ramp", m => { m.bounce = 1f; m.dampen = 0f; });
            // Ramp hypotenuse runs from (0, 0) to (1, 1); particle at x=0.5 drops onto y=0.5.
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 0.8f, 0f), new Vector3(0f, -12f, 0f), seed: 67),
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/standalone/ramp/shapeCount", col.shapeCount.ToString(CultureInfo.InvariantCulture));
            Row("tilemap/standalone/ramp/particles", ParticlesJson(ps));
            Row("tilemap/standalone/ramp/events", EventsJson(ps, col.gameObject));
            Cleanup(ps.gameObject, gridGo);
        }
    }

    // ------------------------------------------------------------------ 8. TilemapCollider2D with Rigidbody2D
    void RunTilemapRigidbody()
    {
        // Kinematic parent Rigidbody2D, enableDynamicColliders = false -> still collides, receiver is parent body GO.
        {
            var (gridGo, map, col) = MakeTilemap("tm_kin", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            var rb = gridGo.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Kinematic;
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_tm_kin", m => m.enableDynamicColliders = false);
            ps.SetParticles(new[] { MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 70) });
            ps.Simulate(Step, false, false, false);

            Row("tilemap/rigidbody/kinematic/particles", ParticlesJson(ps));
            Row("tilemap/rigidbody/kinematic/evBody", EventsJson(ps, gridGo));
            Row("tilemap/rigidbody/kinematic/evChild", EventsJson(ps, col.gameObject));
            Cleanup(ps.gameObject, gridGo);
        }

        // Dynamic parent Rigidbody2D: enableDynamicColliders false vs true (collision and events).
        foreach (bool enableDyn in new[] { false, true })
        {
            var (gridGo, map, col) = MakeTilemap("tm_dyn", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            var rb = gridGo.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Dynamic;
            rb.gravityScale = 0f;
            rb.useAutoMass = false;
            rb.mass = 2f;
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_tm_dyn", m => m.enableDynamicColliders = enableDyn);
            ps.SetParticles(new[] { MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 71) });
            ps.Simulate(Step, false, false, false);

            string pfx = "tilemap/rigidbody/dynamic_" + (enableDyn ? "on" : "off");
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/evBody", EventsJson(ps, gridGo));
            Cleanup(ps.gameObject, gridGo);
        }
    }

    // ------------------------------------------------------------------ 9. TilemapCollider2D merged into CompositeCollider2D
    void RunTilemapComposite()
    {
        var fourCells = new[]
        {
            new Vector3Int(0, 0, 0), new Vector3Int(1, 0, 0), new Vector3Int(2, 0, 0), new Vector3Int(3, 0, 0),
        };

        foreach (var geom in new[] { CompositeCollider2D.GeometryType.Polygons, CompositeCollider2D.GeometryType.Outlines })
        {
            string gname = geom == CompositeCollider2D.GeometryType.Polygons ? "polygons" : "outlines";
            foreach (int cap in new[] { 1, 2, 4 })
            {
                var (gridGo, map, col) = MakeTilemap("tm_comp_" + gname, Vector3.zero, fourCells, m_GridTile, process: false);
                var rb = col.gameObject.AddComponent<Rigidbody2D>();
                rb.bodyType = RigidbodyType2D.Static;
                var comp = col.gameObject.AddComponent<CompositeCollider2D>();
                comp.geometryType = geom;
                col.compositeOperation = Collider2D.CompositeOperation.Merge;
                col.ProcessTilemapChanges();
                comp.GenerateGeometry();
                Physics2D.SyncTransforms();

                var ps = MakeSystem("ps_tm_comp", m => m.maxCollisionShapes = cap);
                ps.SetParticles(new[]
                {
                    MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 80),
                    MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 81),
                    MakeParticle(new Vector3(2.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 82),
                    MakeParticle(new Vector3(3.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 83),
                    MakeParticle(new Vector3(-0.2f, 0.5f, 0f), new Vector3(10f, 0f, 0f), seed: 84),
                    MakeParticle(new Vector3(4.2f, 0.5f, 0f), new Vector3(-10f, 0f, 0f), seed: 85),
                });
                ps.Simulate(Step, false, false, false);

                string pfx = "tilemap/composite/" + gname + "/cap" + cap;
                Row(pfx + "/tmShapes", col.shapeCount.ToString(CultureInfo.InvariantCulture));
                Row(pfx + "/compShapes", comp.shapeCount.ToString(CultureInfo.InvariantCulture));
                Row(pfx + "/particles", ParticlesJson(ps));
                Row(pfx + "/events", EventsJson(ps, col.gameObject));
                Cleanup(ps.gameObject, gridGo);
            }
        }
    }

    // ------------------------------------------------------------------ 10. Live SetTile with explicit ProcessTilemapChanges
    void RunTilemapLiveExplicit()
    {
        // Standalone TilemapCollider2D.
        {
            var (gridGo, map, col) = MakeTilemap("tm_live", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            Physics2D.SyncTransforms();
            var ps = MakeSystem("ps_tm_live");

            // Before edit: (0,0) exists, (1,0) empty.
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 90),
                MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 91),
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/live_explicit/standalone/before", ParticlesJson(ps));

            // Remove (0,0) and add (1,0), then ProcessTilemapChanges().
            map.SetTile(new Vector3Int(0, 0, 0), null);
            map.SetTile(new Vector3Int(1, 0, 0), m_GridTile);
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 92),
                MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 93),
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/live_explicit/standalone/after", ParticlesJson(ps));
            Row("tilemap/live_explicit/standalone/after_events", EventsJson(ps, col.gameObject));
            Cleanup(ps.gameObject, gridGo);
        }

        // CompositeCollider2D (Synchronous) + TilemapCollider2D.
        {
            var (gridGo, map, col) = MakeTilemap("tm_live_comp", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile, process: false);
            var rb = col.gameObject.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Static;
            var comp = col.gameObject.AddComponent<CompositeCollider2D>();
            comp.geometryType = CompositeCollider2D.GeometryType.Polygons;
            comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
            col.compositeOperation = Collider2D.CompositeOperation.Merge;
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();
            var ps = MakeSystem("ps_tm_live_comp");

            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 94),
                MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 95),
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/live_explicit/composite/before", ParticlesJson(ps));

            map.SetTile(new Vector3Int(0, 0, 0), null);
            map.SetTile(new Vector3Int(1, 0, 0), m_GridTile);
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 96),
                MakeParticle(new Vector3(1.5f, 1.2f, 0f), new Vector3(0f, -10f, 0f), seed: 97),
            });
            ps.Simulate(Step, false, false, false);
            Row("tilemap/live_explicit/composite/after", ParticlesJson(ps));
            Row("tilemap/live_explicit/composite/after_events", EventsJson(ps, col.gameObject));
            Cleanup(ps.gameObject, gridGo);
        }
    }

    static string ListJson(List<string> items)
    {
        var sb = new StringBuilder("[");
        for (int i = 0; i < items.Count; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(S(items[i]));
        }
        sb.Append(']');
        return sb.ToString();
    }

    // ------------------------------------------------------------------ 11. Played-frame scenarios
    IEnumerator RunPlayedScenarios()
    {
        Time.captureDeltaTime = 0.02f;
        yield return null;

        // 11a. OnParticleCollision + GetCollisionEvents across standalone tilemap, child-of-body tilemap,
        // composite-merged tilemap, and maxCollisionShapes = 1 over two boxes.
        {
            var (gStand, _, cStand) = MakeTilemap("play_tm_stand", new Vector3(0f, 0f, 0f), new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            var lStand = cStand.gameObject.AddComponent<CollisionListener>();
            var psStand = MakeSystem("ps_play_stand");
            var lPsStand = psStand.gameObject.AddComponent<CollisionListener>();

            var (gBody, _, cBody) = MakeTilemap("play_tm_body", new Vector3(10f, 0f, 0f), new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            gBody.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Kinematic;
            var lBodyParent = gBody.AddComponent<CollisionListener>();
            var lBodyChild = cBody.gameObject.AddComponent<CollisionListener>();
            var psBody = MakeSystem("ps_play_body");
            var lPsBody = psBody.gameObject.AddComponent<CollisionListener>();

            var (gComp, _, cComp) = MakeTilemap("play_tm_comp", new Vector3(20f, 0f, 0f), new[] { new Vector3Int(0, 0, 0) }, m_GridTile, process: false);
            cComp.gameObject.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
            var comp = cComp.gameObject.AddComponent<CompositeCollider2D>();
            comp.geometryType = CompositeCollider2D.GeometryType.Polygons;
            cComp.compositeOperation = Collider2D.CompositeOperation.Merge;
            cComp.ProcessTilemapChanges();
            comp.GenerateGeometry();
            var lComp = cComp.gameObject.AddComponent<CollisionListener>();
            var psComp = MakeSystem("ps_play_comp");
            var lPsComp = psComp.gameObject.AddComponent<CollisionListener>();

            var box1 = MakeBox("play_box1", new Vector2(30f, 0f), new Vector2(2f, 0.2f));
            var box2 = MakeBox("play_box2", new Vector2(33f, 0f), new Vector2(2f, 0.2f));
            var lBox1 = box1.gameObject.AddComponent<CollisionListener>();
            var lBox2 = box2.gameObject.AddComponent<CollisionListener>();
            var psCap = MakeSystem("ps_play_cap", m => m.maxCollisionShapes = 1);
            var lPsCap = psCap.gameObject.AddComponent<CollisionListener>();

            Physics2D.SyncTransforms();

            psStand.SetParticles(new[] { MakeParticle(new Vector3(0.5f, 1.15f, 0f), new Vector3(0f, -6f, 0f), seed: 100) });
            psBody.SetParticles(new[] { MakeParticle(new Vector3(10.5f, 1.15f, 0f), new Vector3(0f, -6f, 0f), seed: 101) });
            psComp.SetParticles(new[] { MakeParticle(new Vector3(20.5f, 1.15f, 0f), new Vector3(0f, -6f, 0f), seed: 102) });
            psCap.SetParticles(new[]
            {
                MakeParticle(new Vector3(30f, 0.25f, 0f), new Vector3(0f, -6f, 0f), seed: 103),
                MakeParticle(new Vector3(33f, 0.25f, 0f), new Vector3(0f, -6f, 0f), seed: 104),
            });

            psStand.Play(); psBody.Play(); psComp.Play(); psCap.Play();
            for (int f = 0; f < 3; f++) yield return null;

            Row("play/messages/stand/collider_cb", ListJson(lStand.Others));
            Row("play/messages/stand/ps_cb", ListJson(lPsStand.Others));
            Row("play/messages/stand/particles", ParticlesJson(psStand));

            Row("play/messages/body/parent_cb", ListJson(lBodyParent.Others));
            Row("play/messages/body/child_cb", ListJson(lBodyChild.Others));
            Row("play/messages/body/ps_cb", ListJson(lPsBody.Others));

            Row("play/messages/comp/collider_cb", ListJson(lComp.Others));
            Row("play/messages/comp/ps_cb", ListJson(lPsComp.Others));

            Row("play/messages/cap1/box1_cb", ListJson(lBox1.Others));
            Row("play/messages/cap1/box2_cb", ListJson(lBox2.Others));
            Row("play/messages/cap1/ps_cb", ListJson(lPsCap.Others));
            Row("play/messages/cap1/particles", ParticlesJson(psCap));

            Cleanup(psStand.gameObject, gStand, psBody.gameObject, gBody, psComp.gameObject, gComp,
                psCap.gameObject, box1.gameObject, box2.gameObject);
        }

        // 11b. Medium quality voxel cache with system-wide maxCollisionShapes = 1 vs 2.
        foreach (int cap in new[] { 1, 2 })
        {
            var b1 = MakeBox("med_b1", new Vector2(-2f, 0f), new Vector2(2f, 0.2f));
            var b2 = MakeBox("med_b2", new Vector2(2f, 0f), new Vector2(2f, 0.2f));
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_med_" + cap, m =>
            {
                m.quality = ParticleSystemCollisionQuality.Medium;
                m.voxelSize = 0.5f;
                m.maxCollisionShapes = cap;
            });
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(-2f, 0.45f, 0f), new Vector3(0f, -6f, 0f), seed: 110),
                MakeParticle(new Vector3(2f, 0.45f, 0f), new Vector3(0f, -6f, 0f), seed: 111),
            });
            ps.Play();
            for (int f = 0; f < 5; f++)
            {
                yield return null;
                Row("play/medium/cap" + cap + "/f" + f, ParticlesJson(ps));
            }
            Cleanup(ps.gameObject, b1.gameObject, b2.gameObject);
        }

        // 11c. Live SetTile WITHOUT explicit ProcessTilemapChanges (auto-processed in PlayerLoop).
        foreach (bool useComposite in new[] { false, true })
        {
            string mode = useComposite ? "composite" : "standalone";
            var (gridGo, map, col) = MakeTilemap("tm_auto_" + mode, Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile, process: false);
            if (useComposite)
            {
                col.gameObject.AddComponent<Rigidbody2D>().bodyType = RigidbodyType2D.Static;
                var comp = col.gameObject.AddComponent<CompositeCollider2D>();
                comp.geometryType = CompositeCollider2D.GeometryType.Polygons;
                comp.generationType = CompositeCollider2D.GenerationType.Synchronous;
                col.compositeOperation = Collider2D.CompositeOperation.Merge;
            }
            col.ProcessTilemapChanges();
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_auto_" + mode);
            ps.SetParticles(new[]
            {
                // Particle 0 drops toward (0,0) top y=1.0 (reaches y=1.1 around frame 4).
                MakeParticle(new Vector3(0.5f, 1.55f, 0f), new Vector3(0f, -5f, 0f), seed: 120),
                // Particle 1 drops toward (2,0) top y=1.0 (reaches y=1.1 around frame 4).
                MakeParticle(new Vector3(2.5f, 1.55f, 0f), new Vector3(0f, -5f, 0f), seed: 121),
            });
            ps.Play();

            for (int f = 0; f < 7; f++)
            {
                if (f == 1)
                {
                    // Edit during Update/coroutine without calling ProcessTilemapChanges():
                    // remove (0,0) and add (2,0).
                    map.SetTile(new Vector3Int(0, 0, 0), null);
                    map.SetTile(new Vector3Int(2, 0, 0), m_GridTile);
                }
                yield return null;
                Row("play/live_auto/" + mode + "/f" + f, ParticlesJson(ps));
            }
            Cleanup(ps.gameObject, gridGo);
        }

        // 11d. Live SetTile on the same frame the particle crosses the tile (without ProcessTilemapChanges):
        // verifies PlayerLoop timing (ParticleSystem runs before TilemapCollider2D change processing).
        {
            var (gridGo, map, col) = MakeTilemap("tm_sameframe", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            Physics2D.SyncTransforms();
            var ps = MakeSystem("ps_sameframe");
            // Starts at y=1.18, radius 0.1, vy=-5, dt=0.02 -> crosses y=1.0 on frame 0!
            ps.SetParticles(new[]
            {
                MakeParticle(new Vector3(0.5f, 1.18f, 0f), new Vector3(0f, -5f, 0f), seed: 122),
                MakeParticle(new Vector3(2.5f, 1.28f, 0f), new Vector3(0f, -5f, 0f), seed: 123),
            });
            ps.Play();
            // Remove (0,0) and add (2,0) before frame 0's ParticleSystem update without ProcessTilemapChanges.
            map.SetTile(new Vector3Int(0, 0, 0), null);
            map.SetTile(new Vector3Int(2, 0, 0), m_GridTile);
            for (int f = 0; f < 3; f++)
            {
                yield return null;
                Row("play/live_auto/same_frame/f" + f, ParticlesJson(ps));
            }
            Cleanup(ps.gameObject, gridGo);
        }

        // 11e. Played-frame colliderForce on a Dynamic Rigidbody2D carrying a TilemapCollider2D.
        foreach (bool enableDyn in new[] { false, true })
        {
            var (gridGo, map, col) = MakeTilemap("play_tm_force", Vector3.zero, new[] { new Vector3Int(0, 0, 0) }, m_GridTile);
            var rb = gridGo.AddComponent<Rigidbody2D>();
            rb.bodyType = RigidbodyType2D.Dynamic;
            rb.gravityScale = 0f;
            rb.useAutoMass = false;
            rb.mass = 2f;
            Physics2D.SyncTransforms();

            var ps = MakeSystem("ps_play_tm_force", m =>
            {
                m.enableDynamicColliders = enableDyn;
                m.colliderForce = 4f;
                m.multiplyColliderForceByParticleSpeed = true;
            });
            ps.SetParticles(new[] { MakeParticle(new Vector3(0.5f, 1.15f, 0f), new Vector3(0f, -6f, 0f), seed: 125) });
            ps.Play();
            yield return null;
            Physics2D.Simulate(0.02f);

            string pfx = "play/tilemap_force/dyn" + (enableDyn ? "1" : "0");
            Row(pfx + "/particles", ParticlesJson(ps));
            Row(pfx + "/bodyVel", "[" + F(rb.linearVelocity.x) + "," + F(rb.linearVelocity.y) + "," + F(rb.angularVelocity) + "]");
            Cleanup(ps.gameObject, gridGo);
        }

        Time.captureDeltaTime = 0f;
    }
}
