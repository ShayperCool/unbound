using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// The ears of the scene. One should be active: with none nothing is heard, with several Unity
    /// warns. Unbound keeps the most recently enabled pose and warns when the count changes;
    /// each active listener contributes its DSP chain. <c>volume</c> starts at the project's global volume
    /// (AudioManager.asset); <c>pause</c> pauses every source that does not ignore it.
    /// </summary>
    [ClassId(81)]
    [EnabledOnlySerializedState]
    [RequireComponent(typeof(Transform))]
    public sealed partial class AudioListener : AudioBehaviour
    {
        internal AudioVelocityUpdateMode m_VelocityUpdateMode = AudioVelocityUpdateMode.Auto;
        internal Vector3 m_LastPosition;
        internal Vector3 m_Velocity;
        internal bool m_HasLastPosition;
        internal Dictionary<ulong, AudioFilterDescriptor> m_FilterDescriptors;
        internal AudioFilterDescriptor[] m_FilterTable;
        internal HashSet<int> m_FilterMembers, m_NextFilterMembers;
        internal bool m_HasFilterFrame, m_FilterLifetimeChanged, m_FilterConnectionChanged;
        internal LinkedListNode<AudioListener> m_FilterConnection;
        // The loop the last position was sampled in (false: the frame loop).
        internal bool m_MotionInFixedStep;
        internal bool m_TrackedFixedMode;

        public AudioListener() { }

        static AudioListener() => AudioSystem.EnsureRegistered();

        public static float volume
        {
            get => AudioSystem.ListenerVolume;
            set => AudioSystem.ListenerVolume = Mathf.Clamp01(value);
        }

        public static bool pause
        {
            get => AudioSystem.ListenerPaused;
            set => AudioSystem.ListenerPaused = value;
        }

        public AudioVelocityUpdateMode velocityUpdateMode
        {
            get => m_VelocityUpdateMode;
            set
            {
                if (m_VelocityUpdateMode == value) return;
                m_VelocityUpdateMode = value;
                AudioSystem.UpdateListenerFixedMode(this);
            }
        }

        [Obsolete("GetOutputData returning a float[] is deprecated, use GetOutputData and pass a pre allocated array instead.")]
        public static float[] GetOutputData(int numSamples, int channel)
        {
            var samples = new float[numSamples];
            GetOutputData(samples, channel);
            return samples;
        }

        public static void GetOutputData(float[] samples, int channel)
        {
            AudioSystem.CheckMainThread("GetOutputData");
            if (samples == null) throw new ArgumentNullException(nameof(samples));
            AudioBackend.Current.OutputData(0, channel, samples, -1);
        }

        [Obsolete("GetSpectrumData returning a float[] is deprecated, use GetSpectrumData and pass a pre allocated array instead.")]
        public static float[] GetSpectrumData(int numSamples, int channel, FFTWindow window)
        {
            var samples = new float[numSamples];
            GetSpectrumData(samples, channel, window);
            return samples;
        }

        public static void GetSpectrumData(float[] samples, int channel, FFTWindow window)
        {
            AudioSystem.CheckMainThread("GetSpectrumData");
            if (samples == null) throw new ArgumentNullException(nameof(samples));
            if (!AudioSystem.ValidSpectrumLength(samples.Length)) return;
            AudioBackend.Current.OutputData(0, channel, samples, (int)window);
        }

        internal void UpdateMotion(double deltaTime)
        {
            var position = transform.position;
            AudioSystem.SampleMotion(m_GameObject, false, position, deltaTime,
                ref m_LastPosition, ref m_HasLastPosition, ref m_Velocity);
        }

        /// <summary>Samples the velocity when <paramref name="fixedStep"/> is the loop
        /// <c>velocityUpdateMode</c> picks (<see cref="AudioSystem.UpdatesInFixedStep"/>). When the
        /// picked loop changes, sampling starts again from the next position and the last velocity
        /// is kept until then (Unbound's choice, unmeasured).</summary>
        internal bool SampleMotion(bool fixedStep, double deltaTime)
        {
            bool inFixedStep = AudioSystem.UpdatesInFixedStep(m_VelocityUpdateMode, m_GameObject);
            if (inFixedStep != fixedStep) return inFixedStep;
            if (inFixedStep != m_MotionInFixedStep)
            {
                m_MotionInFixedStep = inFixedStep;
                m_HasLastPosition = false;
            }
            if (!fixedStep)
            {
                UpdateMotion(deltaTime);
                return false;
            }
            // The step's simulated pose, not an interpolated Transform's (Unbound's choice, unmeasured).
            var position = AudioSystem.FixedStepPosition(transform);
            AudioSystem.SampleMotion(m_GameObject, false, position, deltaTime,
                ref m_LastPosition, ref m_HasLastPosition, ref m_Velocity);
            return true;
        }

        internal override void OnEngineEnable()
        {
            m_HasLastPosition = false;
            m_Velocity = Vector3.zero;
            AudioSystem.Add(this);
        }

        internal override void OnEngineDisable()
        {
            m_FilterLifetimeChanged = true;
            AudioSystem.Remove(this);
        }

        internal override void OnEngineDestroy() => AudioSystem.Remove(this);

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            m_VelocityUpdateMode = ((AudioListener)source).m_VelocityUpdateMode;
            AudioSystem.UpdateListenerFixedMode(this);
        }
    }
}
