using System;
using System.Collections.Generic;
using Unbound.Runtime;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class AudioStreamBufferTests : IDisposable
    {
        readonly string m_Release = ProjectInfo.UnityVersion;
        readonly VirtualAudioBackend m_Backend = new VirtualAudioBackend();
        readonly List<Object> m_Objects = new List<Object>();
        public AudioStreamBufferTests()
        {
            ProjectInfo.UnityVersion = "6000.0.71f1";
            AudioSystem.ResetForTests(); AudioBackend.Use(m_Backend);
        }
        public void Dispose()
        {
            foreach (var obj in m_Objects) Object.DestroyImmediate(obj, true);
            AudioSystem.ResetForTests(); ProjectInfo.UnityVersion = m_Release;
        }
        AudioClip Clip(
            bool preload = true,
            bool stream = true,
            int frames = 24000,
            int channels = 1,
            int frequency = 48000,
            AudioClipLoadType? loadType = null,
            AudioCompressionFormat format = AudioCompressionFormat.PCM)
        {
            string key = "buffer-" + m_Objects.Count;
            var lt = loadType ?? (stream ? AudioClipLoadType.Streaming : AudioClipLoadType.DecompressOnLoad);
            m_Backend.Assets[key] = (new AudioClipInfo { Frames = frames, Channels = channels, Frequency = frequency,
                LoadType = (int)lt,
                Preload = preload ? 1 : 0,
                CompressionFormat = (int)format }, new float[frames * channels]);
            var clip = AudioClip.FromImport(key, key); m_Objects.Add(clip); return clip;
        }
        AudioSource Source(AudioClip clip)
        {
            var go = new GameObject("buffer source"); m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>(); source.playOnAwake = false; source.clip = clip; return source;
        }
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void ExplicitLoadAndIdleStopKeepBufferButPlayingStopReleasesIt(bool preload)
        {
            var clip = Clip(preload); var source = Source(clip);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
            Assert.True(clip.LoadAudioData()); source.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            source.Play(); Assert.True(source.isPlaying); source.Stop();
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
            Assert.False(clip.GetData(new float[1], 0));
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
        }
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void LatestStartedSourceOwnsBufferRegardlessOfOtherPlayingSources(bool reverse)
        {
            var clip = Clip(); var first = Source(clip); var last = Source(clip);
            first.Play(); last.Play(); (reverse ? last : first).Stop();
            Assert.Equal(reverse ? AudioDataLoadState.Unloaded : AudioDataLoadState.Loaded, clip.loadState);
            (reverse ? first : last).Stop();
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
        }
        [Fact]
        public void OneShotsReplacementDisableAndDestructionReleaseOnlyOwnedBuffers()
        {
            var a = Clip(); var b = Clip(); var pcm = Clip(stream: false); var source = Source(a);
            source.Play(); source.PlayOneShot(b); source.clip = pcm;
            Assert.Equal(AudioDataLoadState.Unloaded, a.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, b.loadState);
            source.enabled = false;
            Assert.Equal(AudioDataLoadState.Unloaded, b.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, pcm.loadState);
            source.enabled = true; source.clip = a; source.Play();
            Object.DestroyImmediate(source.gameObject);
            Assert.Equal(AudioDataLoadState.Unloaded, a.loadState);
        }
        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void MainClipReplacementKeepsTheLatestOneShotBufferOnTheSameSource(bool mainLast)
        {
            var clip = Clip(); var source = Source(clip);
            if (mainLast) { source.PlayOneShot(clip); source.Play(); }
            else { source.Play(); source.PlayOneShot(clip); }
            source.clip = null;
            Assert.Equal(mainLast ? AudioDataLoadState.Unloaded : AudioDataLoadState.Loaded, clip.loadState);
            source.Stop(); Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
        }
        [Fact]
        public void UnmeasuredReleaseRetainsPriorStreamingLoadAndStopBehavior()
        {
            ProjectInfo.UnityVersion = "6000.3.0f1";
            var clip = Clip(); Assert.True(clip.LoadAudioData());
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
            var source = Source(clip); source.Play(); source.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);

            // Short Streaming PCM still reports streamed in unmeasured families; 4ch CIM stays Loaded.
            var shortPcm = Clip(frames: 11265, channels: 1, format: AudioCompressionFormat.PCM);
            Assert.False(shortPcm.GetData(new float[1], 0));
            var cim4 = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.Vorbis);
            var sCim = Source(cim4); sCim.Play(); sCim.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, cim4.loadState);

            // Completion resets seek position to zero and negative pitch is accepted without rejection.
            var vorbis = Clip(frames: 36000, channels: 2, format: AudioCompressionFormat.Vorbis);
            var sv = Source(vorbis);
            sv.pitch = -1f;
            Assert.Equal(-1f, sv.pitch);
            sv.pitch = 1f;
            sv.timeSamples = 31904;
            Assert.True(sv.time > 0f);
            sv.Play();
            m_Backend.AdvanceClock(0.2);
            Assert.False(sv.isPlaying);
            Assert.Equal(0, sv.timeSamples);

            // Replacing an idle clip preserves unclamped pending seek and batched advance in unmeasured families.
            var longer = Clip(frames: 4096, channels: 2, stream: false);
            var shorter = Clip(frames: 1000, channels: 2, stream: false);
            var sSeek = Source(longer);
            sSeek.timeSamples = 3000;
            sSeek.clip = shorter;
            sSeek.pitch = -1f;
            sSeek.Play();
            Assert.Equal(3000, sSeek.timeSamples);
            m_Backend.AdvanceClock(2048.0 / 48000.0);
            Assert.True(sSeek.isPlaying);
            Assert.Equal(952, sSeek.timeSamples);
        }
        [Fact]
        public void RejectedDisabledPlayDoesNotStealBufferAndResetDetachesAllOwners()
        {
            var clip = Clip(); var first = Source(clip); var rejected = Source(clip);
            first.Play(); rejected.enabled = false; rejected.Play(); rejected.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            Assert.Same(first, clip.m_StreamBufferOwner);
            Assert.True(AudioSettings.Reset(AudioSettings.GetConfiguration()));
            Assert.Null(first.m_StreamBuffers); Assert.Null(clip.m_StreamBufferOwner);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
        }
        [Theory]
        [InlineData(true, 0)]
        [InlineData(true, 1)]
        [InlineData(true, 2)]
        [InlineData(false, 0)]
        [InlineData(false, 1)]
        [InlineData(false, 2)]
        public void DeferredDestructionStopsPlaybackBeforeTheObjectIsDestroyed(bool stream, int target)
        {
            var clip = Clip(stream: stream); var source = Source(clip);
            var parent = new GameObject("parent"); m_Objects.Add(parent); source.transform.parent = parent.transform;
            source.Play(); Object.Destroy(target == 0 ? (Object)source : target == 1 ? source.gameObject : parent);
            Assert.True(source); Assert.False(source.isPlaying);
            Assert.Equal(stream ? AudioDataLoadState.Unloaded : AudioDataLoadState.Loaded, clip.loadState);
            Assert.Null(clip.m_StreamBufferOwner);
            Assert.True(clip.LoadAudioData()); Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            Destruction.BeginDelivery(); Destruction.DeliverRequested(); Destruction.FlushEndOfFrame(); Assert.False(source);
        }
        [RequireComponent(typeof(AudioSource))]
        public class KeepsSource : MonoBehaviour { }
        [Fact]
        public void RefusedRequiredSourceRemovalDoesNotStopItsVoice()
        {
            var clip = Clip(); var source = Source(clip); source.gameObject.AddComponent<KeepsSource>(); source.Play();
            Object.Destroy(source); Assert.True(source.isPlaying);
            Destruction.FlushEndOfFrame(); Assert.True(source); Assert.True(source.isPlaying);
            Object.Destroy(source.gameObject); Assert.False(source.isPlaying); Destruction.BeginDelivery(); Destruction.DeliverRequested(); Destruction.FlushEndOfFrame();
        }
        public class DestroyFromFilter : MonoBehaviour
        {
            internal Object Target;
            internal AudioClip Clip;
            internal bool Called, LoadedInside;
            void OnAudioFilterRead(float[] data, int channels)
            {
                Object.Destroy(Target);
                Called = true;
                LoadedInside = Clip.loadState == AudioDataLoadState.Loaded;
            }
        }
        [Theory]
        [InlineData(0)]
        [InlineData(1)]
        [InlineData(2)]
        public unsafe void CallbackDestructionDefersMixerCommandsUntilNormalDelivery(int target)
        {
            var clip = Clip(); var source = Source(clip);
            var parent = new GameObject("callback parent"); m_Objects.Add(parent); source.transform.parent = parent.transform;
            source.Play();
            var filter = source.gameObject.AddComponent<DestroyFromFilter>();
            filter.Target = target == 0 ? (Object)source : target == 1 ? source.gameObject : parent;
            filter.Clip = clip;
            Assert.True(AudioFilters.Update(source.Handle, source.gameObject));
            float* samples = stackalloc float[2];
            delegate* unmanaged<int, ulong, float*, int, int, long, void> invoke = &AudioFilters.Invoke;
            invoke(AudioCallbackKind.SourceFilter, source.Handle, samples, 2, 1, 0);
            Assert.True(filter.Called); Assert.True(filter.LoadedInside);
            Assert.True(source.isPlaying); Assert.Same(source, clip.m_StreamBufferOwner);
            Destruction.BeginDelivery(); Destruction.DeliverRequested(); Destruction.FlushEndOfFrame();
            Assert.False(source); Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
        }
        [Fact]
        public void UnmeasuredReleaseKeepsDeferredPlaybackCleanup()
        {
            ProjectInfo.UnityVersion = "6000.3.0f1";
            var source = Source(Clip(stream: false)); source.Play(); Object.Destroy(source);
            Assert.True(source.isPlaying); Destruction.BeginDelivery(); Destruction.DeliverRequested(); Destruction.FlushEndOfFrame(); Assert.False(source);
        }
        [Fact]
        public void BackendRejectionDoesNotTransferBufferOwnership()
        {
            var clip = Clip(); var first = Source(clip); var rejected = Source(clip);
            first.Play(); m_Backend.ReleaseClip(clip.m_Handle);
            rejected.Play(); rejected.PlayOneShot(clip); rejected.Stop();
            Assert.Same(first, clip.m_StreamBufferOwner);
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            first.Stop(); Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
        }
        [Fact]
        public void TransfersAndExplicitUnloadUnlinkNodesWithoutRetainingDestroyedClips()
        {
            var a = Clip(); var b = Clip(); var first = Source(a); var last = Source(a);
            first.PlayOneShot(b);
            for (int i = 0; i < 1000; i++) { first.Play(); last.Play(); }
            Assert.Same(b, first.m_StreamBuffers); Assert.Same(a, last.m_StreamBuffers);
            Assert.True(b.UnloadAudioData()); Assert.Null(first.m_StreamBuffers);
            Object.DestroyImmediate(a, true); Assert.Null(last.m_StreamBuffers);
            first.Stop(); last.Stop();
        }
        [Theory]
        [InlineData(48000, 23999, 24000)]
        [InlineData(44100, 22049, 22050)]
        public void ShortMonoStereoStreamingAssetsSkipStreamBufferAtHalfSecondBoundary(int frequency, int belowFrames, int atFrames)
        {
            var belowPcm = Clip(frames: belowFrames, channels: 2, frequency: frequency, format: AudioCompressionFormat.PCM);
            var atPcm = Clip(frames: atFrames, channels: 2, frequency: frequency, format: AudioCompressionFormat.PCM);
            var belowVorbis = Clip(frames: belowFrames, channels: 2, frequency: frequency, format: AudioCompressionFormat.Vorbis);
            Assert.Equal(AudioDataLoadState.Unloaded, belowPcm.loadState);
            Assert.Equal(AudioDataLoadState.Unloaded, atPcm.loadState);
            Assert.True(belowPcm.GetData(new float[2], 0));
            Assert.True(belowPcm.SetData(new float[2], 0));
            Assert.False(atPcm.GetData(new float[2], 0));
            Assert.False(atPcm.SetData(new float[2], 0));
            var logs = new List<string>();
            Application.LogCallback capture = (msg, _, _) => logs.Add(msg);
            Application.logMessageReceived += capture;
            try
            {
                Assert.False(belowVorbis.GetData(new float[2], 0));
                Assert.Contains(logs, m => m.Contains("Cannot get data on compressed samples"));
            }
            finally { Application.logMessageReceived -= capture; }
            var sBelow = Source(belowPcm); sBelow.Play(); sBelow.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, belowPcm.loadState);
            var sAt = Source(atPcm); sAt.Play(); sAt.Stop();
            Assert.Equal(AudioDataLoadState.Unloaded, atPcm.loadState);
            var sShortVorbis = Source(belowVorbis); sShortVorbis.Play(); sShortVorbis.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, belowVorbis.loadState);
        }
        [Fact]
        public void MultichannelCompressedAssetsUseStreamBufferRegardlessOfHalfSecondThreshold()
        {
            var cimVorbis4 = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.Vorbis);
            var cimPcm4 = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.PCM);
            var shortStreamVorbis4 = Clip(frames: 11265, channels: 4, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.Vorbis);
            Assert.Equal(AudioDataLoadState.Loaded, cimVorbis4.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, cimPcm4.loadState);
            Assert.Equal(AudioDataLoadState.Unloaded, shortStreamVorbis4.loadState);
            var logs = new List<string>();
            Application.LogCallback capture = (msg, _, _) => logs.Add(msg);
            Application.logMessageReceived += capture;
            try
            {
                Assert.False(cimVorbis4.GetData(new float[4], 0));
                Assert.Contains(logs, m => m.Contains("Can't get data from streamed samples"));
                logs.Clear();
                Assert.False(shortStreamVorbis4.GetData(new float[4], 0));
                Assert.Contains(logs, m => m.Contains("Can't get data from streamed samples"));
            }
            finally { Application.logMessageReceived -= capture; }
            Assert.True(cimPcm4.GetData(new float[4], 0));
            var s1 = Source(cimVorbis4); s1.Play(); s1.Stop();
            Assert.Equal(AudioDataLoadState.Unloaded, cimVorbis4.loadState);
            var s2 = Source(cimPcm4); s2.Play(); s2.Stop();
            Assert.Equal(AudioDataLoadState.Loaded, cimPcm4.loadState);
            var s3 = Source(shortStreamVorbis4); s3.Play(); s3.Stop();
            Assert.Equal(AudioDataLoadState.Unloaded, shortStreamVorbis4.loadState);
        }
        [Fact]
        public void NaturalScheduledAndOneShotCompletionReleaseOnlyLatestOwnedStreamBuffer()
        {
            var clip = Clip(frames: 36000, channels: 2, format: AudioCompressionFormat.Vorbis);
            var s1 = Source(clip); var s2 = Source(clip);
            // Natural completion keeps loadState Loaded until the next audio update releases it.
            s1.Play();
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            m_Backend.AdvanceClock(1.0);
            Assert.False(s1.isPlaying);
            Assert.Equal(36000, s1.timeSamples);
            Assert.True(s1.time > 0f);
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            AudioSystem.Update();
            Assert.False(s1.isPlaying);
            Assert.Equal(0, s1.timeSamples);
            Assert.Equal(0f, s1.time);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);

            // PlayOneShot completion releases loadState on the first update after the completing
            // buffer (36 * 1024 > 36000) while isPlaying stays true until the next buffer's update.
            s1.PlayOneShot(clip);
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            m_Backend.AdvanceClock(36 * 1024.0 / 48000.0);
            Assert.True(s1.isPlaying);
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            AudioSystem.Update();
            Assert.True(s1.isPlaying);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
            m_Backend.AdvanceClock(1024.0 / 48000.0);
            AudioSystem.Update();
            Assert.False(s1.isPlaying);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);

            // Overlap A: s1 completes first, s2 still owns buffer until s2 completes.
            s1.Play();
            m_Backend.AdvanceClock(0.2);
            s2.Play();
            m_Backend.AdvanceClock(0.6);
            AudioSystem.Update();
            Assert.False(s1.isPlaying); Assert.True(s2.isPlaying);
            Assert.Equal(AudioDataLoadState.Loaded, clip.loadState);
            m_Backend.AdvanceClock(0.4);
            AudioSystem.Update();
            Assert.False(s2.isPlaying);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);

            // Overlap B: s2 scheduled end completes before s1 and unloads buffer while s1 still plays.
            s1.Play();
            s2.Play();
            s2.SetScheduledEndTime(m_Backend.DspTime + 0.1);
            m_Backend.AdvanceClock(0.2);
            AudioSystem.Update();
            Assert.True(s1.isPlaying); Assert.False(s2.isPlaying);
            Assert.Equal(AudioDataLoadState.Unloaded, clip.loadState);
            s1.Stop();
        }
        [Fact]
        public void SeekRestorationPersistsAcrossCompletionAndClearsOnStopOrClipReplacement()
        {
            var clip = Clip(frames: 36000, channels: 2);
            var replacement = Clip(frames: 4000, channels: 2, stream: false);
            var source = Source(clip);
            source.timeSamples = 31904;
            Assert.Equal(31904, source.timeSamples);
            Assert.Equal(0f, source.time);
            source.Play();
            Assert.True(source.time > 0f);
            m_Backend.AdvanceClock(0.2);
            // Before the next audio update, timeSamples holds the completed end and time is still non-zero.
            Assert.False(source.isPlaying);
            Assert.Equal(36000, source.timeSamples);
            Assert.True(source.time > 0f);
            AudioSystem.Update();
            Assert.False(source.isPlaying);
            Assert.Equal(31904, source.timeSamples);
            Assert.Equal(0f, source.time);
            // Explicit Stop clears saved seek position.
            source.Stop();
            Assert.Equal(0, source.timeSamples);
            Assert.Equal(0f, source.time);
            // Seek during playback is also restored on natural completion.
            source.Play();
            source.timeSamples = 31904;
            m_Backend.AdvanceClock(0.2);
            AudioSystem.Update();
            Assert.False(source.isPlaying);
            Assert.Equal(31904, source.timeSamples);
            Assert.Equal(0f, source.time);
            // Replacing source.clip after completion clears the saved seek so the new clip starts at 0.
            source.clip = replacement;
            Assert.Equal(0, source.timeSamples);
            Assert.Equal(0f, source.time);
            source.Play();
            Assert.True(source.isPlaying);
            Assert.Equal(0, source.timeSamples);
            m_Backend.AdvanceClock(1024.0 / 48000.0);
            Assert.True(source.isPlaying);
            Assert.Equal(1024, source.timeSamples);
        }
        [Fact]
        public void NegativePitchIsIgnoredForCompressedNonDecompressOnLoadClips()
        {
            var vorbisStream = Clip(frames: 36000, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.Vorbis);
            var pcmStream = Clip(frames: 36000, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.PCM);
            var vorbisDecomp = Clip(frames: 36000, channels: 2, loadType: AudioClipLoadType.DecompressOnLoad, format: AudioCompressionFormat.Vorbis);
            var logs = new List<string>();
            Application.LogCallback capture = (msg, _, _) => logs.Add(msg);
            Application.logMessageReceived += capture;
            try
            {
                var src = Source(vorbisStream);
                src.pitch = -1f;
                Assert.Equal(1f, src.pitch);
                Assert.Contains(logs, m => m.Contains("Attempt to set pitch to a negative value"));

                // Pre-assigned negative pitch before assigning compressed clip plays forward at +1.
                logs.Clear();
                var pre = Source(null);
                pre.pitch = -1f;
                Assert.Equal(-1f, pre.pitch);
                pre.clip = vorbisStream;
                Assert.Equal(-1f, pre.pitch);
                pre.Play();
                Assert.Contains(logs, m => m.Contains("Attempt to set pitch to a negative value"));
                Assert.Equal(1f, m_Backend.ParamsOf(pre.Handle).Pitch);
                m_Backend.AdvanceClock(1024.0 / 48000.0);
                Assert.Equal(1024, pre.timeSamples);

                // Cross-format PlayOneShot: PCM one-shot on a compressed-clip source with pre-assigned
                // negative pitch logs the SetPitch warning and plays forward at +1x.
                logs.Clear();
                var pcmShort = Clip(frames: 23999, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.PCM);
                var crossA = Source(null);
                crossA.pitch = -2f;
                crossA.clip = vorbisStream;
                crossA.PlayOneShot(pcmShort);
                Assert.Contains(logs, m => m.Contains("Attempt to set pitch to a negative value"));
                Assert.Equal(1f, m_Backend.ParamsOf(crossA.Handle).Pitch);
                m_Backend.AdvanceClock(0.6);
                AudioSystem.Update();
                m_Backend.AdvanceClock(1024.0 / 48000.0);
                AudioSystem.Update();
                Assert.False(crossA.isPlaying);

                // Cross-format PlayOneShot: compressed one-shot on a PCM-clip source with negative pitch
                // logs no warning and stalls silently instead of playing backward.
                logs.Clear();
                var vorbisShort = Clip(frames: 11265, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.Vorbis);
                var crossB = Source(pcmShort);
                crossB.pitch = -2f;
                crossB.PlayOneShot(vorbisShort);
                Assert.Empty(logs);
                Assert.Equal(-2f, m_Backend.ParamsOf(crossB.Handle).Pitch);
                m_Backend.AdvanceClock(0.5);
                AudioSystem.Update();
                Assert.True(crossB.isPlaying);
                crossB.Stop();
                Assert.False(crossB.isPlaying);

                // Uncompressed Streaming and DecompressOnLoad Vorbis allow negative pitch.
                logs.Clear();
                var sPcm = Source(pcmStream); sPcm.pitch = -1f; Assert.Equal(-1f, sPcm.pitch);
                var sDec = Source(vorbisDecomp); sDec.pitch = -1f; Assert.Equal(-1f, sDec.pitch);
                Assert.Empty(logs);
            }
            finally { Application.logMessageReceived -= capture; }
        }
        [Fact]
        public void CloneUnloadAudioDataIsolatesStreamBufferBackedClips()
        {
            var vorbis4Cim = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.Vorbis);
            var pcm4Cim = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.PCM);
            var pcmLong = Clip(frames: 36000, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.PCM);
            var pcmShort = Clip(frames: 23999, channels: 2, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.PCM);
            var vorbisShort = Clip(frames: 11265, channels: 1, loadType: AudioClipLoadType.Streaming, format: AudioCompressionFormat.Vorbis);
            Assert.True(pcmLong.LoadAudioData());
            Assert.True(pcmShort.LoadAudioData());
            Assert.True(vorbisShort.LoadAudioData());

            var vorbisClone = Object.Instantiate(vorbis4Cim); m_Objects.Add(vorbisClone);
            Assert.Equal(AudioDataLoadState.Loaded, vorbis4Cim.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, vorbisClone.loadState);
            Assert.True(vorbisClone.UnloadAudioData());
            Assert.Equal(AudioDataLoadState.Loaded, vorbis4Cim.loadState);
            Assert.Equal(AudioDataLoadState.Unloaded, vorbisClone.loadState);

            var pcm4Clone = Object.Instantiate(pcm4Cim); m_Objects.Add(pcm4Clone);
            Assert.Equal(AudioDataLoadState.Loaded, pcm4Cim.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, pcm4Clone.loadState);
            Assert.True(pcm4Clone.UnloadAudioData());
            Assert.Equal(AudioDataLoadState.Loaded, pcm4Cim.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, pcm4Clone.loadState);

            foreach (var orig in new[] { pcmLong, pcmShort, vorbisShort })
            {
                var clone = Object.Instantiate(orig); m_Objects.Add(clone);
                Assert.Equal(AudioDataLoadState.Loaded, orig.loadState);
                Assert.Equal(AudioDataLoadState.Unloaded, clone.loadState);
                Assert.True(clone.UnloadAudioData());
                Assert.Equal(AudioDataLoadState.Loaded, orig.loadState);
                Assert.Equal(AudioDataLoadState.Unloaded, clone.loadState);
            }
        }
        [Fact]
        public void VirtualOneShotRetiresOnFirstBufferFrontierAcrossMultiBufferAdvance()
        {
            var shortShot = Clip(frames: 512, channels: 2, format: AudioCompressionFormat.PCM);
            var source = Source(null);
            source.PlayOneShot(shortShot);
            // Advancing two 1024-frame buffers in one call completes the 512-sample shot on
            // the first buffer (1024) and advances past it (2048), so the next update retires it.
            m_Backend.AdvanceClock(2048.0 / 48000.0);
            AudioSystem.Update();
            Assert.False(source.isPlaying);
        }
        [Fact]
        public void LivePrologicMultichannelRejectionReleasesStreamBuffer()
        {
            var cfg = AudioSettings.GetConfiguration();
            cfg.speakerMode = AudioSpeakerMode.Prologic;
            Assert.True(AudioSettings.Reset(cfg));

            var mainClip = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.Vorbis);
            var shotClip = Clip(frames: 36000, channels: 4, loadType: AudioClipLoadType.CompressedInMemory, format: AudioCompressionFormat.Vorbis);
            var source = Source(mainClip);
            source.spatialBlend = 0f;
            source.Play();
            source.PlayOneShot(shotClip);
            Assert.Equal(AudioDataLoadState.Loaded, mainClip.loadState);
            Assert.Equal(AudioDataLoadState.Loaded, shotClip.loadState);

            source.spatialBlend = 1f;
            AudioSystem.Update();
            Assert.False(source.isPlaying);
            Assert.Equal(AudioDataLoadState.Unloaded, mainClip.loadState);
            Assert.Equal(AudioDataLoadState.Unloaded, shotClip.loadState);
        }
    }
}
