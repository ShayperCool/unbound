using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;

namespace UnityEngine
{
    // The AudioSource filter components the mixer runs (docs/AUDIO.md). Unity 6000.0: "The ordering
    // of the components is important, since it reflects the order in which the effects will be
    // applied to the source audio", and an effect "is applied only when its component is enabled"
    // (Manual, Use audio filters); an OnAudioFilterRead script "is inserted in the same order as the
    // MonoBehaviour script is shown in the Inspector" (Scripting API). The DSP reuses the AudioMixer
    // Lowpass, Highpass and Echo kernels measured on mixer groups; the low-pass and high-pass
    // components on an AudioSource are measured in tests/projects/audiolowpass (Unity 6000.0.71f1).
    // The descriptor clamps to the Scripting API's ranges (cutoff 10 to 22000, resonance 1 to 10),
    // as the Editor's DSP does with what its setters keep: the high-pass setters and both resonance
    // setters return what was set; the low-pass cutoff is a curve (AudioLowPassFilter). Serialized
    // values are read as stored. Parameters reach the mixer with the source's next packet (at the
    // latest the next audio update).

    /// <summary>Passes the low frequencies of an AudioSource. The cutoff is a curve over the
    /// listener's distance (matches the Unity 6000.0.71f1 Editor, tests/projects/audiolowpass;
    /// <see cref="Compat.AudioLowPassCurveMeasured"/>): each key a cutoff stored as
    /// (cutoff - 10) / 21990, clamped to 0..1, each key time a distance over the source's
    /// maxDistance. <see cref="cutoffFrequency"/> reads the first key and sets a curve of one key;
    /// a curve of more than one key sets the cutoff at the listener's distance every source update
    /// (<see cref="AudioSource.DistanceCurveValue"/>). A new filter's key is 5000 / 22000, so its
    /// cutoff reads 5007.7 Hz. Resonance Q is kept as set (default 1). Other releases keep the
    /// cutoff as set, clamped to 10..22000 (default 5000), and refuse a custom cutoff curve.</summary>
    [ClassId(169)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioLowPassFilter : Behaviour
    {
        /// <summary>The lowest cutoff, and the span of cutoffs above it the curve's 0..1 covers.</summary>
        const float MinCutoff = 10f, CutoffSpan = 21990f, MaxCutoff = MinCutoff + CutoffSpan;
        /// <summary>A new filter's key: 5000 Hz over 22000 (not over the span the cutoff reads).</summary>
        const float DefaultKey = 5000f / 22000f;
        /// <summary>The documented default cutoff, kept where the curve is not measured.</summary>
        const float DefaultCutoff = 5000f;
        /// <summary>The newest serialized version whose curve keys are in world units (times
        /// maxDistance, read back over the source's maxDistance).</summary>
        const int WorldUnitsVersion = 2;

        internal AnimationCurve m_Curve = DefaultCurve();
        /// <summary>The cutoff where the curve is not measured (<see cref="Compat.AudioLowPassCurveMeasured"/>).</summary>
        internal float m_CutoffFrequency = DefaultCutoff;
        internal float m_LowpassResonanceQ = 1f;
        /// <summary>The serialized curve's key times are still in world units.</summary>
        bool m_KeysInWorldUnits;
        bool m_ReportedInvalid;

        static AnimationCurve DefaultCurve() => new AnimationCurve(new Keyframe(0f, DefaultKey));

        /// <summary>The cutoff of a key: 10 below zero, else up to 22000.</summary>
        static float Cutoff(float key) => key < 0f ? MinCutoff : MathF.Min(1f, key) * CutoffSpan + MinCutoff;

        float FirstKey => m_Curve.length > 0 ? m_Curve[0].value : DefaultKey;

        public float cutoffFrequency
        {
            get
            {
                if (!Compat.AudioLowPassCurveMeasured) return m_CutoffFrequency;
                Normalize();
                return Cutoff(FirstKey);
            }
            set
            {
                if (!Compat.AudioLowPassCurveMeasured)
                {
                    m_CutoffFrequency = Mathf.Clamp(value, MinCutoff, MaxCutoff);
                    return;
                }
                float key = (value - MinCutoff) / CutoffSpan;
                float clamped = key <= 1f ? key : 1f;
                // The curve becomes one key at time 0, in place (its wrap modes kept).
                var only = new Keyframe(0f, key < 0f ? 0f : clamped);
                while (m_Curve.length > 1) m_Curve.RemoveKey(m_Curve.length - 1);
                if (m_Curve.length == 1) m_Curve.MoveKey(0, only);
                else m_Curve.AddKey(only);
                m_KeysInWorldUnits = false;
            }
        }

        public float lowpassResonanceQ
        {
            get => m_LowpassResonanceQ;
            set => m_LowpassResonanceQ = value;
        }

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("AudioLowPassFilter.lowpassResonaceQ is obsolete. Use lowpassResonanceQ instead (UnityUpgradable) -> lowpassResonanceQ", true)]
        public float lowpassResonaceQ
        {
            get => lowpassResonanceQ;
            set => lowpassResonanceQ = value;
        }

        /// <summary>A copy of the cutoff curve. Setting one copies it, its times scaled to end
        /// at one when it ends past one; a curve without keys is refused with an error.</summary>
        public AnimationCurve customCutoffCurve
        {
            get
            {
                if (!Compat.AudioLowPassCurveMeasured) throw AudioFilterChain.CustomCutoffCurve();
                Normalize();
                return new AnimationCurve(m_Curve.keys) { preWrapMode = m_Curve.preWrapMode, postWrapMode = m_Curve.postWrapMode };
            }
            set
            {
                if (!Compat.AudioLowPassCurveMeasured) throw AudioFilterChain.CustomCutoffCurve();
                if (value == null) throw new ArgumentNullException(nameof(value));
                if (value.length == 0)
                {
                    Debug.LogError("AudioLowPassFilter.customCutoffCurve must be passed an AnimationCurve with at least 1 element.");
                    return;
                }
                m_Curve = AudioSource.NormalizedDistanceCurve(value);
                m_KeysInWorldUnits = false;
            }
        }

        /// <summary>The curve of an older serialized version in the normalized distances: its
        /// times over the source's maxDistance (kept as they are without a positive one).</summary>
        void Normalize()
        {
            if (!m_KeysInWorldUnits) return;
            var source = m_GameObject != null ? m_GameObject.GetComponent<AudioSource>() : null;
            if (source == null) return;
            m_KeysInWorldUnits = false;
            if (source.m_MaxDistance > 0f) AudioSource.ScaleTimes(m_Curve, 1f / source.m_MaxDistance);
        }

        /// <summary>The filter's DSP values: the cutoff of its curve at the listener's distance
        /// from <paramref name="source"/> (none: the AudioListener's filter, which reads the
        /// first key).</summary>
        internal bool Describe(AudioSource source, out AudioFilterDescriptor d)
        {
            float cutoff;
            if (Compat.AudioLowPassCurveMeasured)
            {
                Normalize();
                cutoff = Cutoff(source != null ? source.DistanceCurveValue(m_Curve) : FirstKey);
            }
            else cutoff = Mathf.Clamp(m_CutoffFrequency, MinCutoff, MaxCutoff);
            d = new AudioFilterDescriptor
            {
                Kind = AudioFilterKind.LowPass,
                Cutoff = cutoff,
                Resonance = Mathf.Clamp(m_LowpassResonanceQ, 1f, 10f),
            };
            return AudioFilterChain.Finite(this, ref m_ReportedInvalid, cutoff, m_LowpassResonanceQ);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (AudioLowPassFilter)source;
            s.Normalize();
            m_Curve = new AnimationCurve(s.m_Curve.keys) { preWrapMode = s.m_Curve.preWrapMode, postWrapMode = s.m_Curve.postWrapMode };
            m_KeysInWorldUnits = s.m_KeysInWorldUnits;
            m_CutoffFrequency = s.m_CutoffFrequency;
            m_LowpassResonanceQ = s.m_LowpassResonanceQ;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_LowpassResonanceQ = body.Float("m_LowpassResonanceQ", 1f);
            bool keyed = body.Get("lowpassLevelCustomCurve") is YNode curve && curve.Kind == YKind.Map && (curve.Get("m_Curve")?.Count ?? 0) > 0;
            if (Compat.AudioLowPassCurveMeasured)
            {
                // A curve without keys is the default one (a loaded filter's consistency check).
                m_Curve = keyed ? BuiltinReaders.AnimationCurve((YNode)body.Get("lowpassLevelCustomCurve")) : DefaultCurve();
                m_KeysInWorldUnits = body.Int("serializedVersion", 1) <= WorldUnitsVersion;
            }
            else
            {
                m_CutoffFrequency = body.Float("m_CutoffFrequency", DefaultCutoff);
                if (keyed)
                    Debug.LogError("Unbound: AudioLowPassFilter's serialized custom cutoff curve is not supported on this Unity release; '" + m_GameObject?.m_Name + "' runs at a fixed cutoff of " + m_CutoffFrequency + " Hz", this);
            }
            // The cutoff field of older files is not read (the curve is the cutoff).
            AudioFilterChain.CheckSerialized(this, body, "m_CutoffFrequency", "m_LowpassResonanceQ", "lowpassLevelCustomCurve");
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }

    /// <summary>Passes the high frequencies of an AudioSource. Cutoff 10 to 22000 Hz (default
    /// 5000), resonance Q 1 to 10 (default 1), each kept as set and clamped by the DSP (matches the
    /// Unity 6000.0.71f1 Editor, tests/projects/audiolowpass high_*).</summary>
    [ClassId(165)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioHighPassFilter : Behaviour
    {
        internal float m_CutoffFrequency = 5000f;
        internal float m_HighpassResonanceQ = 1f;
        bool m_ReportedInvalid;

        public float cutoffFrequency
        {
            get => m_CutoffFrequency;
            set => m_CutoffFrequency = value;
        }

        public float highpassResonanceQ
        {
            get => m_HighpassResonanceQ;
            set => m_HighpassResonanceQ = value;
        }

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("AudioHighPassFilter.highpassResonaceQ is obsolete. Use highpassResonanceQ instead (UnityUpgradable) -> highpassResonanceQ", true)]
        public float highpassResonaceQ
        {
            get => highpassResonanceQ;
            set => highpassResonanceQ = value;
        }

        internal bool Describe(out AudioFilterDescriptor d)
        {
            d = new AudioFilterDescriptor
            {
                Kind = AudioFilterKind.HighPass,
                Cutoff = Mathf.Clamp(m_CutoffFrequency, 10f, 22000f),
                Resonance = Mathf.Clamp(m_HighpassResonanceQ, 1f, 10f),
            };
            return AudioFilterChain.Finite(this, ref m_ReportedInvalid, m_CutoffFrequency, m_HighpassResonanceQ);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (AudioHighPassFilter)source;
            m_CutoffFrequency = s.m_CutoffFrequency;
            m_HighpassResonanceQ = s.m_HighpassResonanceQ;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_CutoffFrequency = body.Float("m_CutoffFrequency", 5000f);
            m_HighpassResonanceQ = body.Float("m_HighpassResonanceQ", 1f);
            AudioFilterChain.CheckSerialized(this, body, "m_CutoffFrequency", "m_HighpassResonanceQ");
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }

    /// <summary>Repeats an AudioSource's sound after a delay. Delay 10 to 5000 ms (default 500),
    /// decay ratio 0 to 1 (default 0.5), dry and wet mix 0 to 1 (default 1).</summary>
    [ClassId(168)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioEchoFilter : Behaviour
    {
        internal float m_Delay = 500f;
        internal float m_DecayRatio = 0.5f;
        internal float m_DryMix = 1f;
        internal float m_WetMix = 1f;
        bool m_ReportedInvalid;

        public float delay
        {
            get => m_Delay;
            set => m_Delay = Compat.AudioComponentEchoDelayMeasured && float.IsFinite(value)
                ? unchecked((uint)(long)value) : value;
        }

        public float decayRatio
        {
            get => m_DecayRatio;
            set => m_DecayRatio = value;
        }

        public float dryMix
        {
            get => m_DryMix;
            set => m_DryMix = value;
        }

        public float wetMix
        {
            get => m_WetMix;
            set => m_WetMix = value;
        }

        internal bool Describe(out AudioFilterDescriptor d)
        {
            d = new AudioFilterDescriptor
            {
                Kind = AudioFilterKind.Echo,
                Delay = Mathf.Clamp(m_Delay, Compat.AudioComponentEchoDelayMeasured ? 1f : 10f, 5000f),
                Decay = Mathf.Clamp01(m_DecayRatio),
                DryMix = Mathf.Clamp01(m_DryMix),
                WetMix = Mathf.Clamp01(m_WetMix),
            };
            return AudioFilterChain.Finite(this, ref m_ReportedInvalid, m_Delay, m_DecayRatio, m_DryMix, m_WetMix);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (AudioEchoFilter)source;
            m_Delay = s.m_Delay;
            m_DecayRatio = s.m_DecayRatio;
            m_DryMix = s.m_DryMix;
            m_WetMix = s.m_WetMix;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            delay = body.Float("m_Delay", 500f);
            m_DecayRatio = body.Float("m_DecayRatio", 0.5f);
            m_DryMix = body.Float("m_DryMix", 1f);
            m_WetMix = body.Float("m_WetMix", 1f);
            AudioFilterChain.CheckSerialized(this, body, "m_Delay", "m_DecayRatio", "m_DryMix", "m_WetMix");
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }

    /// <summary>AudioSource Chorus, measured with the mixer kernel on 6000.0.71f1.
    /// Setters retain their arguments. The DSP clamps volumes, rate, depth and negative delay;
    /// delay above 100 ms leaves its previous DSP value.</summary>
    [ClassId(166)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioChorusFilter : Behaviour
    {
        static readonly string[] s_Fields = { "m_DryMix", "m_WetMix1", "m_WetMix2", "m_WetMix3", "m_Delay", "m_Rate", "m_Depth" };
        static readonly float[] s_Defaults = { 0.5f, 0.5f, 0.5f, 0.5f, 40f, 0.8f, 0.03f };
        readonly float[] m_Values = (float[])s_Defaults.Clone();
        bool m_ReportedInvalid;
        public float dryMix { get => m_Values[0]; set => m_Values[0] = value; }
        public float wetMix1 { get => m_Values[1]; set => m_Values[1] = value; }
        public float wetMix2 { get => m_Values[2]; set => m_Values[2] = value; }
        public float wetMix3 { get => m_Values[3]; set => m_Values[3] = value; }
        public float delay { get => m_Values[4]; set => m_Values[4] = value; }
        public float rate { get => m_Values[5]; set => m_Values[5] = value; }
        public float depth { get => m_Values[6]; set => m_Values[6] = value; }
        [Obsolete("Warning! Feedback is deprecated. This property does nothing.")]
        public float feedback
        {
            get { Debug.LogWarning("Warning! Feedback is deprecated. This property does nothing."); return 0f; }
            set { Debug.LogWarning("Warning! Feedback is deprecated. This property does nothing."); }
        }
        internal unsafe bool Describe(out AudioFilterDescriptor d)
        {
            d = new AudioFilterDescriptor { Kind = AudioFilterKind.Chorus };
            bool finite = Array.TrueForAll(m_Values, float.IsFinite);
            if (!AudioFilterChain.Finite(this, ref m_ReportedInvalid, finite ? 0f : float.NaN, 0f)) return false;
            for (int i = 0; i < m_Values.Length; i++)
                d.Reverb[i] = i == 4 ? m_Values[i] : Mathf.Clamp(m_Values[i], 0f, i == 5 ? 20f : 1f);
            return true;
        }
        internal override void CopyFrom(Component source, Func<Object, Object> remap) =>
            Array.Copy(((AudioChorusFilter)source).m_Values, m_Values, m_Values.Length);
        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            for (int i = 0; i < m_Values.Length; i++) m_Values[i] = body.Float(s_Fields[i], s_Defaults[i]);
            AudioFilterChain.CheckSerialized(this, body, s_Fields);
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }

    /// <summary>The measured AudioMixer Distortion kernel on an AudioSource. Native keeps setter
    /// values verbatim and clamps the DSP amount to 0..1 (6000.0.71f1, audiodistortion).</summary>
    [ClassId(170)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioDistortionFilter : Behaviour
    {
        internal float m_DistortionLevel = 0.5f;
        bool m_ReportedInvalid;
        public float distortionLevel { get => m_DistortionLevel; set => m_DistortionLevel = value; }

        internal bool Describe(out AudioFilterDescriptor d)
        {
            d = new AudioFilterDescriptor { Kind = AudioFilterKind.Distortion, Cutoff = Mathf.Clamp01(m_DistortionLevel) };
            return AudioFilterChain.Finite(this, ref m_ReportedInvalid, m_DistortionLevel, 0f);
        }
        internal override void CopyFrom(Component source, Func<Object, Object> remap) =>
            m_DistortionLevel = ((AudioDistortionFilter)source).m_DistortionLevel;
        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            m_DistortionLevel = body.Float("m_DistortionLevel", 0.5f);
            AudioFilterChain.CheckSerialized(this, body, "m_DistortionLevel");
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }

    /// <summary>
    /// The AudioMixer SFX Reverb on one AudioSource (tests/projects/audioreverb, 6000.0.71f1). A
    /// new component is <see cref="AudioReverbPreset.User"/> with the values the Editor gives it.
    /// Selecting another preset writes its values except Dry Level and Reflections Delay;
    /// selecting User keeps the current ones. The
    /// parameter setters store what they get (no clamping) and are ignored while a preset other
    /// than User is selected, as measured. The DSP clamps to the mixer effect's ranges; its
    /// response outside the documented ranges is unmeasured.
    /// </summary>
    [ClassId(164)]
    [RequireComponent(typeof(AudioBehaviour))]
    public sealed partial class AudioReverbFilter : Behaviour
    {
        // The AudioMixer SFX Reverb parameter order (crates/unbound-runtime/src/audio/reverb.rs).
        const int Dry = 0, Room = 1, RoomHF = 2, DecayTime = 3, DecayHFRatio = 4, Reflections = 5,
            ReflectionsDelay = 6, Reverb = 7, ReverbDelay = 8, Diffusion = 9, Density = 10, HFReference = 11,
            RoomLF = 12, LFReference = 13;
        static readonly string[] s_Fields = {
            "m_DryLevel", "m_Room", "m_RoomHF", "m_DecayTime", "m_DecayHFRatio", "m_ReflectionsLevel",
            "m_ReflectionsDelay", "m_ReverbLevel", "m_ReverbDelay", "m_Diffusion", "m_Density", "m_HFReference",
            "m_RoomLF", "m_LFReference",
        };
        static readonly float[] s_Defaults = { 0f, 0f, 0f, 1f, 0.5f, -10000f, 0f, 0f, 0.04f, 100f, 100f, 5000f, 0f, 250f };
        // Room, Room HF, Decay Time, Decay HF Ratio, Reflections, Reverb, Reverb Delay, Diffusion and
        // Density of each preset from Off to Psychotic, as the Editor reports them. A preset also
        // sets Room LF to 0 and the references to 5000 and 250 Hz; it keeps Dry Level and
        // Reflections Delay.
        static readonly float[,] s_Presets = {
            { -10000f, -10000f, 1f, 1f, -2602f, 200f, 0.011f, 0f, 0f },
            { -1000f, -100f, 1.49f, 0.83f, -2602f, 200f, 0.011f, 100f, 100f },
            { -1000f, -6000f, 0.17f, 0.1f, -1204f, 207f, 0.002f, 100f, 100f },
            { -1000f, -454f, 0.4f, 0.83f, -1646f, 53f, 0.003f, 100f, 100f },
            { -1000f, -1200f, 1.49f, 0.54f, -370f, 1030f, 0.011f, 100f, 60f },
            { -1000f, -6000f, 0.5f, 0.1f, -1376f, -1104f, 0.004f, 100f, 100f },
            { -1000f, -300f, 2.31f, 0.64f, -711f, 83f, 0.017f, 100f, 100f },
            { -1000f, -476f, 4.32f, 0.59f, -789f, -289f, 0.03f, 100f, 100f },
            { -1000f, -500f, 3.92f, 0.7f, -1230f, -2f, 0.029f, 100f, 100f },
            { -1000f, 0f, 2.91f, 1.3f, -602f, -302f, 0.022f, 100f, 100f },
            { -1000f, -698f, 7.24f, 0.33f, -1166f, 16f, 0.03f, 100f, 100f },
            { -1000f, -1000f, 10.05f, 0.23f, -602f, 198f, 0.03f, 100f, 100f },
            { -1000f, -4000f, 0.3f, 0.1f, -1831f, -1630f, 0.03f, 100f, 100f },
            { -1000f, -300f, 1.49f, 0.59f, -1219f, 441f, 0.011f, 100f, 100f },
            { -1000f, -237f, 2.7f, 0.79f, -1214f, 395f, 0.02f, 100f, 100f },
            { -1000f, -270f, 1.49f, 0.86f, -1204f, -4f, 0.011f, 100f, 100f },
            { -1000f, -3300f, 1.49f, 0.54f, -2560f, -229f, 0.088f, 79f, 100f },
            { -1000f, -800f, 1.49f, 0.67f, -2273f, -1691f, 0.011f, 50f, 100f },
            { -1000f, -2500f, 1.49f, 0.21f, -2780f, -1434f, 0.1f, 27f, 100f },
            { -1000f, -1000f, 1.49f, 0.83f, -10000f, 500f, 0.025f, 100f, 100f },
            { -1000f, -2000f, 1.49f, 0.5f, -2466f, -1926f, 0.1f, 21f, 100f },
            { -1000f, 0f, 1.65f, 1.5f, -1363f, -1153f, 0.012f, 100f, 100f },
            { -1000f, -1000f, 2.81f, 0.14f, 429f, 1023f, 0.021f, 80f, 60f },
            { -1000f, -4000f, 1.49f, 0.1f, -449f, 1700f, 0.011f, 100f, 100f },
            { -1000f, 0f, 8.39f, 1.39f, -115f, 985f, 0.03f, 100f, 100f },
            { -1000f, -400f, 17.23f, 0.56f, -1713f, -613f, 0.03f, 100f, 100f },
            { -1000f, -151f, 7.56f, 0.91f, -626f, 774f, 0.03f, 100f, 100f },
        };
        static readonly int[] s_PresetColumns = { Room, RoomHF, DecayTime, DecayHFRatio, Reflections, Reverb, ReverbDelay, Diffusion, Density };

        internal readonly float[] m_Values = (float[])s_Defaults.Clone();
        internal AudioReverbPreset m_ReverbPreset = AudioReverbPreset.User;
        bool m_ReportedInvalid;

        public AudioReverbPreset reverbPreset
        {
            get => m_ReverbPreset;
            set
            {
                if (value < AudioReverbPreset.Off || value > AudioReverbPreset.User)
                {
                    Debug.LogError("Unbound: AudioReverbFilter.reverbPreset " + (int)value + " is not a preset; '" + m_GameObject?.m_Name + "' keeps " + m_ReverbPreset, this);
                    return;
                }
                m_ReverbPreset = value;
                if (value == AudioReverbPreset.User) return;
                for (int c = 0; c < s_PresetColumns.Length; c++) m_Values[s_PresetColumns[c]] = s_Presets[(int)value, c];
                m_Values[RoomLF] = 0f;
                m_Values[HFReference] = 5000f;
                m_Values[LFReference] = 250f;
            }
        }

        float Get(int index) => m_Values[index];
        void Set(int index, float value)
        {
            if (m_ReverbPreset == AudioReverbPreset.User) m_Values[index] = value;
        }

        public float dryLevel { get => Get(Dry); set => Set(Dry, value); }
        public float room { get => Get(Room); set => Set(Room, value); }
        public float roomHF { get => Get(RoomHF); set => Set(RoomHF, value); }
        public float roomLF { get => Get(RoomLF); set => Set(RoomLF, value); }
        public float decayTime { get => Get(DecayTime); set => Set(DecayTime, value); }
        public float decayHFRatio { get => Get(DecayHFRatio); set => Set(DecayHFRatio, value); }
        public float reflectionsLevel { get => Get(Reflections); set => Set(Reflections, value); }
        public float reflectionsDelay { get => Get(ReflectionsDelay); set => Set(ReflectionsDelay, value); }
        public float reverbLevel { get => Get(Reverb); set => Set(Reverb, value); }
        public float reverbDelay { get => Get(ReverbDelay); set => Set(ReverbDelay, value); }
        public float diffusion { get => Get(Diffusion); set => Set(Diffusion, value); }
        public float density { get => Get(Density); set => Set(Density, value); }
        public float hfReference { get => Get(HFReference); set => Set(HFReference, value); }
        public float lfReference { get => Get(LFReference); set => Set(LFReference, value); }

        [global::System.@ObsoleteAttribute("AudioReverbFilter.lFReference is obsolete. Use lfReference instead (UnityUpgradable) -> lfReference", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)]
        public float lFReference { get => lfReference; set => lfReference = value; }

        internal unsafe bool Describe(out AudioFilterDescriptor d)
        {
            var local = new AudioFilterDescriptor { Kind = AudioFilterKind.Reverb };
            bool finite = true;
            for (int i = 0; i < m_Values.Length; i++)
            {
                local.Reverb[i] = m_Values[i];
                finite &= float.IsFinite(m_Values[i]);
            }
            d = local;
            return AudioFilterChain.Finite(this, ref m_ReportedInvalid, finite ? 0f : float.NaN, 0f);
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            var s = (AudioReverbFilter)source;
            Array.Copy(s.m_Values, m_Values, m_Values.Length);
            m_ReverbPreset = s.m_ReverbPreset;
        }

        /// <summary>The stored values, as the Editor writes them for every preset.</summary>
        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            for (int i = 0; i < m_Values.Length; i++) m_Values[i] = body.Float(s_Fields[i], s_Defaults[i]);
            var preset = (AudioReverbPreset)body.Int("m_ReverbPreset", (int)AudioReverbPreset.User);
            m_ReverbPreset = preset < AudioReverbPreset.Off || preset > AudioReverbPreset.User ? AudioReverbPreset.User : preset;
            if (preset != m_ReverbPreset)
                Debug.LogError("Unbound: AudioReverbFilter on '" + m_GameObject?.m_Name + "' has the unknown preset " + (int)preset + "; it runs with its stored values as User", this);
            var read = new string[s_Fields.Length + 1];
            s_Fields.CopyTo(read, 0);
            read[s_Fields.Length] = "m_ReverbPreset";
            AudioFilterChain.CheckSerialized(this, body, read);
        }

        bool m_TrackedFilter;
        internal override void OnAttached() { base.OnAttached(); AudioFilterChain.TrackAttached(ref m_TrackedFilter); }
        internal override void OnEngineDestroy() { AudioFilterChain.TrackDestroyed(ref m_TrackedFilter); base.OnEngineDestroy(); }
    }
}

namespace Unbound.Runtime
{
    /// <summary>Collects an AudioSource's filter components for its packet.</summary>
    internal static class AudioFilterChain
    {
        const string SpatialFilterLimit = " on a 3D AudioSource is not supported: the spatial component path has not been measured for this Unity release (tests/projects/audiodistortion spatial controls)";
        const string SpatialDistortionError = "AudioDistortionFilter" + SpatialFilterLimit;
        const string SpatialChorusError = "AudioChorusFilter" + SpatialFilterLimit;
        static readonly HashSet<string> s_Bookkeeping = new HashSet<string>
        {
            "m_ObjectHideFlags", "m_CorrespondingSourceObject", "m_PrefabInstance", "m_PrefabAsset", "m_GameObject",
            "serializedVersion", "m_EditorHideFlags", "m_EditorClassIdentifier", "m_Enabled",
        };
        static readonly HashSet<string> s_ReportedFields = new HashSet<string>();
        static readonly HashSet<int> s_ReportedListeners = new HashSet<int>();
        internal static int s_LiveFilterCount;

        internal static void TrackAttached(ref bool tracked)
        {
            if (!tracked) { tracked = true; s_LiveFilterCount++; }
        }

        internal static void TrackDestroyed(ref bool tracked)
        {
            if (tracked) { tracked = false; s_LiveFilterCount = Math.Max(0, s_LiveFilterCount - 1); }
        }

        internal static void UpdateActivationNoFilters(AudioSource source) => UpdateActivation(source, 0);

        // Unity 6000.0.71f1, tests/projects/audiodistortion live bypass controls: a changed list
        // of filter components and scripts reconnects the chain; the reconnection completes at
        // the next audio update and activates every component, overriding bypass changes made
        // before it. A bypassEffects change sets the components' activation from it. The first
        // such change after a clip starts playing also reconnects the chain: every component
        // restarts empty and the last unit in Inspector order stays active, processing silence
        // while the source is bypassed. Listener-bypass changes share that reconnection;
        // enable changes bypass only that unit and freeze its history. Membership changes
        // restart every surviving unit. See the live component_lifecycle session.
        static void UpdateActivation(AudioSource source, ulong identity)
        {
            bool change = source.m_ActivationPending;
            if (identity != source.m_FilterIdentity)
            {
                source.m_FilterIdentity = identity;
                if (Compat.AudioComponentActivationMeasured && source.m_HasAudioFrame)
                    source.m_ResetComponents = true;
                source.m_ReconnectionPending = true;
            }
            if (source.m_ReconnectionPending)
            {
                source.m_ComponentsInactive = false;
                source.m_LastComponentActive = false;
            }
            else if (change)
            {
                source.m_ComponentsInactive = source.m_BypassEffects;
                source.m_LastComponentActive = false;
                if (Compat.AudioComponentActivationMeasured && source.m_ReconnectOnChange && source.m_HasAudioFrame)
                {
                    source.m_ReconnectOnChange = false;
                    source.m_LastComponentActive = true;
                    source.m_ResetComponents = true;
                }
            }
            source.m_ActivationPending = false;
        }

        internal static NotSupportedException CustomCutoffCurve() =>
            new NotSupportedException("AudioLowPassFilter.customCutoffCurve is not supported by Unbound on this Unity release: the cutoff does not follow a distance curve");

        internal static bool IsFilterType(Type type) => type == typeof(AudioLowPassFilter)
            || type == typeof(AudioHighPassFilter) || type == typeof(AudioEchoFilter)
            || type == typeof(AudioReverbFilter) || type == typeof(AudioDistortionFilter)
            || type == typeof(AudioChorusFilter);

        static bool IsFilterComponent(Component c) => c != null && IsFilterType(c.GetType());

        internal static void ComponentAdded(GameObject owner, Component component)
        {
            // Attachment to an inactive GameObject (or a prefab asset) is unmeasured: it neither
            // reconnects listener units nor creates a script node, keeping the first-activation path.
            if (!owner.ActiveInHierarchyNoThrow) return;
            AudioSource source = null;
            AudioListener listener = null;
            var comps = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(owner.m_Components);
            for (int i = 0; i < comps.Length; i++)
            {
                var c = comps[i];
                if (c.m_Destroyed) continue;
                if (source == null && c is AudioSource s) source = s;
                else if (listener == null && c is AudioListener l) listener = l;
                if (source != null && listener != null) break;
            }
            if (source == null && listener == null) return;
            // Remember an attached script's node. Disabling it immediately afterwards
            // bypasses that existing node rather than undoing creation.
            // ComponentAdded runs before Lifecycle.OnComponentAdded activates the script, so
            // check the script's enabled flag directly (owner active state was checked above).
            if (AudioFilters.HasFilterScript(component) && ((MonoBehaviour)component).m_Enabled)
            {
                int id = component.GetInstanceID();
                if (source != null)
                {
                    (source.m_FilterScripts ??= new HashSet<int>()).Add(id);
                    if (source.m_HasAudioFrame) source.m_ResetComponents = true;
                }
                if (listener != null) (listener.m_FilterMembers ??= new HashSet<int>()).Add(id);
            }
            if (listener != null) AudioSystem.ListenerComponentAdded(listener);
        }

        static bool TrackMember(HashSet<int> previous, ref HashSet<int> next, Component component)
        {
            int id = component.GetInstanceID();
            (next ??= new HashSet<int>()).Add(id);
            return previous == null || !previous.Contains(id);
        }

        static bool ScriptIsRetained(Component component, HashSet<int> previous) =>
            ((MonoBehaviour)component).isActiveAndEnabled
            || (Compat.AudioComponentActivationMeasured && previous != null && previous.Contains(component.GetInstanceID()));

        static ulong AppendIdentity(ulong identity, Component component)
        {
            const ulong IdentityMultiplier = 1000003;
            return unchecked(identity * IdentityMultiplier + (ulong)(long)component.GetInstanceID());
        }

        /// <summary>Why a component's DSP does not run on the project's release: the kernels it
        /// shares with the mixer effects are measured on one release (Compat); null when it runs.</summary>
        static string Unmeasured(Component c)
        {
            bool measured = c is AudioChorusFilter ? Compat.ModulatedDelayMeasured
                : c is AudioDistortionFilter ? Compat.DistortionMeasured
                : true;
            return measured ? null : c.GetType().Name + " is measured only for " + Compat.MeasuredFamilies;
        }

        /// <summary>False (with one error per component) when a parameter is not a number.</summary>
        internal static bool Finite(Behaviour component, ref bool reported, float a, float b, float c = 0f, float d = 0f)
        {
            if (float.IsFinite(a) && float.IsFinite(b) && float.IsFinite(c) && float.IsFinite(d))
            {
                reported = false;
                return true;
            }
            if (!reported) Debug.LogError("Unbound: " + component.GetType().Name + " on '" + component.m_GameObject?.m_Name + "' has a parameter that is not finite; it is not applied", component);
            reported = true;
            return false;
        }

        /// <summary>Reports, once per type and field, serialized data the reader does not
        /// understand, so a scene's filter never runs on a silently assumed value.</summary>
        internal static void CheckSerialized(Behaviour component, YNode body, params string[] read)
        {
            if (body == null || body.Kind != YKind.Map) return;
            foreach (var key in body.Keys)
            {
                if (s_Bookkeeping.Contains(key) || Array.IndexOf(read, key) >= 0) continue;
                var name = component.GetType().Name + "." + key;
                lock (s_ReportedFields)
                    if (!s_ReportedFields.Add(name)) continue;
                Debug.LogError("Unbound: the serialized field '" + key + "' of " + component.GetType().Name + " is not read; '" + component.m_GameObject?.m_Name + "' may not sound as authored", component);
            }
        }

        /// <summary>A component's DSP values; <paramref name="source"/> is the AudioSource it
        /// filters (none on the AudioListener).</summary>
        static bool Describe(Component component, AudioSource source, out AudioFilterDescriptor descriptor)
        {
            if (component is AudioLowPassFilter lowPass) return lowPass.Describe(source, out descriptor);
            if (component is AudioHighPassFilter highPass) return highPass.Describe(out descriptor);
            if (component is AudioDistortionFilter distortion) return distortion.Describe(out descriptor);
            if (component is AudioChorusFilter chorus) return chorus.Describe(out descriptor);
            if (component is AudioReverbFilter reverb) return reverb.Describe(out descriptor);
            return ((AudioEchoFilter)component).Describe(out descriptor);
        }

        // Snapshot accepted descriptors before rebuilding the outgoing table. The lookup is
        // reused and remains linear when several units change enabled state in one update.
        static void Retain(ref Dictionary<ulong, AudioFilterDescriptor> retained, AudioFilterDescriptor[] table)
        {
            if (table == null) return;
            retained ??= new Dictionary<ulong, AudioFilterDescriptor>(table.Length);
            retained.Clear();
            foreach (var previous in table)
                if (previous.Id != 0) retained[previous.Id] = previous;
        }

        // Disabled edits are validated when the unit can actually process them.
        static bool DescribeRetained(Component component, AudioSource source, bool active, Dictionary<ulong, AudioFilterDescriptor> retained, out AudioFilterDescriptor descriptor)
        {
            if (active) return Describe(component, source, out descriptor);
            ulong id = unchecked((ulong)(long)component.GetInstanceID());
            if (retained != null && retained.TryGetValue(id, out descriptor)) return true;
            descriptor = default;
            return false;
        }

        /// <summary>
        /// Fills <paramref name="table"/> with the enabled filter components of the source's
        /// GameObject in component order, each placed above or below its OnAudioFilterRead scripts,
        /// and returns how many. Chains Unbound cannot place (a component between two scripts, one
        /// above a clipless generator script, more than <see cref="AudioFilterDescriptor.MaxPerSource"/>)
        /// fail loudly and send no components.
        /// </summary>
        internal static int Collect(AudioSource source, bool generator, ref AudioFilterDescriptor[] table)
        {
            var go = source.m_GameObject;
            if (go == null) return 0;
            Retain(ref source.m_FilterDescriptors, table);
            var previousScripts = source.m_FilterScripts;
            var nextScripts = source.m_NextFilterScripts;
            nextScripts?.Clear();
            int count = 0;
            bool scripts = false, below = false;
            bool spatial = !source.bypassEffects && source.UsesSpatialBlend;
            string error = null;
            ulong identity = 0;
            foreach (var c in go.m_Components)
            {
                if (AudioFilters.HasFilterScript(c))
                {
                    bool activeScript = ((MonoBehaviour)c).isActiveAndEnabled;
                    if (ScriptIsRetained(c, previousScripts))
                    {
                        TrackMember(previousScripts, ref nextScripts, c);
                        identity = AppendIdentity(identity, c);
                    }
                    if (!activeScript) continue;
                    if (below) error ??= "a filter component between two OnAudioFilterRead scripts is not supported";
                    scripts = true;
                    continue;
                }
                if (!IsFilterComponent(c)) continue;
                var behaviour = (Behaviour)c;
                if (behaviour.m_Destroyed) continue;
                identity = AppendIdentity(identity, c);
                bool active = behaviour.isActiveAndEnabled;
                if (!active && !Compat.AudioComponentActivationMeasured) continue;
                bool ok = DescribeRetained(c, source, active, source.m_FilterDescriptors, out var d);
                if (!ok) continue;
                if (Unmeasured(c) is string unmeasured) error ??= unmeasured;
                if (spatial && (c is AudioDistortionFilter || c is AudioChorusFilter))
                {
                    if (!Compat.AudioSpatialStereoMeasured)
                        error ??= c is AudioDistortionFilter ? SpatialDistortionError : SpatialChorusError;
                }
                d.Id = unchecked((ulong)(long)c.GetInstanceID());
                d.Stage = scripts ? AudioFilterStage.AfterScripts : AudioFilterStage.BeforeScripts;
                if (!active) d.Stage |= AudioFilterStage.Bypassed;
                if (scripts) below = true;
                else if (generator && active) error ??= "a filter component above the OnAudioFilterRead script that generates a clipless source is not supported";
                if (count == AudioFilterDescriptor.MaxPerSource)
                {
                    error ??= "more than " + AudioFilterDescriptor.MaxPerSource + " filter components on one source are not supported";
                    break;
                }
                if (table == null || table.Length == count) Array.Resize(ref table, Math.Max(4, count * 2));
                table[count++] = d;
            }
            if (table != null) Array.Clear(table, count, table.Length - count);
            source.m_FilterScripts = nextScripts;
            source.m_NextFilterScripts = previousScripts;
            UpdateActivation(source, identity);
            source.ReportFilterChain(error);
            return error == null ? count : 0;
        }

        /// <summary>The hearing listener's components in Inspector order on the final mix.
        /// Components and scripts retain Inspector order. A listener sharing a GameObject with
        /// a source still fails clearly until measured.</summary>
        internal static int CollectListener(AudioListener listener, bool scripts, ref AudioFilterDescriptor[] table, int scriptOffset = 0)
        {
            var go = listener.m_GameObject;
            if (go == null) return 0;
            Retain(ref listener.m_FilterDescriptors, table);
            int count = 0, precedingScripts = scriptOffset;
            string error = null;
            var previousMembers = listener.m_FilterMembers;
            var nextMembers = listener.m_NextFilterMembers;
            nextMembers?.Clear();
            bool addedMember = false;
            foreach (var c in go.m_Components)
            {
                if (AudioFilters.HasFilterScript(c))
                {
                    bool activeScript = ((MonoBehaviour)c).isActiveAndEnabled;
                    if (ScriptIsRetained(c, previousMembers))
                        addedMember |= TrackMember(previousMembers, ref nextMembers, c);
                    if (!activeScript) continue;
                    precedingScripts++;
                    continue;
                }
                if (!IsFilterComponent(c) || ((Behaviour)c).m_Destroyed) continue;
                addedMember |= TrackMember(previousMembers, ref nextMembers, c);
                bool active = ((Behaviour)c).isActiveAndEnabled;
                if (!active && !Compat.AudioComponentActivationMeasured) continue;
                if (!DescribeRetained(c, null, active, listener.m_FilterDescriptors, out var d)) continue;
                if (!Compat.AudioListenerChainMeasured && !(c is AudioReverbFilter))
                {
                    error ??= c.GetType().Name + " on the AudioListener '" + go.m_Name + "' is not supported; it is not applied";
                    continue;
                }
                if (scripts && !Compat.AudioListenerChainMeasured)
                {
                    error ??= "Filter components next to OnAudioFilterRead scripts on the AudioListener '" + go.m_Name + "' is not supported; listener filter components are not applied";
                    count = 0;
                    break;
                }
                if (go.GetComponent<AudioSource>() != null)
                {
                    error ??= "Filter components on the AudioListener '" + go.m_Name + "', which also has an AudioSource, is not supported on the listener; it runs only in that source's chain (while the source plays)";
                    count = 0;
                    break;
                }
                if (Unmeasured(c) is string unmeasured) { error ??= unmeasured; continue; }
                if (count == AudioFilterDescriptor.MaxPerSource)
                {
                    error ??= "more than " + AudioFilterDescriptor.MaxPerSource + " filter components on the AudioListener are not supported";
                    break;
                }
                d.Id = unchecked((ulong)(long)c.GetInstanceID());
                d.Stage = AudioFilterStage.Listener(precedingScripts);
                if (!active) d.Stage |= AudioFilterStage.Bypassed;
                if (table == null || table.Length == count) Array.Resize(ref table, Math.Max(4, count * 2));
                table[count++] = d;
            }
            if (Compat.AudioComponentActivationMeasured && listener.m_HasFilterFrame)
            {
                int command = listener.m_FilterLifetimeChanged ? AudioFilterStage.Recreated
                    : addedMember || listener.m_FilterConnectionChanged ? AudioFilterStage.Reconnected : 0;
                for (int i = 0; i < count; i++) table[i].Stage |= command;
            }
            listener.m_FilterMembers = nextMembers;
            listener.m_NextFilterMembers = previousMembers;
            listener.m_HasFilterFrame = true;
            listener.m_FilterLifetimeChanged = false;
            listener.m_FilterConnectionChanged = false;
            if (table != null) Array.Clear(table, count, table.Length - count);
            if (error != null && s_ReportedListeners.Add(listener.GetInstanceID()))
                Debug.LogError("Unbound: " + error, listener);
            return count;
        }

        internal static void ResetForTests()
        {
            lock (s_ReportedFields) s_ReportedFields.Clear();
            s_ReportedListeners.Clear();
        }
    }
}
