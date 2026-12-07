using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

/// <summary>
/// Records scene-loaded, prefab-loaded, prefab-overridden, instantiated, and raw-YAML
/// ParticleSystemForceField state plus ExternalForcesModule influence resolution and
/// particle simulation driven by those scene force fields.
/// Each record is one JSON line {"key", "value": [numbers]} in <c>PARTICLE_FF_SCENE_OUT</c>.
/// </summary>
public sealed class ForceFieldSceneProbe : MonoBehaviour
{
    const float NullCurve = -1f;
    static readonly StringBuilder s_Out = new StringBuilder();
    static readonly ParticleSystem.Particle[] s_Particles = new ParticleSystem.Particle[16];
    static string s_Path;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Bootstrap()
    {
        s_Path = Environment.GetEnvironmentVariable("PARTICLE_FF_SCENE_OUT");
        if (string.IsNullOrEmpty(s_Path)) return;
        new GameObject("ForceFieldSceneProbe").AddComponent<ForceFieldSceneProbe>();
    }

    static string F(float v) => v.ToString("R", CultureInfo.InvariantCulture);

    static void Record(string key, IList<float> values)
    {
        s_Out.Append("{\"key\":\"").Append(key).Append("\",\"value\":[");
        for (int i = 0; i < values.Count; i++) s_Out.Append(i > 0 ? "," : "").Append(F(values[i]));
        s_Out.Append("]}\n");
    }

    static void AddCurve(List<float> v, AnimationCurve c)
    {
        if (c == null) { v.Add(NullCurve); return; }
        v.Add(c.length);
        for (int i = 0; i < c.length; i++) { v.Add(c[i].time); v.Add(c[i].value); }
    }

    static List<float> DescribeCurve(ParticleSystem.MinMaxCurve c)
    {
        var v = new List<float> { (float)c.mode, c.constant, c.constantMin, c.constantMax, c.curveMultiplier };
        v.Add(c.Evaluate(0f, 0f));
        v.Add(c.Evaluate(0.5f, 0.25f));
        v.Add(c.Evaluate(1f, 1f));
        AddCurve(v, c.curveMax);
        AddCurve(v, c.curveMin);
        return v;
    }

    static float VectorFieldTag(Texture3D vf)
    {
        if (vf == null) return 0f;
        var p = vf.GetPixel(0, 0, 0);
        return p.r * 100f + p.g * 10f + p.b + vf.width * 1000f;
    }

    static void RecordForceField(string prefix, ParticleSystemForceField ff)
    {
        Record(prefix + "/scalars", new[]
        {
            ff.enabled ? 1f : 0f,
            (float)ff.shape,
            ff.startRange,
            ff.endRange,
            ff.length,
            ff.gravityFocus,
            ff.rotationRandomness.x,
            ff.rotationRandomness.y,
            ff.multiplyDragByParticleSize ? 1f : 0f,
            ff.multiplyDragByParticleVelocity ? 1f : 0f,
            VectorFieldTag(ff.vectorField),
        });
        Record(prefix + "/directionX", DescribeCurve(ff.directionX));
        Record(prefix + "/directionY", DescribeCurve(ff.directionY));
        Record(prefix + "/directionZ", DescribeCurve(ff.directionZ));
        Record(prefix + "/gravity", DescribeCurve(ff.gravity));
        Record(prefix + "/rotationSpeed", DescribeCurve(ff.rotationSpeed));
        Record(prefix + "/rotationAttraction", DescribeCurve(ff.rotationAttraction));
        Record(prefix + "/drag", DescribeCurve(ff.drag));
        Record(prefix + "/vectorFieldSpeed", DescribeCurve(ff.vectorFieldSpeed));
        Record(prefix + "/vectorFieldAttraction", DescribeCurve(ff.vectorFieldAttraction));
    }

    static GameObject FindIncludingInactive(string name)
    {
        foreach (var go in Resources.FindObjectsOfTypeAll<GameObject>())
            if (go.scene.IsValid() && go.name == name) return go;
        return null;
    }

    static ParticleSystemForceField FindField(string name)
    {
        var go = FindIncludingInactive(name);
        return go != null ? go.GetComponent<ParticleSystemForceField>() : null;
    }

    static ParticleSystem FindSystem(string name)
    {
        var go = FindIncludingInactive(name);
        return go != null ? go.GetComponent<ParticleSystem>() : null;
    }

    static float[] SimulateAndRead(ParticleSystem ps, float totalTime, int steps)
    {
        ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        ps.Emit(1);
        float dt = totalTime / steps;
        for (int i = 0; i < steps; i++)
            ps.Simulate(dt, true, false, false);
        int count = ps.GetParticles(s_Particles);
        if (count <= 0) return new[] { 0f };
        var p = s_Particles[0];
        return new[] { count, p.position.x, p.position.y, p.position.z, p.velocity.x, p.velocity.y, p.velocity.z };
    }

    void Start()
    {
        try
        {
            RunAll();
            Record("complete", new[] { 1f });
        }
        finally
        {
            Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(s_Path)));
            File.WriteAllText(s_Path, s_Out.ToString());
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit();
#endif
        }
    }

    void RunAll()
    {
        // 1. Scene-loaded force fields (before any mutations).
        var sceneDefault = FindField("SceneDefault");
        var sceneDisabled = FindField("SceneDisabled");
        var sceneInactive = FindField("SceneInactive");
        var sceneFull = FindField("SceneFullCurves");
        var prefUnmod = FindField("PrefabInstanceUnmodified");
        var prefOver = FindField("PrefabInstanceOverridden");
        var prefDis = FindField("PrefabInstanceDisabled");

        RecordForceField("scene/default", sceneDefault);
        RecordForceField("scene/disabled", sceneDisabled);
        RecordForceField("scene/inactive", sceneInactive);
        RecordForceField("scene/full", sceneFull);
        RecordForceField("prefab/unmodified", prefUnmod);
        RecordForceField("prefab/overridden", prefOver);
        RecordForceField("prefab/disabled", prefDis);

        // 2. FindAll() before toggling enabled/active, then after toggling.
        var allInitial = ParticleSystemForceField.FindAll();
        Record("findall/initial", new[]
        {
            allInitial.Length,
            Array.IndexOf(allInitial, sceneDefault) >= 0 ? 1f : 0f,
            Array.IndexOf(allInitial, sceneDisabled) >= 0 ? 1f : 0f,
            Array.IndexOf(allInitial, sceneInactive) >= 0 ? 1f : 0f,
            Array.IndexOf(allInitial, prefOver) >= 0 ? 1f : 0f,
            Array.IndexOf(allInitial, prefDis) >= 0 ? 1f : 0f,
        });

        // 3. ExternalForcesModule serialized influences & IsAffectedBy checks.
        var simDirPs = FindSystem("SimDirSystem");
        var simNullPs = FindSystem("SimNullSlotSystem");
        var simLayerPs = FindSystem("SimLayerSystem");
        var simPrefOverPs = FindSystem("SimPrefabOverrideSystem");
        var simDirField = FindField("SimDirField");
        var simLayerIn = FindField("SimLayerFieldIn");
        var simLayerOut = FindField("SimLayerFieldOut");

        Record("influences/dir", new[]
        {
            simDirPs.externalForces.influenceCount,
            ReferenceEquals(simDirPs.externalForces.GetInfluence(0), simDirField) ? 1f : 0f,
            ReferenceEquals(simDirPs.externalForces.GetInfluence(1), sceneDisabled) ? 1f : 0f,
            simDirPs.externalForces.IsAffectedBy(simDirField) ? 1f : 0f,
            simDirPs.externalForces.IsAffectedBy(sceneDisabled) ? 1f : 0f,
            simDirPs.externalForces.IsAffectedBy(sceneDefault) ? 1f : 0f,
        });
        Record("influences/nullslot", new[]
        {
            simNullPs.externalForces.influenceCount,
            simNullPs.externalForces.influenceCount > 0 && simNullPs.externalForces.GetInfluence(0) == null ? 1f : 0f,
            simNullPs.externalForces.influenceCount > 1 && ReferenceEquals(simNullPs.externalForces.GetInfluence(1), simDirField) ? 1f : 0f,
            simNullPs.externalForces.influenceCount == 1 && ReferenceEquals(simNullPs.externalForces.GetInfluence(0), simDirField) ? 1f : 0f,
        });
        Record("influences/layer", new[]
        {
            simLayerPs.externalForces.influenceCount,
            simLayerPs.externalForces.IsAffectedBy(simLayerIn) ? 1f : 0f,
            simLayerPs.externalForces.IsAffectedBy(simLayerOut) ? 1f : 0f,
        });
        Record("influences/prefaboverride", new[]
        {
            simPrefOverPs.externalForces.influenceCount,
            ReferenceEquals(simPrefOverPs.externalForces.GetInfluence(0), prefOver) ? 1f : 0f,
            ReferenceEquals(simPrefOverPs.externalForces.GetInfluence(1), prefDis) ? 1f : 0f,
        });

        // 4. Simulation driven by scene-loaded & prefab-overridden force fields.
        Record("sim/dir", SimulateAndRead(simDirPs, 0.5f, 5));
        Record("sim/layer", SimulateAndRead(simLayerPs, 0.5f, 5));
        Record("sim/gravrot", SimulateAndRead(FindSystem("SimGravityRotSystem"), 0.5f, 5));
        Record("sim/drag", SimulateAndRead(FindSystem("SimDragSystem"), 0.5f, 5));
        Record("sim/vectorfield", SimulateAndRead(FindSystem("SimVectorSystem"), 0.5f, 5));
        Record("sim/prefaboverride", SimulateAndRead(simPrefOverPs, 0.5f, 5));

        // 5. Prefab asset direct load + Instantiate (CopyFrom) + mutation isolation.
        var tplAsset = Resources.Load<GameObject>("ForceFieldTemplate");
        var tplField = tplAsset.GetComponent<ParticleSystemForceField>();
        RecordForceField("asset/template", tplField);

        var tplCloneGo = Instantiate(tplAsset);
        var tplClone = tplCloneGo.GetComponent<ParticleSystemForceField>();
        RecordForceField("clone/template", tplClone);
        tplClone.shape = ParticleSystemForceFieldShape.Box;
        tplClone.endRange = 99f;
        tplClone.directionX = 77f;
        tplClone.directionY = 88f;
        tplClone.vectorField = null;
        Record("clone/template_isolated", new[]
        {
            (float)tplField.shape,
            tplField.endRange,
            tplField.directionX.constant,
            tplField.directionY.curveMultiplier,
            VectorFieldTag(tplField.vectorField),
        });
        DestroyImmediate(tplCloneGo);

        var sceneCloneGo = Instantiate(sceneFull.gameObject);
        var sceneClone = sceneCloneGo.GetComponent<ParticleSystemForceField>();
        RecordForceField("clone/scene", sceneClone);
        sceneClone.drag = 42f;
        sceneClone.gravityFocus = 0.99f;
        Record("clone/scene_isolated", new[]
        {
            sceneFull.drag.constantMax,
            sceneFull.gravityFocus,
        });
        DestroyImmediate(sceneCloneGo);

        // 6. Raw YAML edge cases: out-of-range serialized values & minimal/partial m_Parameters.
        var outOfRangeAsset = Resources.Load<GameObject>("OutOfRangeField");
        RecordForceField("yaml/outofrange_high", outOfRangeAsset.transform.Find("High").GetComponent<ParticleSystemForceField>());
        RecordForceField("yaml/outofrange_neg", outOfRangeAsset.transform.Find("Neg").GetComponent<ParticleSystemForceField>());

        var minimalAsset = Resources.Load<GameObject>("MinimalField");
        RecordForceField("yaml/minimal_noparams", minimalAsset.transform.Find("NoParams").GetComponent<ParticleSystemForceField>());
        RecordForceField("yaml/minimal_partial", minimalAsset.transform.Find("PartialParams").GetComponent<ParticleSystemForceField>());

        // 7. Toggle active/enabled and re-check FindAll().
        sceneInactive.gameObject.SetActive(true);
        sceneDefault.enabled = false;
        var allAfter = ParticleSystemForceField.FindAll();
        Record("findall/after_toggle", new[]
        {
            allAfter.Length,
            Array.IndexOf(allAfter, sceneDefault) >= 0 ? 1f : 0f,
            Array.IndexOf(allAfter, sceneInactive) >= 0 ? 1f : 0f,
        });
    }
}
