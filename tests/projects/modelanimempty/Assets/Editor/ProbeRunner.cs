using System;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;

/// <summary>
/// <c>Create</c> (batchmode) configures ModelImporter settings for each model in
/// Assets/Resources/Models and writes AnimatorControllers for runtime playback checks.
/// With <c>MODEL_ANIM_EMPTY_OUT</c> set, a windowed Editor opens the scene, enters Play mode
/// and quits when <see cref="EmptyCurveProbe"/> has written its record.
/// </summary>
[InitializeOnLoad]
public static class ProbeRunner
{
    static ProbeRunner()
    {
        if (typeof(Camera).Assembly.GetType("Unbound.Runtime.FrameBuilder") != null) return;
        if (Environment.GetEnvironmentVariable("MODEL_ANIM_EMPTY_OUT") == null || Application.isBatchMode) return;
        if (SessionState.GetBool("EmptyCurveProbe.finished", false))
        {
            EditorApplication.delayCall += () => EditorApplication.Exit(0);
            return;
        }
        if (!EditorApplication.isPlayingOrWillChangePlaymode)
            EditorApplication.delayCall += Begin;
        EditorApplication.playModeStateChanged += state =>
        {
            if (state == PlayModeStateChange.EnteredEditMode && SessionState.GetBool("EmptyCurveProbe.finished", false))
                EditorApplication.Exit(0);
        };
        EditorApplication.update += Tick;
    }

    static void Begin()
    {
        int ticks = 0;
        EditorApplication.CallbackFunction wait = null;
        wait = () =>
        {
            if (++ticks < 30) return;
            EditorApplication.update -= wait;
            EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
            foreach (var view in Resources.FindObjectsOfTypeAll<SceneView>()) view.Close();
            var game = EditorWindow.GetWindow(typeof(EditorWindow).Assembly.GetType("UnityEditor.GameView"));
            game.Focus();
            PlayModeWindow.SetPlayModeFocused(true);
            EditorApplication.EnterPlaymode();
        };
        EditorApplication.update += wait;
    }

    static void Tick()
    {
        if (EditorApplication.isPaused) EditorApplication.isPaused = false;
        if (!EditorApplication.isPlaying || !EmptyCurveProbe.Finished) return;
        SessionState.SetBool("EmptyCurveProbe.finished", true);
        EditorApplication.ExitPlaymode();
    }

    static AvatarMask AllTransformsMask(GameObject model)
    {
        var mask = new AvatarMask();
        mask.AddTransformPath(model.transform, true);
        for (int i = 0; i < mask.transformCount; i++)
            mask.SetTransformActive(i, true);
        return mask;
    }

    public static void Create()
    {
        foreach (var path in Directory.GetFiles("Assets/Resources/Models", "*.fbx").OrderBy(p => p, StringComparer.Ordinal))
        {
            var name = Path.GetFileNameWithoutExtension(path);
            var importer = (ModelImporter)AssetImporter.GetAtPath(path);
            importer.importAnimation = name != "TargetRig";
            importer.removeConstantScaleCurves = name.Contains("RemoveConstScale");
            importer.importAnimatedCustomProperties = name == "Extras" || name == "MultiLayer";

            if (name.StartsWith("ChannelsLegacy", StringComparison.Ordinal))
            {
                importer.animationType = ModelImporterAnimationType.Legacy;
                importer.animationCompression = name.EndsWith("Off", StringComparison.Ordinal)
                    ? ModelImporterAnimationCompression.Off
                    : ModelImporterAnimationCompression.Optimal;
            }
            else if (name.StartsWith("Human", StringComparison.Ordinal))
            {
                importer.animationType = ModelImporterAnimationType.Human;
                importer.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
                importer.animationCompression = ModelImporterAnimationCompression.Off;
            }
            else
            {
                importer.animationType = ModelImporterAnimationType.Generic;
                importer.avatarSetup = ModelImporterAvatarSetup.NoAvatar;
                if (name.EndsWith("Off", StringComparison.Ordinal))
                    importer.animationCompression = ModelImporterAnimationCompression.Off;
                else if (name.EndsWith("Reduced", StringComparison.Ordinal))
                    importer.animationCompression = ModelImporterAnimationCompression.KeyframeReduction;
                else
                    importer.animationCompression = ModelImporterAnimationCompression.Optimal;
            }

            importer.SaveAndReimport();

            if (name == "HumanMaskNone")
            {
                importer.humanDescription = importer.humanDescription;
                importer.SaveAndReimport();
            }

            if (name == "HumanMaskModel")
            {
                var model = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                var clipAnim = new ModelImporterClipAnimation
                {
                    name = "Take 001",
                    takeName = "Take 001",
                    firstFrame = 0f,
                    lastFrame = 30f,
                    maskType = ClipAnimationMaskType.CreateFromThisModel,
                };
                clipAnim.ConfigureClipFromMask(AllTransformsMask(model));
                clipAnim.maskType = ClipAnimationMaskType.CreateFromThisModel;
                importer.clipAnimations = new[] { clipAnim };
                importer.SaveAndReimport();
            }

            if (name == "ChannelsGenericOff" || name == "ChannelsGenericReduced"
                || name == "ChannelsGenericOptimal" || name == "ChannelsGenericRemoveConstScale")
            {
                var clip = AssetDatabase.LoadAllAssetsAtPath(path).OfType<AnimationClip>()
                    .First(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal));
                AnimatorController.CreateAnimatorControllerAtPathWithClip("Assets/Resources/C_" + name + ".controller", clip);
            }
        }
        AssetDatabase.SaveAssets();
    }
}
