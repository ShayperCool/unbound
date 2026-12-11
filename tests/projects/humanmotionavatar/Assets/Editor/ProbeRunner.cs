using System.IO;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;

public static class ProbeRunner
{
    static void SetCurve(AnimationClip clip, string attr, params Keyframe[] keys)
    {
        AnimationUtility.SetEditorCurve(clip, EditorCurveBinding.FloatCurve("", typeof(Animator), attr), new AnimationCurve(keys));
    }

    static AnimationClip MakeHumanoidBase(string name, bool loopTime, bool loopBlend, bool bakeXZ, bool bakeY, bool bakeOri, bool mirror)
    {
        var clip = new AnimationClip { name = name, frameRate = 30f };
        // Body (RootT / RootQ) moves and turns distinctly from MotionT / MotionQ so we verify
        // that MotionT/MotionQ drives the root and RootT/RootQ places the body relative to MotionX.
        SetCurve(clip, "RootT.x", new Keyframe(0f, 0.10f), new Keyframe(0.5f, 0.25f), new Keyframe(1f, 0.45f));
        SetCurve(clip, "RootT.y", new Keyframe(0f, 0.95f), new Keyframe(0.5f, 1.05f), new Keyframe(1f, 0.98f));
        SetCurve(clip, "RootT.z", new Keyframe(0f, 0.05f), new Keyframe(0.5f, 0.40f), new Keyframe(1f, 0.85f));
        var rq0 = Quaternion.Euler(4f, 10f, -2f);
        var rq1 = Quaternion.Euler(-5f, 35f, 6f);
        var rq2 = Quaternion.Euler(2f, 60f, -3f);
        SetCurve(clip, "RootQ.x", new Keyframe(0f, rq0.x), new Keyframe(0.5f, rq1.x), new Keyframe(1f, rq2.x));
        SetCurve(clip, "RootQ.y", new Keyframe(0f, rq0.y), new Keyframe(0.5f, rq1.y), new Keyframe(1f, rq2.y));
        SetCurve(clip, "RootQ.z", new Keyframe(0f, rq0.z), new Keyframe(0.5f, rq1.z), new Keyframe(1f, rq2.z));
        SetCurve(clip, "RootQ.w", new Keyframe(0f, rq0.w), new Keyframe(0.5f, rq1.w), new Keyframe(1f, rq2.w));

        // Foot goals (as humanoid clips carry them) to verify GravityWeight / feet pivot behavior.
        SetCurve(clip, "LeftFootT.x", new Keyframe(0f, -0.10f), new Keyframe(0.5f, -0.12f), new Keyframe(1f, -0.08f));
        SetCurve(clip, "LeftFootT.y", new Keyframe(0f, -0.90f), new Keyframe(0.5f, -0.70f), new Keyframe(1f, -0.88f));
        SetCurve(clip, "LeftFootT.z", new Keyframe(0f, 0.05f), new Keyframe(0.5f, 0.25f), new Keyframe(1f, -0.15f));
        SetCurve(clip, "RightFootT.x", new Keyframe(0f, 0.10f), new Keyframe(0.5f, 0.14f), new Keyframe(1f, 0.11f));
        SetCurve(clip, "RightFootT.y", new Keyframe(0f, -0.90f), new Keyframe(0.5f, -0.88f), new Keyframe(1f, -0.72f));
        SetCurve(clip, "RightFootT.z", new Keyframe(0f, -0.10f), new Keyframe(0.5f, 0.05f), new Keyframe(1f, 0.28f));

        // A couple of muscle curves so clip.humanMotion is true.
        SetCurve(clip, "Spine Front-Back", new Keyframe(0f, 0.1f), new Keyframe(0.5f, -0.25f), new Keyframe(1f, 0.15f));
        SetCurve(clip, "Left Arm Down-Up", new Keyframe(0f, -0.2f), new Keyframe(0.5f, 0.35f), new Keyframe(1f, -0.1f));
        SetCurve(clip, "Right Arm Down-Up", new Keyframe(0f, 0.25f), new Keyframe(0.5f, -0.15f), new Keyframe(1f, 0.3f));

        var settings = AnimationUtility.GetAnimationClipSettings(clip);
        settings.startTime = 0f;
        settings.stopTime = 1f;
        settings.loopTime = loopTime;
        settings.loopBlend = loopBlend;
        settings.loopBlendPositionXZ = bakeXZ;
        settings.loopBlendPositionY = bakeY;
        settings.loopBlendOrientation = bakeOri;
        settings.keepOriginalPositionY = true;
        settings.mirror = mirror;
        AnimationUtility.SetAnimationClipSettings(clip, settings);
        return clip;
    }

    static void AddMotionT(AnimationClip clip)
    {
        SetCurve(clip, "MotionT.x", new Keyframe(0f, 0.05f), new Keyframe(0.5f, 0.45f), new Keyframe(1f, 0.90f));
        SetCurve(clip, "MotionT.y", new Keyframe(0f, 0.00f), new Keyframe(0.5f, 0.20f), new Keyframe(1f, 0.10f));
        SetCurve(clip, "MotionT.z", new Keyframe(0f, 0.10f), new Keyframe(0.5f, 0.80f), new Keyframe(1f, 1.60f));
    }

    static void AddMotionQ(AnimationClip clip)
    {
        // Include pitch and roll as well as yaw to verify full 3D MotionQ rotation delta.
        var mq0 = Quaternion.Euler(5f, 15f, -4f);
        var mq1 = Quaternion.Euler(-8f, 50f, 10f);
        var mq2 = Quaternion.Euler(6f, 95f, -6f);
        SetCurve(clip, "MotionQ.x", new Keyframe(0f, mq0.x), new Keyframe(0.5f, mq1.x), new Keyframe(1f, mq2.x));
        SetCurve(clip, "MotionQ.y", new Keyframe(0f, mq0.y), new Keyframe(0.5f, mq1.y), new Keyframe(1f, mq2.y));
        SetCurve(clip, "MotionQ.z", new Keyframe(0f, mq0.z), new Keyframe(0.5f, mq1.z), new Keyframe(1f, mq2.z));
        SetCurve(clip, "MotionQ.w", new Keyframe(0f, mq0.w), new Keyframe(0.5f, mq1.w), new Keyframe(1f, mq2.w));
    }

    static void SaveClipAndController(AnimationClip clip, string baseName)
    {
        string clipPath = $"Assets/Resources/{baseName}.anim";
        AssetDatabase.CreateAsset(clip, clipPath);
        var ctrl = AnimatorController.CreateAnimatorControllerAtPath($"Assets/Resources/{baseName}.controller");
        var state = ctrl.layers[0].stateMachine.AddState("Play");
        state.motion = clip;
        ctrl.layers[0].stateMachine.defaultState = state;
        EditorUtility.SetDirty(ctrl);
    }

    public static void Create()
    {
        Directory.CreateDirectory("Assets/Resources");
        Directory.CreateDirectory("Assets/Scenes");

        var full = MakeHumanoidBase("MotionFull", loopTime: true, loopBlend: false, bakeXZ: false, bakeY: false, bakeOri: false, mirror: false);
        AddMotionT(full);
        AddMotionQ(full);
        SaveClipAndController(full, "MotionFull");

        var qOnly = MakeHumanoidBase("MotionQOnly", loopTime: true, loopBlend: false, bakeXZ: false, bakeY: false, bakeOri: false, mirror: false);
        AddMotionQ(qOnly);
        SaveClipAndController(qOnly, "MotionQOnly");

        var tOnly = MakeHumanoidBase("MotionTOnly", loopTime: false, loopBlend: false, bakeXZ: false, bakeY: false, bakeOri: false, mirror: false);
        AddMotionT(tOnly);
        SaveClipAndController(tOnly, "MotionTOnly");

        var bake = MakeHumanoidBase("MotionBakeFlags", loopTime: true, loopBlend: true, bakeXZ: true, bakeY: true, bakeOri: true, mirror: false);
        AddMotionT(bake);
        AddMotionQ(bake);
        SaveClipAndController(bake, "MotionBakeFlags");

        var mirror = MakeHumanoidBase("MotionMirror", loopTime: true, loopBlend: false, bakeXZ: false, bakeY: false, bakeOri: false, mirror: true);
        AddMotionT(mirror);
        AddMotionQ(mirror);
        SaveClipAndController(mirror, "MotionMirror");

        // Generic clip with only MotionT curves (partial motion curves without human curves).
        var genT = new AnimationClip { name = "GenericMotionTOnly", frameRate = 30f };
        AddMotionT(genT);
        var gs = AnimationUtility.GetAnimationClipSettings(genT);
        gs.startTime = 0f;
        gs.stopTime = 1f;
        gs.loopTime = false;
        AnimationUtility.SetAnimationClipSettings(genT, gs);
        SaveClipAndController(genT, "GenericMotionTOnly");

        // Controller playing HumanA's Walk clip for verifying auto-mapped avatars animate identically.
        var humanAClip = Resources.Load<AnimationClip>("HumanA");
        if (humanAClip == null)
        {
            foreach (var obj in AssetDatabase.LoadAllAssetsAtPath("Assets/Resources/HumanA.fbx"))
                if (obj is AnimationClip ac && !ac.name.StartsWith("__preview__")) { humanAClip = ac; break; }
        }
        var walkCtrl = AnimatorController.CreateAnimatorControllerAtPath("Assets/Resources/HumanAWalk.controller");
        var walkState = walkCtrl.layers[0].stateMachine.AddState("Walk");
        walkState.motion = humanAClip;
        walkCtrl.layers[0].stateMachine.defaultState = walkState;
        EditorUtility.SetDirty(walkCtrl);

        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();

        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        new GameObject("HumanMotionAvatarProbe").AddComponent<HumanMotionAvatarProbe>();
        EditorSceneManager.SaveScene(scene, "Assets/Scenes/Probe.unity");
        EditorBuildSettings.scenes = new[] { new EditorBuildSettingsScene("Assets/Scenes/Probe.unity", true) };
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }
}
