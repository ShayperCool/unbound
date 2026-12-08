using System;
using Unbound.Runtime;
using UnityEditor.Audio;
using UnityEngine.Audio;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class AudioPerformanceTests : IDisposable
    {
        sealed class FilterReadProbe : MonoBehaviour
        {
            void OnAudioFilterRead(float[] data, int channels) { }
        }

        readonly VirtualAudioBackend m_Backend = new VirtualAudioBackend();

        public AudioPerformanceTests()
        {
            AudioSystem.ResetForTests();
            AudioBackend.Use(m_Backend);
        }

        public void Dispose()
        {
            AudioSystem.ResetForTests();
        }

        static (AudioMixer mixer, AudioMixerGroup master, AudioMixerGroup sfx, AudioMixerEffectController atten) CreateMixer()
        {
            var mixer = new AudioMixer { m_Name = "PerfMixer" };
            var master = new AudioMixerGroup { m_Name = "Master", m_Mixer = mixer, m_VolumeGuid = "vol_master" };
            var sfx = new AudioMixerGroup { m_Name = "SFX", m_Mixer = mixer, m_Parent = master, m_VolumeGuid = "vol_sfx" };
            var masterAtten = new AudioMixerEffectController("Attenuation") { m_EffectId = "fx_master_atten" };
            var sfxAtten = new AudioMixerEffectController("Attenuation") { m_EffectId = "fx_sfx_atten" };
            var lp = new AudioMixerEffectController("Lowpass") { m_EffectId = "fx_sfx_lp" };
            lp.m_ParameterGuids["Cutoff freq"] = "lp_cutoff";
            lp.m_Parameters.Add("lp_cutoff");

            master.m_Effects.Add(masterAtten);
            master.m_Children.Add(sfx);
            sfx.m_Effects.Add(sfxAtten);
            sfx.m_Effects.Add(lp);
            mixer.m_MasterGroup = master;
            mixer.m_Exposed["SfxVolume"] = "vol_sfx";
            mixer.m_Exposed["SfxCutoff"] = "lp_cutoff";

            var snap = new AudioMixerSnapshot { m_Name = "Default", m_Mixer = mixer };
            snap.m_Values["vol_master"] = 0f;
            snap.m_Values["vol_sfx"] = -3f;
            snap.m_Values["lp_cutoff"] = 5000f;
            mixer.m_Snapshots.Add(snap);
            mixer.m_StartSnapshot = snap;
            mixer.Build();
            AudioSystem.Add(mixer);
            return (mixer, master, sfx, sfxAtten);
        }

        [Fact]
        public void UpdateAudio_SteadyState_ZeroManagedAllocations_WithMixersSourcesAndFilters()
        {
            var (_, master, sfx, _) = CreateMixer();
            var listenerGo = new GameObject("Listener");
            listenerGo.AddComponent<AudioListener>();

            var clip = AudioClip.Create("Tone", 48000, 2, 48000, false);
            var sources = new AudioSource[100];
            for (int i = 0; i < sources.Length; i++)
            {
                var go = new GameObject("Src");
                go.transform.position = new Vector3(i * 1.5f, 0f, 0f);
                var src = go.AddComponent<AudioSource>();
                src.clip = clip;
                src.loop = true;
                src.spatialBlend = 1f;
                src.outputAudioMixerGroup = (i & 1) == 0 ? master : sfx;
                if (i < 4) go.AddComponent<FilterReadProbe>();
                src.Play();
                sources[i] = src;
            }

            Time.s_RealDeltaTime = 1.0 / 60.0;
            Time.s_FrameDeltaTime = 1.0 / 60.0;

            // Warm up initial registration, filter delegate caches, and group sync state.
            for (int i = 0; i < 3; i++)
            {
                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            }

            int groupUpdatesBefore = m_Backend.GroupUpdateCount;
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 50; i++)
            {
                AudioSystem.AdvanceClock();
                AudioSystem.Update();
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

            Assert.Equal(0L, allocated);
            Assert.Equal(groupUpdatesBefore, m_Backend.GroupUpdateCount);
        }

        [Fact]
        public void AudioMixerGroup_DirtyTracking_DetectsMutationsAndSkipsSteadyFrames()
        {
            var (mixer, master, sfx, sfxAtten) = CreateMixer();
            var listenerGo = new GameObject("Listener");
            listenerGo.AddComponent<AudioListener>();
            var srcGo = new GameObject("Source");
            var src = srcGo.AddComponent<AudioSource>();
            src.outputAudioMixerGroup = sfx;

            AudioSystem.Update();
            int afterInitial = m_Backend.GroupUpdateCount;

            // Steady frames skip redundant group updates.
            AudioSystem.Update();
            AudioSystem.Update();
            Assert.Equal(afterInitial, m_Backend.GroupUpdateCount);

            // SetFloat triggers update on next frame, then returns to steady.
            Assert.True(mixer.SetFloat("SfxVolume", -12f));
            AudioSystem.Update();
            int afterSetFloat = m_Backend.GroupUpdateCount;
            Assert.True(afterSetFloat > afterInitial);
            AudioSystem.Update();
            Assert.Equal(afterSetFloat, m_Backend.GroupUpdateCount);

            // Effect parameter change triggers update.
            Assert.True(mixer.SetFloat("SfxCutoff", 1200f));
            AudioSystem.Update();
            int afterCutoff = m_Backend.GroupUpdateCount;
            Assert.True(afterCutoff > afterSetFloat);

            // Direct mute / bypass mutations trigger update.
            sfx.m_Mute = true;
            AudioSystem.Update();
            int afterMute = m_Backend.GroupUpdateCount;
            Assert.True(afterMute > afterCutoff);

            sfxAtten.m_Bypass = true;
            AudioSystem.Update();
            int afterBypass = m_Backend.GroupUpdateCount;
            Assert.True(afterBypass > afterMute);

            // ClearFloat triggers update.
            Assert.True(mixer.ClearFloat("SfxVolume"));
            AudioSystem.Update();
            int afterClear = m_Backend.GroupUpdateCount;
            Assert.True(afterClear > afterBypass);

            // AudioSettings reset invalidates cached sync generation.
            AudioSystem.OnReset();
            AudioSystem.Update();
            Assert.True(m_Backend.GroupUpdateCount > afterClear);
        }
    }
}
