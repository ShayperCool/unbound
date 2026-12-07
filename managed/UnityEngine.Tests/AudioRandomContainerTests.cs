using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Unbound.Tests;
using UnityEngine;
using UnityEngine.Audio;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class AudioRandomContainerTests : IDisposable
    {
        readonly VirtualAudioBackend m_Backend;
        readonly double m_RealDelta = Time.s_RealDeltaTime;

        public AudioRandomContainerTests()
        {
            AudioSystem.ResetForTests();
            m_Backend = new VirtualAudioBackend();
            AudioBackend.Use(m_Backend);
        }

        public void Dispose()
        {
            Time.s_RealDeltaTime = m_RealDelta;
            AudioSystem.ResetForTests();
            AudioBackend.Use(null);
        }

        static void StepAudio(double seconds)
        {
            Time.s_RealDeltaTime = seconds;
            AudioSystem.AdvanceClock();
            AudioSystem.Update();
        }

        static AudioClip MakeToneClip(string name, float durationSec = 0.1f, int freq = 48000)
        {
            int samples = Math.Max(1, (int)Math.Round(durationSec * freq));
            var clip = AudioClip.Create(name, samples, 1, freq, false);
            var data = new float[samples];
            for (int i = 0; i < samples; i++) data[i] = 0.5f;
            clip.SetData(data, 0);
            return clip;
        }

        static AudioContainerElement MakeElement(AudioClip clip, float volumeDb = 0f, bool enabled = true)
        {
            return new AudioContainerElement
            {
                audioClip = clip,
                volume = volumeDb,
                enabled = enabled,
            };
        }

        sealed class WarningCapture : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Warnings = new List<string>();
            internal WarningCapture(ILogHandler inner) => m_Inner = inner;

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Warning)
                {
                    string msg = args == null || args.Length == 0 ? format
                        : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args);
                    lock (Warnings) Warnings.Add(msg);
                }
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }

        [Fact]
        public void ElementAndContainerDefaultsAndClampingMatchUnity6000()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var elem = new AudioContainerElement();
            Assert.Null(elem.audioClip);
            Assert.Equal(0f, elem.volume);
            Assert.True(elem.enabled);

            elem.volume = -120f;
            Assert.Equal(-80f, elem.volume);
            elem.volume = 12f;
            Assert.Equal(0f, elem.volume);

            var arc = new AudioRandomContainer();
            Assert.Equal(0f, arc.volume);
            Assert.Equal(Vector2.zero, arc.volumeRandomizationRange);
            Assert.False(arc.volumeRandomizationEnabled);
            Assert.Equal(0f, arc.pitch);
            Assert.Equal(Vector2.zero, arc.pitchRandomizationRange);
            Assert.False(arc.pitchRandomizationEnabled);
            Assert.Empty(arc.elements);
            Assert.Equal(AudioRandomContainerTriggerMode.Automatic, arc.triggerMode);
            Assert.Equal(AudioRandomContainerPlaybackMode.Sequential, arc.playbackMode);
            Assert.Equal(0, arc.avoidRepeatingLast);
            Assert.Equal(AudioRandomContainerAutomaticTriggerMode.Offset, arc.automaticTriggerMode);
            Assert.Equal(0f, arc.automaticTriggerTime);
            Assert.Equal(Vector2.zero, arc.automaticTriggerTimeRandomizationRange);
            Assert.False(arc.automaticTriggerTimeRandomizationEnabled);
            Assert.Equal(AudioRandomContainerLoopMode.Cycles, arc.loopMode);
            Assert.Equal(1, arc.loopCount);
            Assert.Equal(Vector2.zero, arc.loopCountRandomizationRange);
            Assert.False(arc.loopCountRandomizationEnabled);

            arc.volume = -200f; Assert.Equal(-80f, arc.volume);
            arc.volume = 5f; Assert.Equal(0f, arc.volume);
            arc.volumeRandomizationRange = new Vector2(-100f, 100f);
            Assert.Equal(new Vector2(-80f, 80f), arc.volumeRandomizationRange);
            arc.volumeRandomizationRange = new Vector2(5f, -5f);
            Assert.Equal(Vector2.zero, arc.volumeRandomizationRange);

            arc.pitch = -2400f; Assert.Equal(-1200f, arc.pitch);
            arc.pitch = 2400f; Assert.Equal(1200f, arc.pitch);
            arc.pitchRandomizationRange = new Vector2(-3000f, 3000f);
            Assert.Equal(new Vector2(-1200f, 1200f), arc.pitchRandomizationRange);

            arc.automaticTriggerTime = -5f; Assert.Equal(0f, arc.automaticTriggerTime);
            arc.automaticTriggerTime = 999f; Assert.Equal(120f, arc.automaticTriggerTime);
            arc.automaticTriggerTimeRandomizationRange = new Vector2(-100f, 100f);
            Assert.Equal(new Vector2(-60f, 60f), arc.automaticTriggerTimeRandomizationRange);

            arc.loopCount = 0; Assert.Equal(1, arc.loopCount);
            arc.loopCount = 50000; Assert.Equal(10000, arc.loopCount);
            arc.loopCountRandomizationRange = new Vector2(-20f, 20f);
            Assert.Equal(new Vector2(-10f, 10f), arc.loopCountRandomizationRange);

            var c1 = MakeToneClip("C1");
            var c2 = MakeToneClip("C2");
            arc.elements = new[] { MakeElement(c1), MakeElement(c2, enabled: false), MakeElement(c2) };
            Assert.Equal(2, arc.GetNumValidElements());
            arc.avoidRepeatingLast = 10;
            Assert.Equal(1, arc.avoidRepeatingLast);
            arc.avoidRepeatingLast = -3;
            Assert.Equal(0, arc.avoidRepeatingLast);
        }

        [Fact]
        public void YamlAssetDeserializationAndCloningPreserveAllFields()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            const string yaml = @"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1307931743 &11400000
AudioRandomContainer:
  m_ObjectHideFlags: 0
  m_Name: Footsteps
  m_Volume: -6
  m_Pitch: 200
  m_AutomaticTriggerTime: 0.25
  m_LoopCount: 3
  m_VolumeRandomizationRange: {x: -3, y: 2}
  m_PitchRandomizationRange: {x: -100, y: 150}
  m_AutomaticTriggerTimeRandomizationRange: {x: -0.05, y: 0.1}
  m_LoopCountRandomizationRange: {x: -1, y: 2}
  m_Elements:
  - {fileID: 20000001}
  - {fileID: 20000002}
  m_AvoidRepeatingLast: 5
  m_PlaybackMode: 2
  m_TriggerMode: 0
  m_AutomaticTriggerMode: 0
  m_LoopMode: 1
  m_VolumeRandomizationEnabled: 1
  m_PitchRandomizationEnabled: 1
  m_AutomaticTriggerTimeRandomizationEnabled: 1
  m_LoopCountRandomizationEnabled: 1
--- !u!1233149941 &20000001
AudioContainerElement:
  m_ObjectHideFlags: 0
  m_Name: Step0
  m_AudioClip: {fileID: 0}
  m_Volume: -12
  m_Enabled: 1
--- !u!1233149941 &20000002
AudioContainerElement:
  m_ObjectHideFlags: 0
  m_Name: Step1
  m_AudioClip: {fileID: 0}
  m_Volume: -3
  m_Enabled: 0
";
            var file = ObjectGraphBuilder.Build(UnityYaml.Parse(yaml), "Assets/Footsteps.asset", null, ObjectGraphBuilder.Kind.Asset, null);
            var arc = Assert.IsType<AudioRandomContainer>(file.Objects[11400000]);
            Assert.Equal("Footsteps", arc.name);
            Assert.Equal(-6f, arc.volume);
            Assert.Equal(200f, arc.pitch);
            Assert.Equal(0.25f, arc.automaticTriggerTime);
            Assert.Equal(3, arc.loopCount);
            Assert.Equal(new Vector2(-3f, 2f), arc.volumeRandomizationRange);
            Assert.Equal(new Vector2(-100f, 150f), arc.pitchRandomizationRange);
            Assert.Equal(new Vector2(-0.05f, 0.1f), arc.automaticTriggerTimeRandomizationRange);
            Assert.Equal(new Vector2(-1f, 2f), arc.loopCountRandomizationRange);
            Assert.Equal(AudioRandomContainerPlaybackMode.Random, arc.playbackMode);
            Assert.Equal(AudioRandomContainerTriggerMode.Manual, arc.triggerMode);
            Assert.Equal(AudioRandomContainerAutomaticTriggerMode.Pulse, arc.automaticTriggerMode);
            Assert.Equal(AudioRandomContainerLoopMode.Clips, arc.loopMode);
            Assert.True(arc.volumeRandomizationEnabled);
            Assert.True(arc.pitchRandomizationEnabled);
            Assert.True(arc.automaticTriggerTimeRandomizationEnabled);
            Assert.True(arc.loopCountRandomizationEnabled);
            Assert.Equal(2, arc.elements.Length);
            Assert.Equal(-12f, arc.elements[0].volume);
            Assert.True(arc.elements[0].enabled);
            Assert.Equal(-3f, arc.elements[1].volume);
            Assert.False(arc.elements[1].enabled);
            // Preserved from YAML during asset load (sub-assets may deserialize after the container);
            // runtime selection clamps to validCount - 1.
            Assert.Equal(5, arc.avoidRepeatingLast);

            var copy = Assert.IsType<AudioRandomContainer>(Object.Instantiate(arc));
            Assert.Equal(arc.volume, copy.volume);
            Assert.Equal(arc.pitch, copy.pitch);
            Assert.Equal(2, copy.elements.Length);
            Assert.Same(arc.elements[0], copy.elements[0]);

            var elemCopy = Assert.IsType<AudioContainerElement>(Object.Instantiate(arc.elements[0]));
            Assert.Equal(-12f, elemCopy.volume);
            Assert.True(elemCopy.enabled);
        }

        [Fact]
        public void AudioSourceResourceInteractionPitchSanitizationAndClipOnlyWarnings()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var logger = Debug.unityLogger;
            var prevHandler = logger.logHandler;
            var capture = new WarningCapture(prevHandler);
            logger.logHandler = capture;
            try
            {
                var clip = MakeToneClip("Tone");
                var arc = new AudioRandomContainer
                {
                    triggerMode = AudioRandomContainerTriggerMode.Manual,
                    elements = new[] { MakeElement(clip) },
                };
                var go = new GameObject("Src");
                var src = go.AddComponent<AudioSource>();
                src.playOnAwake = false;

                // Control: clip mode allows negative pitch and clip-only APIs with no warnings.
                src.resource = clip;
                Assert.Same(clip, src.resource);
                Assert.Same(clip, src.clip);
                src.pitch = -1.5f;
                Assert.Equal(-1.5f, src.pitch);
                src.Play();
                _ = src.time;
                src.time = 0.01f;
                _ = src.timeSamples;
                src.timeSamples = 10;
                src.SetScheduledStartTime(1.0);
                src.SetScheduledEndTime(2.0);
                Assert.Empty(capture.Warnings);

                // Assigning container stops clip, hides clip as null, and sanitizes negative pitch.
                src.resource = arc;
                Assert.False(src.isPlaying);
                Assert.Null(src.clip);
                Assert.Same(arc, src.resource);
                Assert.Equal(1.5f, src.pitch);
                Assert.Contains(capture.Warnings, w => w.Contains("automatically changed the pitch value"));
                capture.Warnings.Clear();

                // Clip-only APIs warn and return 0 on a container.
                Assert.Equal(0f, src.time);
                src.time = 0.02f;
                Assert.Equal(0, src.timeSamples);
                src.timeSamples = 20;
                src.SetScheduledStartTime(1.0);
                src.SetScheduledEndTime(2.0);
                Assert.Equal(6, capture.Warnings.Count);
                Assert.Contains(capture.Warnings, w => w.Contains("Attempting to get `time`"));
                Assert.Contains(capture.Warnings, w => w.Contains("Attempting to set `time`"));
                Assert.Contains(capture.Warnings, w => w.Contains("Attempting to get `timeSamples`"));
                Assert.Contains(capture.Warnings, w => w.Contains("Attempting to set `timeSamples`"));
                Assert.Contains(capture.Warnings, w => w.Contains("Calling `SetScheduledStartTime`"));
                Assert.Contains(capture.Warnings, w => w.Contains("Calling `SetScheduledEndTime`"));
                capture.Warnings.Clear();

                // Zero pitch sanitized on Play.
                src.pitch = 0f;
                src.Play();
                Assert.Equal(0.0001f, src.pitch);
                Assert.Contains(capture.Warnings, w => w.Contains("automatically changed the pitch value"));

                // Lifecycle: Play -> Pause -> UnPause -> Stop.
                Assert.True(src.isPlaying);
                StepAudio(0.02);
                src.Pause();
                Assert.False(src.isPlaying);
                src.UnPause();
                Assert.True(src.isPlaying);
                src.Stop();
                Assert.False(src.isPlaying);

                // PlayOneShot keeps container resource and does not report container isPlaying.
                src.PlayOneShot(clip, 0.5f);
                Assert.Same(arc, src.resource);
                Assert.Null(src.clip);
                Assert.False(src.isPlaying);
                src.Stop();

                // Assigning clip stops container and restores clip.
                src.Play();
                src.clip = clip;
                Assert.False(src.isPlaying);
                Assert.Same(clip, src.resource);
                Assert.Same(clip, src.clip);
            }
            finally
            {
                logger.logHandler = prevHandler;
            }
        }

        [Fact]
        public void SequentialRandomAvoidAndShuffleSelectionRespectRules()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var c0 = MakeToneClip("C0", 0.05f);
            var c1 = MakeToneClip("C1", 0.05f);
            var c2 = MakeToneClip("C2", 0.05f);

            var go = new GameObject("PlaybackTest");
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;

            // Sequential skips disabled and null elements.
            var seq = new AudioRandomContainer
            {
                playbackMode = AudioRandomContainerPlaybackMode.Sequential,
                triggerMode = AudioRandomContainerTriggerMode.Manual,
                elements = new[]
                {
                    MakeElement(c0, 0f, true),
                    MakeElement(c1, 0f, false),
                    MakeElement(null, 0f, true),
                    MakeElement(c2, -6f, true),
                },
            };
            src.resource = seq;
            var seqClips = new List<AudioClip>();
            for (int i = 0; i < 4; i++)
            {
                src.Play();
                StepAudio(0.02);
                var active = src.containerActivePlayables;
                Assert.NotEmpty(active);
                seqClips.Add(active[active.Length - 1].settings.element.audioClip);
                StepAudio(0.1);
            }
            Assert.Equal(new[] { c0, c2, c0, c2 }, seqClips);

            // Random with avoidRepeatingLast=2 on 3 clips never repeats within 2 triggers.
            var rand = new AudioRandomContainer
            {
                playbackMode = AudioRandomContainerPlaybackMode.Random,
                triggerMode = AudioRandomContainerTriggerMode.Manual,
                elements = new[] { MakeElement(c0), MakeElement(c1), MakeElement(c2) },
                avoidRepeatingLast = 2,
            };
            src.resource = rand;
            var history = new List<AudioClip>();
            for (int i = 0; i < 30; i++)
            {
                src.Play();
                StepAudio(0.02);
                var active = src.containerActivePlayables;
                Assert.NotEmpty(active);
                var picked = active[active.Length - 1].settings.element.audioClip;
                if (history.Count >= 1) Assert.NotSame(history[history.Count - 1], picked);
                if (history.Count >= 2) Assert.NotSame(history[history.Count - 2], picked);
                history.Add(picked);
                StepAudio(0.1);
            }

            // Shuffle with Cycles=1 visits all 3 clips in each cycle and stops cleanly.
            var shuffle = new AudioRandomContainer
            {
                playbackMode = AudioRandomContainerPlaybackMode.Shuffle,
                triggerMode = AudioRandomContainerTriggerMode.Automatic,
                automaticTriggerMode = AudioRandomContainerAutomaticTriggerMode.Offset,
                automaticTriggerTime = 0f,
                loopMode = AudioRandomContainerLoopMode.Cycles,
                loopCount = 1,
                elements = new[] { MakeElement(c0), MakeElement(c1), MakeElement(c2) },
            };
            src.resource = shuffle;
            src.Play();
            var seen = new HashSet<AudioClip>();
            for (int step = 0; step < 30; step++)
            {
                StepAudio(0.02);
                foreach (var p in src.containerActivePlayables)
                    if (p.settings.element?.audioClip != null) seen.Add(p.settings.element.audioClip);
            }
            Assert.Equal(3, seen.Count);
            Assert.False(src.isPlaying);
        }

        [Fact]
        public void AutomaticOffsetClipsSchedulesBothVoicesAndReusesHandleCleanly()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var c0 = MakeToneClip("ToneA", 0.12f);
            var c1 = MakeToneClip("ToneC", 0.12f);

            var go = new GameObject("AutoOffsetTest");
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;

            var arc = new AudioRandomContainer
            {
                volume = -6.0206f,
                pitch = 1200f,
                automaticTriggerTime = 0.05f,
                loopCount = 2,
                playbackMode = AudioRandomContainerPlaybackMode.Sequential,
                triggerMode = AudioRandomContainerTriggerMode.Automatic,
                automaticTriggerMode = AudioRandomContainerAutomaticTriggerMode.Offset,
                loopMode = AudioRandomContainerLoopMode.Clips,
                elements = new[] { MakeElement(c0), MakeElement(c1) },
            };

            src.resource = arc;
            src.Play();
            StepAudio(0.0);
            var active1 = src.containerActivePlayables;
            Assert.Single(active1);
            Assert.Same(c0, active1[0].settings.element.audioClip);

            // Advance past first clip (0.06s at 2x pitch) into the 0.05s offset gap:
            // clip 2 is scheduled in lookahead on the recycled voice handle.
            StepAudio(0.08);
            Assert.True(src.isPlaying);
            var active2 = src.containerActivePlayables;
            Assert.Single(active2);
            Assert.Same(c1, active2[0].settings.element.audioClip);

            // Advance past clip 2 start (0.11s) into clip 2 playback (0.11s..0.17s):
            // clip 2 must still be playing (not terminated immediately by stale pending position).
            StepAudio(0.05);
            Assert.True(src.isPlaying);
            var active2Mid = src.containerActivePlayables;
            Assert.Single(active2Mid);
            Assert.Same(c1, active2Mid[0].settings.element.audioClip);

            // Advance past clip 2 completion: container stops cleanly.
            StepAudio(0.10);
            Assert.False(src.isPlaying);
            Assert.Empty(src.containerActivePlayables);
        }

        [Fact]
        public void InfiniteZeroIntervalPulseStopsWhenSourceLoopEnabled()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            new GameObject("Listener").AddComponent<AudioListener>();
            var clip = MakeToneClip("PulseClip", 0.08f);
            var go = new GameObject("PulseGuardTest");
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;

            var arc = new AudioRandomContainer
            {
                triggerMode = AudioRandomContainerTriggerMode.Automatic,
                automaticTriggerMode = AudioRandomContainerAutomaticTriggerMode.Pulse,
                automaticTriggerTime = 0f,
                loopMode = AudioRandomContainerLoopMode.Clips,
                loopCount = 1,
                elements = new[] { MakeElement(clip) },
            };

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new WarningCapture(prev);
            logger.logHandler = capture;
            try
            {
                src.resource = arc;
                src.loop = false;
                src.Play();
                StepAudio(0.02);
                Assert.True(src.isPlaying);
                Assert.Empty(capture.Warnings);
                src.Stop();

                src.loop = true;
                src.Play();
                StepAudio(0.02);
                Assert.False(src.isPlaying);
                Assert.Contains(capture.Warnings, w => w.Contains("Triggering an infinite amount of samples at the same time"));

                // Runtime-mutated Infinite+Pulse container with automaticTriggerTime == 0 also stops when loop == false.
                capture.Warnings.Clear();
                src.loop = false;
                arc.loopMode = AudioRandomContainerLoopMode.Infinite;
                arc.automaticTriggerTime = 0f;
                src.Play();
                StepAudio(0.02);
                Assert.False(src.isPlaying);
                Assert.Contains(capture.Warnings, w => w.Contains("Triggering an infinite amount of samples at the same time"));
            }
            finally
            {
                logger.logHandler = prev;
            }
        }

        [Fact]
        public void FreshContainerSourcePlayOneShotDoesNotReportIsPlaying()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            new GameObject("Listener").AddComponent<AudioListener>();
            var clip = MakeToneClip("ShotClip", 0.1f);
            var arc = new AudioRandomContainer
            {
                triggerMode = AudioRandomContainerTriggerMode.Manual,
                elements = new[] { MakeElement(clip) },
            };

            var go = new GameObject("FreshContainerSrc");
            go.SetActive(false);
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;
            src.resource = arc;
            go.SetActive(true);

            // Before Play() has ever been called (runtime still lazy/null), PlayOneShot must not make isPlaying true.
            src.PlayOneShot(clip, 0.5f);
            Assert.Same(arc, src.resource);
            Assert.Null(src.clip);
            Assert.False(src.isPlaying);
        }

        [Fact]
        public void PausedManualContainerResumesOnPlayAndIgnoresSkip()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            new GameObject("Listener").AddComponent<AudioListener>();
            var c0 = MakeToneClip("ManualA", 0.08f);
            var c1 = MakeToneClip("ManualB", 0.08f);
            var arc = new AudioRandomContainer
            {
                playbackMode = AudioRandomContainerPlaybackMode.Sequential,
                triggerMode = AudioRandomContainerTriggerMode.Manual,
                elements = new[] { MakeElement(c0), MakeElement(c1) },
            };

            var go = new GameObject("PausedManualSrc");
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;
            src.resource = arc;

            src.Play();
            StepAudio(0.02);
            Assert.True(src.isPlaying);
            src.Pause();
            Assert.False(src.isPlaying);

            // Skip while paused must not start audible playback.
            int countBeforeSkip = src.containerActivePlayables.Length;
            src.SkipToNextElementIfHasContainer();
            Assert.False(src.isPlaying);
            Assert.Equal(countBeforeSkip, src.containerActivePlayables.Length);

            // Calling Play() on a paused Manual container resumes the paused voice rather than orphaning it.
            src.Play();
            Assert.True(src.isPlaying);
            StepAudio(0.02);
            StepAudio(0.20);
            Assert.False(src.isPlaying);
            Assert.Empty(src.containerActivePlayables);
        }

        [Fact]
        public void NonFiniteInputsAreSanitizedAndNeverSpawnUnboundedVoices()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            new GameObject("Listener").AddComponent<AudioListener>();
            var clip = MakeToneClip("FiniteClip", 0.08f);

            var elem = MakeElement(clip);
            elem.volume = float.NaN;
            Assert.True(float.IsFinite(elem.volume));
            Assert.Equal(0f, elem.volume);
            elem.volume = float.NegativeInfinity;
            Assert.Equal(AudioContainerElement.MinVolumeDb, elem.volume);
            elem.volume = float.PositiveInfinity;
            Assert.Equal(AudioContainerElement.MaxVolumeDb, elem.volume);

            var arc = new AudioRandomContainer
            {
                elements = new[] { elem },
                volume = float.NaN,
                pitch = float.NaN,
                automaticTriggerTime = float.NaN,
                volumeRandomizationRange = new Vector2(float.NaN, float.PositiveInfinity),
                pitchRandomizationRange = new Vector2(float.NegativeInfinity, float.NaN),
                automaticTriggerTimeRandomizationRange = new Vector2(float.NaN, float.NaN),
                loopCountRandomizationRange = new Vector2(float.NaN, float.PositiveInfinity),
                triggerMode = AudioRandomContainerTriggerMode.Automatic,
                automaticTriggerMode = AudioRandomContainerAutomaticTriggerMode.Offset,
                loopMode = AudioRandomContainerLoopMode.Clips,
                loopCount = 1,
            };

            Assert.Equal(0f, arc.volume);
            Assert.Equal(0f, arc.pitch);
            Assert.Equal(0f, arc.automaticTriggerTime);
            Assert.Equal(new Vector2(0f, AudioRandomContainer.MaxVolumeRangeDb), arc.volumeRandomizationRange);
            Assert.Equal(new Vector2(AudioRandomContainer.MinPitchCents, 0f), arc.pitchRandomizationRange);
            Assert.Equal(Vector2.zero, arc.automaticTriggerTimeRandomizationRange);
            Assert.Equal(new Vector2(0f, AudioRandomContainer.MaxLoopCountRange), arc.loopCountRandomizationRange);

            var go = new GameObject("NonFiniteSrc");
            var src = go.AddComponent<AudioSource>();
            src.playOnAwake = false;
            // Public setter rejects NaN/Infinity (keeps 1f); internal non-finite m_Pitch is sanitized on resource assign / Play.
            src.pitch = float.NaN;
            Assert.Equal(1f, src.pitch);
            src.m_Pitch = float.NaN;
            src.resource = arc;
            Assert.Equal(AudioRandomContainerRuntime.MinSanitizedSourcePitch, src.pitch);

            src.m_Pitch = float.PositiveInfinity;
            src.PlayDelayed(float.NaN);
            Assert.Equal(AudioRandomContainerRuntime.MaxLinearPitch, src.pitch);
            StepAudio(0.02);
            Assert.Single(src.containerActivePlayables);
            src.Stop();

            src.PlayScheduled(double.NaN);
            StepAudio(0.02);
            Assert.Single(src.containerActivePlayables);
            src.Stop();
        }

        [Fact]
        public void UnmeasuredReleaseReportsContainerUnsupported()
        {
            using var pin = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.AudioRandomContainerMeasured);
            Assert.Equal(ClassReading.Unsupported, ClassCoverage.Classify(1307931743, _ => true).Reading);
            Assert.Equal(ClassReading.Unsupported, ClassCoverage.Classify(1233149941, _ => true).Reading);

            var logger = Debug.unityLogger;
            var prev = logger.logHandler;
            var capture = new WarningCapture(prev);
            logger.logHandler = capture;
            try
            {
                var go = new GameObject("UnmeasuredSrc");
                var src = go.AddComponent<AudioSource>();
                src.playOnAwake = false;
                var arc = new AudioRandomContainer();
                src.resource = arc;
                Assert.Null(src.resource);
                Assert.Contains(capture.Warnings, w => w.Contains("AudioSource.resource") && w.Contains("not supported"));
            }
            finally
            {
                logger.logHandler = prev;
            }
        }
    }
}
