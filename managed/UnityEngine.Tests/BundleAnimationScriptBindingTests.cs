using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>AssetBundle AnimationClips (both YAML float curves and hashed player muscle clips)
    /// resolve MonoScript references pointing into loaded AssetBundle MonoScript tables (same bundle
    /// or external MonoScript bundle) without missing-script warnings, and target the exact script
    /// component when multiple MonoBehaviours share a field name.</summary>
    [Collection("Frames")]
    public class BundleAnimationScriptBindingTests : IDisposable
    {
        readonly List<Object> m_Owned = new List<Object>();

        public void Dispose()
        {
            foreach (var o in m_Owned) if (o) Object.DestroyImmediate(o);
        }

        T Own<T>(T o) where T : Object { m_Owned.Add(o); return o; }

        public sealed class DecoyCurveBehaviour : MonoBehaviour
        {
            public float _time = -1f;
            public Vector2 _noiseOffset = new Vector2(-1f, -1f);
        }

        public sealed class TargetCurveBehaviour : MonoBehaviour
        {
            public float _time;
            public Vector2 _noiseOffset;
        }

        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void BundleAnimationClip_ResolvesExternalBundleMonoScript_InFloatCurvesAndPlayerClip()
        {
            const string scriptCab = "CAB-test-monoscripts-anim";
            const string clipCab = "CAB-test-anim-curves";
            const long scriptFileId = -7419202063906046990L;

            string asmName = typeof(TargetCurveBehaviour).Assembly.GetName().Name + ".dll";
            string monoScriptYaml = $@"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!115 &{scriptFileId}
MonoScript:
  m_Name: TargetCurveBehaviour
  m_ClassName: {nameof(BundleAnimationScriptBindingTests)}+{nameof(TargetCurveBehaviour)}
  m_Namespace: {typeof(TargetCurveBehaviour).Namespace}
  m_AssemblyName: {asmName}
";
            BundleFiles.RegisterScripts(scriptCab, Unbound.Tests.UnityYaml.Parse(monoScriptYaml));

            // 1. Non-hashed bundle clip (`m_FloatCurves`) referencing external MonoScript bundle.
            string floatClipYaml = $@"AnimationClip:
  m_Name: BundleFloatScriptClip
  m_Legacy: 0
  m_FloatCurves:
  - curve:
      m_Curve:
      - time: 0
        value: 0
        inSlope: 0
        outSlope: 10
      - time: 1
        value: 10
        inSlope: 10
        outSlope: 0
      m_PreInfinity: 2
      m_PostInfinity: 2
    attribute: _time
    path: Child
    classID: 114
    script: {{fileID: {scriptFileId}, guid: bundle:{scriptCab}, type: 2}}
  - curve:
      m_Curve:
      - time: 0
        value: 0.25
        inSlope: 0
        outSlope: 0.5
      - time: 1
        value: 0.75
        inSlope: 0.5
        outSlope: 0
      m_PreInfinity: 2
      m_PostInfinity: 2
    attribute: _noiseOffset.y
    path: Child
    classID: 114
    script: {{fileID: {scriptFileId}, guid: bundle:{scriptCab}, type: 2}}
  m_AnimationClipSettings:
    m_StartTime: 0
    m_StopTime: 1
";

            // 2. Hashed PlayerClip (`m_MuscleClip` + `m_ClipBindingConstant`) referencing the same external MonoScript.
            uint childPathHash = HashedBindings.Crc32("Child");
            uint timeAttrHash = HashedBindings.Crc32("_time");
            uint noiseYAttrHash = HashedBindings.Crc32("_noiseOffset.y");
            string playerClipYaml = $@"AnimationClip:
  m_Name: BundleHashedScriptClip
  m_Legacy: 0
  m_MuscleClipSize: 1
  m_MuscleClip:
    m_StartTime: 0
    m_StopTime: 1
    m_LoopTime: 0
    m_Clip:
      data:
        m_ConstantClip:
          data:
          - 7.5
          - 0.625
  m_ClipBindingConstant:
    genericBindings:
    - path: {childPathHash}
      attribute: {timeAttrHash}
      script: {{fileID: {scriptFileId}, guid: bundle:{scriptCab}, type: 2}}
      typeID: 114
      customType: 0
      isPPtrCurve: 0
    - path: {childPathHash}
      attribute: {noiseYAttrHash}
      script: {{fileID: {scriptFileId}, guid: bundle:{scriptCab}, type: 2}}
      typeID: 114
      customType: 0
      isPPtrCurve: 0
    pptrCurveMapping: []
";

            // 3. Control clip referencing a genuinely missing bundle MonoScript.
            string missingClipYaml = $@"AnimationClip:
  m_Name: BundleMissingScriptControlClip
  m_Legacy: 0
  m_FloatCurves:
  - curve:
      m_Curve:
      - time: 0
        value: 5
        inSlope: 0
        outSlope: 0
      m_PreInfinity: 2
      m_PostInfinity: 2
    attribute: _time
    path: Child
    classID: 114
    script: {{fileID: 999999999, guid: bundle:CAB-nonexistent-scripts, type: 2}}
  m_AnimationClipSettings:
    m_StartTime: 0
    m_StopTime: 1
";

            var bundleResolver = new LoadedFile { Guid = "bundle:" + clipCab };
            var floatClip = Own(new AnimationClip { name = "BundleFloatScriptClip" });
            floatClip.ReadSerialized(TestYaml.DocumentBody(floatClipYaml), bundleResolver);

            var playerClip = Own(new AnimationClip { name = "BundleHashedScriptClip" });
            playerClip.ReadSerialized(TestYaml.DocumentBody(playerClipYaml), bundleResolver);

            var missingClip = Own(new AnimationClip { name = "BundleMissingScriptControlClip" });
            missingClip.ReadSerialized(TestYaml.DocumentBody(missingClipYaml), bundleResolver);

            var root = Own(new GameObject("Root"));
            var child = new GameObject("Child");
            child.transform.SetParent(root.transform, false);
            // Attach Decoy BEFORE Target so a broken untyped MonoBehaviour match would hit Decoy instead of Target!
            var decoy = child.AddComponent<DecoyCurveBehaviour>();
            var target = child.AddComponent<TargetCurveBehaviour>();

            var capture = new CaptureLogHandler();
            var prevHandler = Debug.unityLogger.logHandler;
            bool prevEnabled = Debug.unityLogger.logEnabled;
            Debug.unityLogger.logEnabled = true;
            Debug.unityLogger.logHandler = capture;
            try
            {
                floatClip.SampleAnimation(root, 0.5f);
                Assert.Equal(5f, target._time, 2);
                Assert.Equal(0.5f, target._noiseOffset.y, 2);
                Assert.Equal(-1f, decoy._time, 2);
                Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("BundleFloatScriptClip"));

                target._time = 0f;
                target._noiseOffset = Vector2.zero;
                playerClip.SampleAnimation(root, 0.5f);
                Assert.Equal(7.5f, target._time, 2);
                Assert.Equal(0.625f, target._noiseOffset.y, 2);
                Assert.Equal(-1f, decoy._time, 2);
                Assert.DoesNotContain(capture.Entries, e => e.Message.Contains("BundleHashedScriptClip"));

                // Control: missing bundle script still logs warning and does not mutate components.
                target._time = 1.25f;
                missingClip.SampleAnimation(root, 0f);
                Assert.Equal(1.25f, target._time, 2);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning
                    && e.Message.Contains("BundleMissingScriptControlClip")
                    && e.Message.Contains("script that could not be found"));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Debug.unityLogger.logEnabled = prevEnabled;
            }
        }
    }
}
