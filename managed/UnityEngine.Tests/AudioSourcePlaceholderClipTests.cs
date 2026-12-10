using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Audio;
using UnityEngine.Playables;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Assigning an unassigned serialized reference (Editor placeholder) or a destroyed Unity
    /// object to AudioSource, AudioMixer, AudioContainerElement, or audio playables must behave
    /// like assigning null: never retain a dead wrapper whose uninitialized internal state throws
    /// NullReferenceException on Play() or subsequent clip/resource assignments.
    /// </summary>
    [Collection("Frames")]
    public sealed class AudioSourcePlaceholderClipTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();
        readonly VirtualAudioBackend m_Backend = new VirtualAudioBackend();

        public AudioSourcePlaceholderClipTests()
        {
            AudioSystem.ResetForTests();
            AudioBackend.Use(m_Backend);
        }

        public void Dispose()
        {
            for (int i = m_Objects.Count - 1; i >= 0; i--)
                if (m_Objects[i] != null) Object.DestroyImmediate(m_Objects[i], true);
            AudioSystem.ResetForTests();
            AudioBackend.Use(null);
        }

        public sealed class SoundBank : ScriptableObject
        {
            public AudioClip singleClip;
            public AudioClip[] clipSlots;
            public AudioMixerGroup mixerGroup;
            public AudioSource sourceRef;
        }

        SoundBank ReadUnassignedBank()
        {
            var bank = ScriptableObject.CreateInstance<SoundBank>();
            m_Objects.Add(bank);
            new YamlReader(null).ReadScriptObject(bank, TestYaml.DocumentBody(@"
MonoBehaviour:
  singleClip: {fileID: 0}
  clipSlots:
  - {fileID: 0}
  mixerGroup: {fileID: 0}
  sourceRef: {fileID: 0}
"));
            return bank;
        }

        AudioClip MakeClip(string name)
        {
            var clip = AudioClip.Create(name, 4410, 1, 44100, false);
            m_Objects.Add(clip);
            return clip;
        }

        [Fact]
        public void PooledAudioSourcesOnOneGameObjectHandleUnassignedPlaceholderClipAndRecover()
        {
            var bank = ReadUnassignedBank();
            AudioClip placeholder = bank.clipSlots[0];
            Assert.True(placeholder == null);
            Assert.False(ReferenceEquals(placeholder, null));

            var go = new GameObject("pooled audio");
            m_Objects.Add(go);
            var sources = new AudioSource[4];
            for (int i = 0; i < sources.Length; i++)
            {
                sources[i] = go.AddComponent<AudioSource>();
                sources[i].playOnAwake = false;
            }
            AudioSystem.Update();

            // Assigning the placeholder and calling Play() on every pooled source must not throw.
            for (int i = 0; i < sources.Length; i++)
            {
                sources[i].clip = placeholder;
                sources[i].pitch = 1f;
                sources[i].Play();
                Assert.True(ReferenceEquals(sources[i].clip, null));
                Assert.True(ReferenceEquals(sources[i].resource, null));
                Assert.False(sources[i].isPlaying);
            }

            // Reassigning a real AudioClip and playing on every pooled source must succeed.
            var realClip = MakeClip("tone");
            for (int i = 0; i < sources.Length; i++)
            {
                sources[i].clip = realClip;
                sources[i].pitch = 1f;
                sources[i].Play();
                Assert.Same(realClip, sources[i].clip);
                Assert.Same(realClip, sources[i].resource);
                Assert.True(sources[i].isPlaying);
            }

            // Assigning the placeholder again while playing stops the main voice and clears clip.
            sources[0].clip = bank.singleClip;
            Assert.True(ReferenceEquals(sources[0].clip, null));
            Assert.False(sources[0].isPlaying);
            // Other sources on the same GameObject keep playing independently.
            Assert.True(sources[1].isPlaying);

            // Assigning a placeholder then immediately replacing it with a real clip without Play()
            // in between must not throw inside set_clip.
            var swapSource = go.AddComponent<AudioSource>();
            swapSource.playOnAwake = false;
            swapSource.clip = placeholder;
            swapSource.clip = realClip;
            Assert.Same(realClip, swapSource.clip);
            swapSource.Play();
            Assert.True(swapSource.isPlaying);
        }

        [Fact]
        public void DestroyedClipAssignedOrDestroyedAfterAssignmentDoesNotThrow()
        {
            var go = new GameObject("destroyed clip source");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.playOnAwake = false;

            var live = MakeClip("live");
            var doomed = MakeClip("doomed");
            Object.DestroyImmediate(doomed, true);

            // Assigning an already-destroyed clip behaves like null and stops playback.
            source.clip = live;
            source.Play();
            Assert.True(source.isPlaying);
            source.clip = doomed;
            Assert.True(ReferenceEquals(source.clip, null));
            Assert.False(source.isPlaying);

            // Destroying a clip after assignment and flush: Play() must flush Clip = 0 even when
            // a cloned clip's shared handle stays alive in the backend, and assigning a live clip
            // afterwards must work.
            var temp = MakeClip("temp");
            source.clip = temp;
            source.Play();
            Assert.True(source.isPlaying);
            source.Stop();
            Assert.False(source.isPlaying);
            Object.DestroyImmediate(temp, true);
            source.Play();
            Assert.False(source.isPlaying);

            if (Compat.AssetCloneResourcesMeasured)
            {
                const string sharedKey = "placeholder-shared-clone";
                m_Backend.Assets[sharedKey] = (new AudioClipInfo
                {
                    Frames = 4410,
                    Channels = 1,
                    Frequency = 44100,
                    LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                    Preload = 1,
                }, new float[4410]);
                var imported = AudioClip.FromImport(sharedKey, sharedKey);
                m_Objects.Add(imported);
                var clone = Object.Instantiate(imported);
                m_Objects.Add(clone);
                source.clip = clone;
                source.Play();
                Assert.True(source.isPlaying);
                source.Stop();
                Object.DestroyImmediate(clone, true);
                source.Play();
                Assert.False(source.isPlaying);
            }

            source.clip = live;
            source.Play();
            Assert.Same(live, source.clip);
            Assert.True(source.isPlaying);
        }

        [Fact]
        public void PlaceholderResourceMixerGroupAndPlayablesNormalizeToNull()
        {
            var bank = ReadUnassignedBank();
            Assert.True(bank.mixerGroup == null && !ReferenceEquals(bank.mixerGroup, null));
            Assert.True(bank.sourceRef == null && !ReferenceEquals(bank.sourceRef, null));

            var go = new GameObject("audio target");
            m_Objects.Add(go);
            var source = go.AddComponent<AudioSource>();
            source.playOnAwake = false;
            AudioSystem.Update();

            source.outputAudioMixerGroup = bank.mixerGroup;
            Assert.True(ReferenceEquals(source.outputAudioMixerGroup, null));

            var mixer = new AudioMixer();
            m_Objects.Add(mixer);
            mixer.outputAudioMixerGroup = bank.mixerGroup;
            Assert.True(ReferenceEquals(mixer.outputAudioMixerGroup, null));

            var placeholderContainer = (AudioRandomContainer)Placeholders.Make(
                typeof(AudioRandomContainer),
                Placeholders.Unassigned("container", "Test"));
            Assert.True(placeholderContainer == null && !ReferenceEquals(placeholderContainer, null));
            source.resource = placeholderContainer;
            Assert.True(ReferenceEquals(source.resource, null));
            source.Play();
            Assert.False(source.isPlaying);

            var element = new AudioContainerElement();
            m_Objects.Add(element);
            element.audioClip = bank.singleClip;
            Assert.True(ReferenceEquals(element.audioClip, null));

            var container = new AudioRandomContainer();
            m_Objects.Add(container);
            var placeholderElement = (AudioContainerElement)Placeholders.Make(
                typeof(AudioContainerElement),
                Placeholders.Unassigned("element", "Test"));
            Assert.True(placeholderElement == null && !ReferenceEquals(placeholderElement, null));
            container.elements = new AudioContainerElement[] { placeholderElement };
            Assert.Single(container.elements);
            Assert.True(ReferenceEquals(container.elements[0], null));

            source.PlayOneShot(bank.singleClip);
            Assert.False(source.isPlaying);

            var graph = PlayableGraph.Create("placeholder-audio-test");
            try
            {
                var clipPlayable = AudioClipPlayable.Create(graph, bank.singleClip, false);
                Assert.True(ReferenceEquals(clipPlayable.GetClip(), null));

                var real = MakeClip("playable-clip");
                clipPlayable.SetClip(real);
                Assert.Same(real, clipPlayable.GetClip());
                clipPlayable.SetClip(bank.singleClip);
                Assert.True(ReferenceEquals(clipPlayable.GetClip(), null));

                var output = AudioPlayableOutput.Create(graph, "audio", bank.sourceRef);
                Assert.True(ReferenceEquals(output.GetTarget(), null));
                output.SetTarget(source);
                Assert.Same(source, output.GetTarget());
                output.SetTarget(bank.sourceRef);
                Assert.True(ReferenceEquals(output.GetTarget(), null));
            }
            finally
            {
                graph.Destroy();
            }
        }
    }
}
