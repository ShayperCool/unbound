using System;
using System.Collections.Generic;
using System.Threading;
using Unbound.Runtime;
using UnityEngine.Audio;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public unsafe class AudioCallbackReentrancyTests : IDisposable
    {
        readonly AudioBackend m_PreviousBackend;
        readonly VirtualAudioBackend m_Backend;
        readonly List<Object> m_Objects = new List<Object>();

        public AudioCallbackReentrancyTests()
        {
            AudioSystem.EnsureRegistered();
            m_PreviousBackend = AudioBackend.Current;
            m_Backend = new VirtualAudioBackend();
            AudioBackend.Use(m_Backend);
            AudioSystem.ResetForTests();
        }

        public void Dispose()
        {
            MainThreadCheck.t_InAudioCallback = false;
            foreach (var obj in m_Objects)
                if (obj != null) Object.DestroyImmediate(obj);
            AudioSystem.ResetForTests();
            AudioBackend.Use(m_PreviousBackend);
        }

        static AudioMixer CreateMixerWithExposedParameter(string exposedName, float defaultValue, List<Object> track)
        {
            var mixer = new AudioMixer { m_Name = "ReentrancyMixer" };
            var master = new AudioMixerGroup { m_Name = "Master", m_Mixer = mixer, m_VolumeGuid = "vol-guid" };
            mixer.m_MasterGroup = master;
            mixer.m_Exposed[exposedName] = "vol-guid";
            mixer.m_Defaults["vol-guid"] = defaultValue;
            var snapshot = new AudioMixerSnapshot { m_Name = "Default" };
            snapshot.m_Values["vol-guid"] = defaultValue;
            mixer.m_Snapshots.Add(snapshot);
            mixer.m_StartSnapshot = snapshot;
            mixer.Build();
            track.Add(mixer);
            track.Add(master);
            track.Add(snapshot);
            return mixer;
        }

        sealed class ReentrantFilterScript : MonoBehaviour
        {
            internal AudioSource Source;
            internal AudioMixer Mixer;
            internal int Calls;
            internal float ObservedVolume;
            internal float ObservedPitch;
            internal float ObservedTimeBefore;
            internal float ObservedTimeAfter;
            internal bool ObservedPlaying;
            internal bool SetFloatOk;
            internal Exception Caught;

            void OnAudioFilterRead(float[] data, int channels)
            {
                try
                {
                    Calls++;
                    ObservedVolume = Source.volume;
                    ObservedPitch = Source.pitch;
                    ObservedPlaying = Source.isPlaying;
                    ObservedTimeBefore = Source.time;

                    Source.volume = 0.4f;
                    Source.pitch = 1.5f;
                    Source.time = 0.25f;
                    ObservedTimeAfter = Source.time;
                    SetFloatOk = Mixer.SetFloat("MasterVolume", -6f);

                    for (int i = 0; i < data.Length; i++)
                        data[i] += 0.125f;
                }
                catch (Exception e)
                {
                    Caught = e;
                }
            }
        }

        [Fact]
        public void OnAudioFilterReadReadsAndMutatesAudioSourceAndAudioMixerWithoutDeadlock()
        {
            var mixer = CreateMixerWithExposedParameter("MasterVolume", 0f, m_Objects);
            var clip = AudioClip.Create("tone", 48000, 1, 48000, stream: false);
            m_Objects.Add(clip);

            var go = new GameObject("filter-reentrant");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.clip = clip;
            source.outputAudioMixerGroup = mixer.m_MasterGroup;
            source.volume = 0.8f;
            source.pitch = 1.0f;
            var filter = go.AddComponent<ReentrantFilterScript>();
            filter.Source = source;
            filter.Mixer = mixer;

            source.Play();
            Assert.True(AudioFilters.Update(source.Handle, go));

            var samples = new float[] { 0.5f, -0.5f, 0.25f, -0.25f };
            delegate* unmanaged<int, ulong, float*, int, int, long, void> invoke = &AudioFilters.Invoke;
            fixed (float* ptr = samples)
            {
                invoke(AudioCallbackKind.SourceFilter, source.Handle, ptr, 2, 2, 0);
            }

            Assert.Null(filter.Caught);
            Assert.Equal(1, filter.Calls);
            Assert.Equal(0.8f, filter.ObservedVolume, 3);
            Assert.Equal(1.0f, filter.ObservedPitch, 3);
            Assert.True(filter.ObservedPlaying);
            Assert.InRange(filter.ObservedTimeBefore, 0f, 0.01f);
            Assert.Equal(0.25f, filter.ObservedTimeAfter, 3);
            Assert.True(filter.SetFloatOk);

            Assert.Equal(0.4f, source.volume, 3);
            Assert.Equal(1.5f, source.pitch, 3);
            Assert.Equal(0.25f, source.time, 3);
            Assert.True(source.isPlaying);
            Assert.True(mixer.GetFloat("MasterVolume", out float db));
            Assert.Equal(-6f, db, 3);
            Assert.Equal(new[] { 0.625f, -0.375f, 0.375f, -0.125f }, samples);
        }

        [Fact]
        public void PcmReaderCallbackReadsAndMutatesAudioSourceAndAudioMixerWithoutDeadlock()
        {
            var mixer = CreateMixerWithExposedParameter("MasterVolume", 0f, m_Objects);
            var go = new GameObject("pcm-reentrant");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.outputAudioMixerGroup = mixer.m_MasterGroup;
            source.volume = 0.9f;
            source.pitch = 1.0f;

            int pcmCalls = 0;
            int setPosCalls = 0;
            bool sawPlaying = false;
            float timeAfterSeek = -1f;
            bool setFloatOk = false;
            Exception caught = null;

            var clip = AudioClip.Create(
                "streamed",
                48000,
                1,
                48000,
                stream: true,
                pcmreadercallback: data =>
                {
                    try
                    {
                        pcmCalls++;
                        _ = source.volume;
                        _ = source.pitch;
                        sawPlaying = source.isPlaying;
                        _ = source.time;

                        source.volume = 0.35f;
                        source.pitch = 1.25f;
                        source.time = 0.5f;
                        timeAfterSeek = source.time;
                        setFloatOk = mixer.SetFloat("MasterVolume", -12f);

                        for (int i = 0; i < data.Length; i++)
                            data[i] = 0.25f;
                    }
                    catch (Exception e)
                    {
                        caught = e;
                    }
                },
                pcmsetpositioncallback: pos =>
                {
                    setPosCalls++;
                    _ = source.isPlaying;
                    _ = source.time;
                    _ = mixer.SetFloat("MasterVolume", -9f);
                });
            m_Objects.Add(clip);

            source.clip = clip;
            source.Play();

            var samples = new float[16];
            delegate* unmanaged<int, ulong, float*, int, int, long, void> invoke = &AudioFilters.Invoke;
            fixed (float* ptr = samples)
            {
                invoke(AudioCallbackKind.PcmSetPosition, clip.m_Handle, null, 0, 0, 128);
                invoke(AudioCallbackKind.PcmRead, clip.m_Handle, ptr, 16, 1, 0);
            }

            Assert.Null(caught);
            Assert.Equal(1, pcmCalls);
            Assert.True(setPosCalls >= 1);
            Assert.True(sawPlaying);
            Assert.Equal(0.5f, timeAfterSeek, 3);
            Assert.True(setFloatOk);

            Assert.Equal(0.35f, source.volume, 3);
            Assert.Equal(1.25f, source.pitch, 3);
            Assert.Equal(0.5f, source.time, 3);
            Assert.True(source.isPlaying);
            Assert.True(mixer.GetFloat("MasterVolume", out float db));
            Assert.Equal(-12f, db, 3);
            Assert.All(samples, s => Assert.Equal(0.25f, s));
        }

        [Fact]
        public void AudioSettingsResetStillRejectsCallsInsideAudioCallback()
        {
            MainThreadCheck.t_InAudioCallback = true;
            try
            {
                Assert.Throws<UnityException>(() => AudioSettings.Reset(AudioSettings.GetConfiguration()));
            }
            finally
            {
                MainThreadCheck.t_InAudioCallback = false;
            }
        }

        [Fact]
        public void AudioMixerSetFloatAndTickRemainThreadSafeUnderConcurrency()
        {
            var mixer = CreateMixerWithExposedParameter("MasterVolume", 0f, m_Objects);
            Exception failure = null;
            using var stop = new ManualResetEventSlim(false);
            var writer = new Thread(() =>
            {
                try
                {
                    for (int i = 0; i < 2000 && !stop.IsSet; i++)
                    {
                        mixer.SetFloat("MasterVolume", -(i % 40));
                        mixer.GetFloat("MasterVolume", out _);
                    }
                }
                catch (Exception e)
                {
                    failure = e;
                }
            });
            writer.Start();
            for (int i = 0; i < 500; i++)
            {
                mixer.Tick(0.016f, 0.016f);
                mixer.GetFloat("MasterVolume", out _);
            }
            stop.Set();
            writer.Join();
            Assert.Null(failure);
        }
    }
}
