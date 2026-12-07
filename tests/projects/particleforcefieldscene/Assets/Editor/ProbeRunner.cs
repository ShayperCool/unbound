using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>
/// Authors the scene, prefab, and 3D texture assets for the particleforcefieldscene probe
/// (<c>-executeMethod ProbeRunner.Create</c>) and records the Editor Play-mode reference
/// (<c>-executeMethod ProbeRunner.Record</c>).
/// </summary>
public static class ProbeRunner
{
    static AnimationCurve Curve(params float[] tv)
    {
        var c = new AnimationCurve();
        for (int i = 0; i + 1 < tv.Length; i += 2)
            c.AddKey(new Keyframe(tv[i], tv[i + 1]));
        return c;
    }

    static Texture3D CreateVectorFieldAsset(string path, Color fill)
    {
        var tex = new Texture3D(2, 2, 2, TextureFormat.RGBAFloat, false);
        tex.wrapMode = TextureWrapMode.Clamp;
        tex.filterMode = FilterMode.Point;
        var pixels = new Color[8];
        for (int i = 0; i < pixels.Length; i++) pixels[i] = fill;
        tex.SetPixels(pixels);
        tex.Apply(false, false);
        AssetDatabase.CreateAsset(tex, path);
        return tex;
    }

    static ParticleSystem CreateSimSystem(string name, Vector3 position, float startSpeed, Vector3 eulerAngles,
        ParticleSystemSimulationSpace space, ParticleSystemGameObjectFilter filter, int mask, params ParticleSystemForceField[] influences)
    {
        var go = new GameObject(name);
        go.transform.position = position;
        go.transform.eulerAngles = eulerAngles;
        var ps = go.AddComponent<ParticleSystem>();
        ps.Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
        ps.useAutoRandomSeed = false;
        ps.randomSeed = 12345u;
        var main = ps.main;
        main.playOnAwake = false;
        main.duration = 5f;
        main.loop = false;
        main.startLifetime = 4f;
        main.startSpeed = startSpeed;
        main.startSize = 1f;
        main.simulationSpace = space;
        var shape = ps.shape;
        shape.enabled = false;
        var emission = ps.emission;
        emission.enabled = false;
        var ext = ps.externalForces;
        ext.enabled = true;
        ext.multiplier = 1f;
        ext.influenceFilter = filter;
        ext.influenceMask = mask;
        if (influences != null && influences.Length > 0)
        {
            var so = new SerializedObject(ps);
            var list = so.FindProperty("ExternalForcesModule.influenceList");
            list.arraySize = influences.Length;
            for (int i = 0; i < influences.Length; i++)
                list.GetArrayElementAtIndex(i).objectReferenceValue = influences[i];
            so.ApplyModifiedPropertiesWithoutUndo();
        }
        return ps;
    }

    static void SetCurve(SerializedObject so, string prop, int state, float scalar, float minScalar, AnimationCurve max, AnimationCurve min)
    {
        so.FindProperty(prop + ".minMaxState").intValue = state;
        so.FindProperty(prop + ".scalar").floatValue = scalar;
        so.FindProperty(prop + ".minScalar").floatValue = minScalar;
        so.FindProperty(prop + ".maxCurve").animationCurveValue = max;
        so.FindProperty(prop + ".minCurve").animationCurveValue = min;
    }

    public static void Create()
    {
        Directory.CreateDirectory("Assets/Resources");
        Directory.CreateDirectory("Assets/Scenes");

        var vfA = CreateVectorFieldAsset("Assets/Resources/VectorFieldA.asset", new Color(1f, 0f, 0f, 1f));
        var vfB = CreateVectorFieldAsset("Assets/Resources/VectorFieldB.asset", new Color(0f, 1f, 0f, 1f));

        // 1. Prefab template with non-default fields across every serialized member.
        var tplGo = new GameObject("ForceFieldTemplate");
        var tpl = tplGo.AddComponent<ParticleSystemForceField>();
        tpl.shape = ParticleSystemForceFieldShape.Cylinder;
        tpl.startRange = 0.5f;
        tpl.endRange = 4.5f;
        tpl.length = 6.25f;
        tpl.gravityFocus = 0.35f;
        tpl.rotationRandomness = new Vector2(0.15f, 0.45f);
        tpl.multiplyDragByParticleSize = false;
        tpl.multiplyDragByParticleVelocity = true;
        tpl.directionX = new ParticleSystem.MinMaxCurve(2.25f);
        tpl.directionY = new ParticleSystem.MinMaxCurve(3f, Curve(0f, 0.5f, 1f, 1.5f));
        tpl.directionZ = new ParticleSystem.MinMaxCurve(-1.5f, 2.5f);
        tpl.gravity = new ParticleSystem.MinMaxCurve(0.5f, Curve(0f, 0.2f, 1f, 0.8f), Curve(0f, 1f, 1f, 0.4f));
        tpl.rotationSpeed = new ParticleSystem.MinMaxCurve(4.5f);
        tpl.rotationAttraction = new ParticleSystem.MinMaxCurve(0.25f);
        tpl.drag = new ParticleSystem.MinMaxCurve(0.8f, Curve(0f, 1f, 1f, 0.25f));
        tpl.vectorField = vfA;
        tpl.vectorFieldSpeed = new ParticleSystem.MinMaxCurve(3.5f);
        tpl.vectorFieldAttraction = new ParticleSystem.MinMaxCurve(0.6f);
        var tplPrefab = PrefabUtility.SaveAsPrefabAsset(tplGo, "Assets/Resources/ForceFieldTemplate.prefab");
        Object.DestroyImmediate(tplGo);

        // 2. Scene with direct fields, disabled/inactive controls, prefab instances with overrides,
        //    and ParticleSystems whose ExternalForcesModule references scene/prefab force fields.
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

        var goDefault = new GameObject("SceneDefault");
        goDefault.transform.position = new Vector3(-100f, 0f, 0f);
        goDefault.AddComponent<ParticleSystemForceField>();

        var goDisabled = new GameObject("SceneDisabled");
        goDisabled.transform.position = new Vector3(0f, 100f, 0f);
        var ffDisabled = goDisabled.AddComponent<ParticleSystemForceField>();
        ffDisabled.enabled = false;
        ffDisabled.shape = ParticleSystemForceFieldShape.Hemisphere;
        ffDisabled.endRange = 10f;
        ffDisabled.directionX = 9f;
        ffDisabled.gravity = 0f;

        var goInactive = new GameObject("SceneInactive");
        goInactive.transform.position = new Vector3(-200f, 0f, 0f);
        var ffInactive = goInactive.AddComponent<ParticleSystemForceField>();
        ffInactive.shape = ParticleSystemForceFieldShape.Box;
        ffInactive.endRange = 8f;
        ffInactive.directionY = 7f;
        ffInactive.gravity = 0f;
        ffInactive.vectorField = vfA;
        goInactive.SetActive(false);

        var goFull = new GameObject("SceneFullCurves");
        goFull.transform.position = new Vector3(-300f, 0f, 0f);
        var ffFull = goFull.AddComponent<ParticleSystemForceField>();
        ffFull.shape = ParticleSystemForceFieldShape.Box;
        ffFull.startRange = 0.25f;
        ffFull.endRange = 6.5f;
        ffFull.length = 3.25f;
        ffFull.gravityFocus = 0.4f;
        ffFull.rotationRandomness = new Vector2(0.2f, 0.7f);
        ffFull.multiplyDragByParticleSize = true;
        ffFull.multiplyDragByParticleVelocity = false;
        ffFull.vectorField = vfA;
        var soFull = new SerializedObject(ffFull);
        // Include unused scalars/curves in Constant/TwoConstants modes to verify ModuleCurve reading.
        SetCurve(soFull, "m_Parameters.m_DirectionCurveX", 0, 1.75f, 0.5f, Curve(0f, 2f, 1f, 3f), Curve(0f, 0.1f));
        SetCurve(soFull, "m_Parameters.m_DirectionCurveY", 1, -2.5f, 0.9f, Curve(0f, 0.25f, 1f, 1f), Curve(0f, 1f));
        SetCurve(soFull, "m_Parameters.m_DirectionCurveZ", 2, 2f, 0.3f, Curve(0f, 1f, 1f, 0.5f), Curve(0f, 0.25f, 1f, 0.75f));
        SetCurve(soFull, "m_Parameters.m_GravityCurve", 3, 1.25f, -0.75f, Curve(0f, 9f), Curve(0f, 8f));
        SetCurve(soFull, "m_Parameters.m_RotationSpeedCurve", 1, 5f, 0f, Curve(0f, 0.5f, 1f, 1f), Curve(0f, 1f));
        SetCurve(soFull, "m_Parameters.m_RotationAttractionCurve", 0, 0.35f, 0.1f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soFull, "m_Parameters.m_DragCurve", 3, 2.5f, 0.5f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soFull, "m_Parameters.m_VectorFieldSpeedCurve", 2, 4f, 0f, Curve(0f, 1f, 1f, 2f), Curve(0f, 0.5f, 1f, 1f));
        SetCurve(soFull, "m_Parameters.m_VectorFieldAttractionCurve", 1, 0.8f, 0f, Curve(0f, 0.5f, 1f, 1f), Curve(0f, 1f));
        soFull.ApplyModifiedPropertiesWithoutUndo();

        // Prefab instances: unmodified, overridden, and overridden-disabled.
        var instUnmod = (GameObject)PrefabUtility.InstantiatePrefab(tplPrefab);
        instUnmod.name = "PrefabInstanceUnmodified";
        instUnmod.transform.position = new Vector3(100f, 0f, 0f);

        var instOver = (GameObject)PrefabUtility.InstantiatePrefab(tplPrefab);
        instOver.name = "PrefabInstanceOverridden";
        instOver.transform.position = new Vector3(200f, 0f, 0f);
        var ffOver = instOver.GetComponent<ParticleSystemForceField>();
        var soOver = new SerializedObject(ffOver);
        soOver.FindProperty("m_Parameters.m_Shape").intValue = (int)ParticleSystemForceFieldShape.Box;
        soOver.FindProperty("m_Parameters.m_StartRange").floatValue = 0.25f;
        soOver.FindProperty("m_Parameters.m_EndRange").floatValue = 9f;
        soOver.FindProperty("m_Parameters.m_Length").floatValue = 2.75f;
        soOver.FindProperty("m_Parameters.m_GravityFocus").floatValue = 0.8f;
        soOver.FindProperty("m_Parameters.m_RotationRandomness").vector2Value = new Vector2(0.6f, 0.9f);
        soOver.FindProperty("m_Parameters.m_MultiplyDragByParticleSize").boolValue = true;
        soOver.FindProperty("m_Parameters.m_MultiplyDragByParticleVelocity").boolValue = false;
        soOver.FindProperty("m_Parameters.m_VectorField").objectReferenceValue = vfB;
        SetCurve(soOver, "m_Parameters.m_DirectionCurveX", 0, 5.5f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_DirectionCurveY", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_DirectionCurveZ", 0, -1.25f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_GravityCurve", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_RotationSpeedCurve", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_RotationAttractionCurve", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_DragCurve", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_VectorFieldSpeedCurve", 0, 6f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        SetCurve(soOver, "m_Parameters.m_VectorFieldAttractionCurve", 0, 0f, 0f, Curve(0f, 1f), Curve(0f, 1f));
        soOver.ApplyModifiedPropertiesWithoutUndo();

        var instDis = (GameObject)PrefabUtility.InstantiatePrefab(tplPrefab);
        instDis.name = "PrefabInstanceDisabled";
        instDis.transform.position = new Vector3(200f, 0f, 0f);
        var ffInstDis = instDis.GetComponent<ParticleSystemForceField>();
        var soInstDis = new SerializedObject(ffInstDis);
        soInstDis.FindProperty("m_Enabled").boolValue = false;
        soInstDis.ApplyModifiedPropertiesWithoutUndo();

        // Simulation rigs (far apart in world space).
        var goSimDir = new GameObject("SimDirField");
        goSimDir.transform.position = new Vector3(0f, 100f, 0f);
        var ffSimDir = goSimDir.AddComponent<ParticleSystemForceField>();
        ffSimDir.shape = ParticleSystemForceFieldShape.Box;
        ffSimDir.endRange = 10f;
        ffSimDir.directionX = 4f;
        ffSimDir.directionY = -2f;
        ffSimDir.gravity = 0f;
        CreateSimSystem("SimDirSystem", new Vector3(0f, 100f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.List, -1, ffSimDir, ffDisabled);
        CreateSimSystem("SimNullSlotSystem", new Vector3(0f, 100f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.List, -1, null, ffSimDir);

        var goLayerIn = new GameObject("SimLayerFieldIn");
        goLayerIn.layer = 8;
        goLayerIn.transform.position = new Vector3(100f, 100f, 0f);
        var ffLayerIn = goLayerIn.AddComponent<ParticleSystemForceField>();
        ffLayerIn.shape = ParticleSystemForceFieldShape.Box;
        ffLayerIn.endRange = 10f;
        ffLayerIn.directionZ = 5f;
        ffLayerIn.gravity = 0f;

        var goLayerOut = new GameObject("SimLayerFieldOut");
        goLayerOut.layer = 0;
        goLayerOut.transform.position = new Vector3(100f, 100f, 0f);
        var ffLayerOut = goLayerOut.AddComponent<ParticleSystemForceField>();
        ffLayerOut.shape = ParticleSystemForceFieldShape.Box;
        ffLayerOut.endRange = 10f;
        ffLayerOut.directionX = 50f;
        ffLayerOut.gravity = 0f;
        CreateSimSystem("SimLayerSystem", new Vector3(100f, 100f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.LayerMask, 1 << 8);

        var goSimGravRot = new GameObject("SimGravityRotField");
        goSimGravRot.transform.position = new Vector3(200f, 100f, 0f);
        var ffSimGravRot = goSimGravRot.AddComponent<ParticleSystemForceField>();
        ffSimGravRot.shape = ParticleSystemForceFieldShape.Sphere;
        ffSimGravRot.startRange = 0f;
        ffSimGravRot.endRange = 10f;
        ffSimGravRot.gravity = 0.5f;
        ffSimGravRot.rotationSpeed = 3f;
        ffSimGravRot.rotationAttraction = 0.4f;
        CreateSimSystem("SimGravityRotSystem", new Vector3(202f, 100f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.List, -1, ffSimGravRot);

        var goSimDrag = new GameObject("SimDragField");
        goSimDrag.transform.position = new Vector3(300f, 100f, 0f);
        var ffSimDrag = goSimDrag.AddComponent<ParticleSystemForceField>();
        ffSimDrag.shape = ParticleSystemForceFieldShape.Box;
        ffSimDrag.endRange = 10f;
        ffSimDrag.gravity = 0f;
        ffSimDrag.drag = 1.5f;
        ffSimDrag.multiplyDragByParticleSize = false;
        ffSimDrag.multiplyDragByParticleVelocity = false;
        CreateSimSystem("SimDragSystem", new Vector3(300f, 100f, 0f), 4f, new Vector3(0f, 90f, 0f),
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.List, -1, ffSimDrag);

        var goSimVf = new GameObject("SimVectorField");
        goSimVf.transform.position = new Vector3(400f, 100f, 0f);
        var ffSimVf = goSimVf.AddComponent<ParticleSystemForceField>();
        ffSimVf.shape = ParticleSystemForceFieldShape.Box;
        ffSimVf.endRange = 10f;
        ffSimVf.gravity = 0f;
        ffSimVf.vectorField = vfB;
        ffSimVf.vectorFieldSpeed = 4f;
        ffSimVf.vectorFieldAttraction = 0.5f;
        CreateSimSystem("SimVectorSystem", new Vector3(400f, 100f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.World, ParticleSystemGameObjectFilter.List, -1, ffSimVf);

        CreateSimSystem("SimPrefabOverrideSystem", new Vector3(201f, 0f, 0f), 0f, Vector3.zero,
            ParticleSystemSimulationSpace.Local, ParticleSystemGameObjectFilter.List, -1, ffOver, ffInstDis);

        EditorSceneManager.SaveScene(scene, "Assets/Scenes/Probe.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Scenes/Probe.unity", true) };
        AssetDatabase.SaveAssets();
        EditorApplication.Exit(0);
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }
}
