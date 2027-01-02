#nullable enable
using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Threading;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.U2D;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class ColdBootDeserializePrefetchTests : IDisposable
    {
        readonly List<Object> m_Objects = new List<Object>();

        public void Dispose()
        {
            foreach (var obj in m_Objects)
                if (obj != null) Object.DestroyImmediate(obj, true);
            m_Objects.Clear();
        }

        // ------------------------------------------------------------------
        // Goal 1: Hot-field threshold for YamlReader DynamicMethod accessors
        // ------------------------------------------------------------------

        public enum ColdHotMode : byte { Alpha = 1, Beta = 2, Gamma = 3 }

        [Serializable]
        public struct ColdHotInlineStruct
        {
            public int x;
            public string? tag;
        }

        [Serializable]
        public sealed class ColdHotNestedClass
        {
            public int value;
            public string? name;
        }

        sealed class ColdHotScriptableObject : ScriptableObject
        {
            public int number = 0;
            public float ratio = 0f;
            public ColdHotMode mode = 0;
            public string? label = null;
            public Vector3 offset = default;
            public Object? unityRef = null;
            public int[]? items = null;
            public ColdHotNestedClass? nested = null;
            public ColdHotInlineStruct inlineStruct = default;
            [SerializeReference] public ColdHotNestedClass? managedRef = new ColdHotNestedClass { value = 1, name = "initial" };
        }

        [Fact]
        public void YamlReaderColdFieldsAvoidDynamicMethodEmitAndPromoteWhenHot()
        {
            int threshold = YamlReader.FastAccessorCompileThreshold;
            Assert.True(threshold >= 2);

            const string yamlA = @"MonoBehaviour:
  number: 42
  ratio: 2.5
  mode: 2
  label: hello
  offset: {x: 1, y: 2, z: 3}
  unityRef: {fileID: 0}
  items:
  - 10
  - 20
  nested:
    value: 9
    name: child
  inlineStruct:
    x: 77
    tag: box
  managedRef:
    rid: -2
";
            const string yamlB = @"MonoBehaviour:
  number: -13
  ratio: -0.75
  mode: 3
  label:
  offset: {x: -4, y: 5, z: -6}
  unityRef: {fileID: 0}
  items:
  - 99
  nested:
    value: -5
    name: second
  inlineStruct:
    x: -88
    tag: promoted
  managedRef:
    rid: -2
";
            var bodyA = TestYaml.DocumentBody(yamlA);
            var bodyB = TestYaml.DocumentBody(yamlB);
            var members = SerializationRules.Members(typeof(ColdHotScriptableObject));
            var byName = new Dictionary<string, SerializedMember>(StringComparer.Ordinal);
            foreach (var m in members) byName[m.Name] = m;

            // 1. Cold accesses (< threshold): reflection handles reads/writes with exact values
            //    and emits zero DynamicMethod setters, getters, or inline struct readers.
            for (int i = 0; i < threshold - 1; i++)
            {
                var holder = ScriptableObject.CreateInstance<ColdHotScriptableObject>();
                m_Objects.Add(holder);
                new YamlReader(null).ReadScriptObject(holder, bodyA);

                Assert.Equal(42, holder.number);
                Assert.Equal(2.5f, holder.ratio);
                Assert.Equal(ColdHotMode.Beta, holder.mode);
                Assert.Equal("hello", holder.label);
                Assert.Equal(new Vector3(1f, 2f, 3f), holder.offset);
                Assert.True(holder.unityRef == null);
                Assert.Equal(new[] { 10, 20 }, holder.items);
                Assert.NotNull(holder.nested);
                Assert.Equal(9, holder.nested!.value);
                Assert.Equal("child", holder.nested.name);
                Assert.Equal(77, holder.inlineStruct.x);
                Assert.Equal("box", holder.inlineStruct.tag);
                Assert.Null(holder.managedRef);
            }

            if (RuntimeFeature.IsDynamicCodeSupported)
            {
                foreach (var name in new[] { "number", "ratio", "mode", "label", "offset", "unityRef", "items", "nested", "managedRef" })
                {
                    var m = byName[name];
                    Assert.False(m.FastSetterInitialized, $"cold field '{name}' must not compile FastSetter before threshold");
                    Assert.Null(m.FastSetter);
                    Assert.Equal(threshold - 1, m.FastSetterTouches);
                }
                var nestedMember = byName["nested"];
                Assert.False(nestedMember.FastObjectGetterInitialized, "cold field 'nested' must not compile FastObjectGetter before threshold");
                Assert.Null(nestedMember.FastObjectGetter);
                Assert.Equal(threshold - 1, nestedMember.FastObjectGetterTouches);

                var structMember = byName["inlineStruct"];
                Assert.False(structMember.FastInlineStructReaderInitialized, "cold struct field must not compile FastInlineStructReader before threshold");
                Assert.Null(structMember.FastInlineStructReader);
                Assert.Equal(threshold - 1, structMember.FastInlineStructReaderTouches);
            }

            // 2. Threshold access (touch == threshold) promotes to compiled DynamicMethod accessors,
            //    and subsequent hot accesses preserve exact value-type, reference-type, enum, struct,
            //    and null semantics.
            for (int i = 0; i < 3; i++)
            {
                var holder = ScriptableObject.CreateInstance<ColdHotScriptableObject>();
                m_Objects.Add(holder);
                new YamlReader(null).ReadScriptObject(holder, i == 0 ? bodyA : bodyB);

                if (i == 0)
                {
                    Assert.Equal(42, holder.number);
                    Assert.Equal(ColdHotMode.Beta, holder.mode);
                    Assert.Equal("hello", holder.label);
                    Assert.Equal(77, holder.inlineStruct.x);
                    Assert.Equal("box", holder.inlineStruct.tag);
                    Assert.Null(holder.managedRef);
                }
                else
                {
                    Assert.Equal(-13, holder.number);
                    Assert.Equal(-0.75f, holder.ratio);
                    Assert.Equal(ColdHotMode.Gamma, holder.mode);
                    Assert.Equal("", holder.label);
                    Assert.Equal(new Vector3(-4f, 5f, -6f), holder.offset);
                    Assert.True(holder.unityRef == null);
                    Assert.Equal(new[] { 99 }, holder.items);
                    Assert.NotNull(holder.nested);
                    Assert.Equal(-5, holder.nested!.value);
                    Assert.Equal("second", holder.nested.name);
                    Assert.Equal(-88, holder.inlineStruct.x);
                    Assert.Equal("promoted", holder.inlineStruct.tag);
                    Assert.Null(holder.managedRef);
                }
            }

            if (RuntimeFeature.IsDynamicCodeSupported)
            {
                foreach (var name in new[] { "number", "ratio", "mode", "label", "offset", "unityRef", "items", "nested", "managedRef" })
                {
                    var m = byName[name];
                    Assert.True(m.FastSetterInitialized, $"hot field '{name}' must promote to FastSetter at threshold");
                    Assert.NotNull(m.FastSetter);
                }
                Assert.True(byName["nested"].FastObjectGetterInitialized);
                Assert.NotNull(byName["nested"].FastObjectGetter);
                Assert.True(byName["inlineStruct"].FastInlineStructReaderInitialized);
                Assert.NotNull(byName["inlineStruct"].FastInlineStructReader);
            }
        }

        // ------------------------------------------------------------------
        // Goal 2: Zero-reflection ParseImportedSpritesAot parity vs JsonSerializer
        // ------------------------------------------------------------------

        sealed class OracleSpritesJson
        {
            public string? Name { get; set; }
            public List<OracleSpriteJson>? Sprites { get; set; }
        }

        sealed class OracleSpriteJson
        {
            public long FileId { get; set; }
            public string? Name { get; set; }
            public string? SpriteId { get; set; }
            public float[]? Rect { get; set; }
            public float[]? Pivot { get; set; }
            public float[]? Border { get; set; }
            public float PixelsPerUnit { get; set; }
            public int MeshType { get; set; }
            public bool Polygon { get; set; }
            public OracleMeshJson? Mesh { get; set; }
            public float[]? TextureRectBounds { get; set; }
            public float[][][]? Physics { get; set; }
            public float[][]? Vertices { get; set; }
            public int[]? Indices { get; set; }
            public List<OracleWeightJson>? Weights { get; set; }
            public List<OracleBoneJson>? Bones { get; set; }
            public List<OracleSecondaryJson>? SecondaryTextures { get; set; }
        }

        sealed class OracleMeshJson
        {
            public float[][]? Vertices { get; set; }
            public float[][]? Uv { get; set; }
            public int[]? Triangles { get; set; }
        }

        sealed class OracleWeightJson
        {
            public float[]? Weights { get; set; }
            public int[]? Bones { get; set; }
        }

        sealed class OracleBoneJson
        {
            public string? Name { get; set; }
            public string? Guid { get; set; }
            public float[]? Position { get; set; }
            public float[]? Rotation { get; set; }
            public float Length { get; set; }
            public int ParentId { get; set; }
            public uint Color { get; set; }
        }

        sealed class OracleSecondaryJson
        {
            public string? Name { get; set; }
            public string? Guid { get; set; }
        }

        static List<(long FileId, Sprite Sprite)> ParseWithJsonSerializerOracle(Texture2D tex, string fallbackName, string json)
        {
            var opts = new JsonSerializerOptions { PropertyNamingPolicy = JsonNamingPolicy.CamelCase };
            var sprites = JsonSerializer.Deserialize<OracleSpritesJson>(json, opts)!;
            var result = new List<(long, Sprite)>(sprites.Sprites!.Count);
            foreach (var s in sprites.Sprites)
            {
                Vector2[]? pts(float[][]? arr) => arr == null ? null : Array.ConvertAll(arr, p => new Vector2(p[0], p[1]));
                Vector2[][]? paths(float[][][]? arr)
                {
                    if (arr == null || arr.Length == 0) return null;
                    var res = new Vector2[arr.Length][];
                    for (int i = 0; i < arr.Length; i++)
                        res[i] = Array.ConvertAll(arr[i], p => new Vector2(p[0], p[1]));
                    return res;
                }
                var sprite = Sprite.FromImport(
                    tex,
                    string.IsNullOrEmpty(s.Name) ? fallbackName : s.Name,
                    new Rect(s.Rect![0], s.Rect[1], s.Rect[2], s.Rect[3]),
                    new Vector2(s.Pivot![0], s.Pivot[1]),
                    new Vector4(s.Border![0], s.Border[1], s.Border[2], s.Border[3]),
                    s.PixelsPerUnit,
                    s.MeshType,
                    pts(s.Mesh?.Vertices),
                    pts(s.Mesh?.Uv),
                    s.Mesh?.Triangles == null ? null : Array.ConvertAll(s.Mesh.Triangles, i => (ushort)i),
                    s.TextureRectBounds is { Length: 4 } t ? new Rect(t[0], t[1], t[2], t[3]) : (Rect?)null,
                    paths(s.Physics));
                var skinVerts = pts(s.Vertices);
                var skinTris = s.Indices == null ? null : Array.ConvertAll(s.Indices, i => (ushort)i);
                var skinWeights = s.Weights == null || s.Weights.Count == 0 ? null : s.Weights.ConvertAll(w => new BoneWeight
                {
                    weight0 = w.Weights![0], weight1 = w.Weights[1], weight2 = w.Weights[2], weight3 = w.Weights[3],
                    boneIndex0 = w.Bones![0], boneIndex1 = w.Bones[1], boneIndex2 = w.Bones[2], boneIndex3 = w.Bones[3],
                }).ToArray();
                var skinBones = s.Bones == null ? null : s.Bones.ConvertAll(b => new SpriteBone
                {
                    name = b.Name,
                    guid = b.Guid,
                    position = new Vector3(b.Position![0], b.Position[1], b.Position[2]),
                    rotation = new Quaternion(b.Rotation![0], b.Rotation[1], b.Rotation[2], b.Rotation[3]),
                    length = b.Length,
                    parentId = b.ParentId,
                    color = new Color32((byte)b.Color, (byte)(b.Color >> 8), (byte)(b.Color >> 16), (byte)(b.Color >> 24)),
                }).ToArray();
                sprite.SetImportedMesh(skinVerts, skinTris, skinWeights, skinBones);
                if (!string.IsNullOrEmpty(s.SpriteId)) sprite.m_SpriteID = new AssetGuid(s.SpriteId);
                sprite.m_IsPolygon = s.Polygon;
                if (s.SecondaryTextures != null && s.SecondaryTextures.Count > 0)
                    sprite.SetImportedSecondaryTextures(s.SecondaryTextures.ConvertAll(t => (t.Name!, t.Guid!)).ToArray());
                result.Add((s.FileId, sprite));
            }
            return result;
        }

        [Fact]
        public void ParseImportedSpritesAotMatchesJsonSerializerAcrossMultiSpriteSkinPhysicsEscapesAndEmpty()
        {
            const string json = """
                {
                  "name": "AtlasSheet",
                  "sprites": [
                    {
                      "fileId": 21300000,
                      "name": "Hero \"Alpha\" \\ \u00E9",
                      "spriteId": "0123456789abcdef0123456789abcdef",
                      "rect": [4, 8, 64, 48],
                      "pivot": [0.25, 0.75],
                      "border": [3, 4, 5, 6],
                      "pixelsPerUnit": 64,
                      "meshType": 1,
                      "polygon": true,
                      "textureRectBounds": [8, 12, 48, 32],
                      "mesh": {
                        "vertices": [[0.0, 0.5], [0.5, 0.0], [0.0, -0.5], [-0.5, 0.0]],
                        "uv": [[0.5, 1.0], [1.0, 0.5], [0.5, 0.0], [0.0, 0.5]],
                        "triangles": [0, 1, 2, 0, 2, 3]
                      },
                      "physics": [
                        [[0.0, 0.5], [0.5, 0.0], [0.0, -0.5]],
                        [[-0.25, 0.25], [0.25, 0.25], [0.0, -0.25]]
                      ],
                      "secondaryTextures": [
                        {"name": "_NormalMap", "guid": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                        {"name": "_MaskTex", "guid": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
                      ]
                    },
                    {
                      "fileId": 21300002,
                      "name": "",
                      "rect": [0, 0, 32, 32],
                      "pivot": [0.5, 0.5],
                      "border": [0, 0, 0, 0],
                      "pixelsPerUnit": 100,
                      "meshType": 0,
                      "polygon": false,
                      "vertices": [[0, 0], [32, 0], [32, 32], [0, 32]],
                      "indices": [0, 1, 2, 0, 2, 3],
                      "weights": [
                        {"weights": [1.0, 0.0, 0.0, 0.0], "bones": [0, 0, 0, 0]},
                        {"weights": [0.5, 0.5, 0.0, 0.0], "bones": [0, 1, 0, 0]},
                        {"weights": [0.0, 1.0, 0.0, 0.0], "bones": [1, 0, 0, 0]},
                        {"weights": [0.25, 0.75, 0.0, 0.0], "bones": [0, 1, 0, 0]}
                      ],
                      "bones": [
                        {"name": "root", "guid": "bone-root", "position": [16, 16, 0], "rotation": [0, 0, 0, 1], "length": 10, "parentId": -1, "color": 4278255360},
                        {"name": "tip", "guid": "bone-tip", "position": [10, 0, 0], "rotation": [0, 0, 0, 1], "length": 8, "parentId": 0, "color": 4294901760}
                      ]
                    }
                  ]
                }
                """;
            var tex = new Texture2D(128, 128);
            m_Objects.Add(tex);

            var aot = AssetImporters.ParseImportedSpritesAot(tex, "FallbackName", json);
            var oracle = ParseWithJsonSerializerOracle(tex, "FallbackName", json);
            Assert.Equal(oracle.Count, aot.Count);

            for (int i = 0; i < oracle.Count; i++)
            {
                m_Objects.Add(aot[i].Sprite);
                m_Objects.Add(oracle[i].Sprite);
                Assert.Equal(oracle[i].FileId, aot[i].FileId);
                var a = aot[i].Sprite;
                var o = oracle[i].Sprite;
                Assert.Equal(o.name, a.name);
                Assert.Equal(o.rect, a.rect);
                Assert.Equal(o.pivot, a.pivot);
                Assert.Equal(o.border, a.border);
                Assert.Equal(o.pixelsPerUnit, a.pixelsPerUnit);
                Assert.Equal(o.textureRect, a.textureRect);
                Assert.Equal(o.m_IsPolygon, a.m_IsPolygon);
                Assert.Equal(o.m_SpriteID, a.m_SpriteID);
                Assert.Equal(o.vertices, a.vertices);
                Assert.Equal(o.uv, a.uv);
                Assert.Equal(o.triangles, a.triangles);
                Assert.Equal(o.GetPhysicsShapeCount(), a.GetPhysicsShapeCount());
                for (int p = 0; p < o.GetPhysicsShapeCount(); p++)
                {
                    var oShape = new List<Vector2>();
                    var aShape = new List<Vector2>();
                    o.GetPhysicsShape(p, oShape);
                    a.GetPhysicsShape(p, aShape);
                    Assert.Equal(oShape, aShape);
                }
                Assert.Equal(o.GetSecondaryTextureCount(), a.GetSecondaryTextureCount());
                Assert.Equal(o.GetBones(), a.GetBones());
                Assert.Equal(o.GetBindPoses().ToArray(), a.GetBindPoses().ToArray());
                Assert.Equal(o.m_BoneWeights, a.m_BoneWeights);
            }

            // Empty payload control
            Assert.Empty(AssetImporters.ParseImportedSpritesAot(tex, "FallbackName", """{"name":"Empty","sprites":[]}"""));

            // Verify ImportedSprites uses the same zero-reflection path on Android as well as Desktop.
            var prevCall = Native.CallOverride;
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            try
            {
                Native.CallOverride = (method, _) => method == "texture-sprites" ? json : "{}";
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                var viaAndroid = AssetImporters.ImportedSprites(tex, "guid-android", "FallbackName");
                Assert.Equal(2, viaAndroid.Count);
                Assert.Equal("Hero \"Alpha\" \\ \u00E9", viaAndroid[0].Sprite.name);
                Assert.Equal("FallbackName", viaAndroid[1].Sprite.name);
                Assert.Equal(2, viaAndroid[1].Sprite.GetBones().Length);
                foreach (var entry in viaAndroid) m_Objects.Add(entry.Sprite);
            }
            finally
            {
                Native.CallOverride = prevCall;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
            }
        }

        // ------------------------------------------------------------------
        // Goal 3: Standalone deferred AudioClip PCM hydration
        // ------------------------------------------------------------------

        [Fact]
        public void AudioClipStandaloneLoadAudioDataPrefetchesWithoutBlockingAndHydratesOnPlayOrGetData()
        {
            var audio = new VirtualAudioBackend();
            AudioBackend.Use(audio);
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;

            try
            {
                var pcmA = new[] { 0.1f, 0.2f, 0.3f, 0.4f };
                var pcmB = new[] { -0.5f, 0.5f, -0.25f, 0.25f };
                var pcmCtrl = new[] { 0.75f, 0.25f, -0.75f, -0.25f };
                audio.Assets["sa-preload"] = (new AudioClipInfo
                {
                    Frames = 4,
                    Channels = 1,
                    Frequency = 48_000,
                    LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                    Preload = 1,
                }, pcmA);
                audio.Assets["sa-lazy"] = (new AudioClipInfo
                {
                    Frames = 4,
                    Channels = 1,
                    Frequency = 48_000,
                    LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                    Preload = 0,
                }, pcmB);
                audio.Assets["ed-ctrl"] = (new AudioClipInfo
                {
                    Frames = 4,
                    Channels = 1,
                    Frequency = 48_000,
                    LoadType = (int)AudioClipLoadType.DecompressOnLoad,
                    Preload = 0,
                }, pcmCtrl);

                // Standalone mobile: import + LoadAudioData do NOT synchronously decode PCM on main thread.
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsIosPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;

                var preloadedFile = AudioClipImporter.Import(new AssetDatabaseRuntime.AssetInfo
                {
                    Guid = "sa-preload",
                    Path = "Assets/Audio/Preloaded.ogg",
                    Kind = "audio",
                });
                var preloaded = Assert.IsType<AudioClip>(preloadedFile.MainObject);
                m_Objects.Add(preloaded);
                Assert.Equal(4, preloaded.samples);
                Assert.Equal(1, preloaded.channels);
                Assert.Equal(48_000, preloaded.frequency);
                Assert.Equal(AudioDataLoadState.Loaded, preloaded.loadState);
                Assert.Equal(0, audio.LoadClipDataCalls);
                Assert.Equal(0L, audio.ClipSampleBytes(preloaded.m_Handle));

                int prefetchBefore = audio.PrefetchCalls;
                Assert.True(preloaded.LoadAudioData());
                Assert.Equal(AudioDataLoadState.Loaded, preloaded.loadState);
                Assert.Equal(prefetchBefore + 1, audio.PrefetchCalls);
                Assert.Equal(0, audio.LoadClipDataCalls);

                // Explicit LoadAudioData on non-preloaded clip also schedules prefetch without blocking.
                var lazy = AudioClip.FromImport("sa-lazy", "Lazy");
                m_Objects.Add(lazy);
                Assert.Equal(AudioDataLoadState.Unloaded, lazy.loadState);
                Assert.True(lazy.LoadAudioData());
                Assert.Equal(AudioDataLoadState.Loaded, lazy.loadState);
                Assert.Equal(prefetchBefore + 2, audio.PrefetchCalls);
                Assert.Equal(0, audio.LoadClipDataCalls);

                // GetData hydrates on demand and returns exact PCM samples.
                var read = new float[4];
                Assert.True(lazy.GetData(read, 0));
                Assert.Equal(pcmB, read);
                Assert.Equal(1, audio.LoadClipDataCalls);

                // AudioSource.Play hydrates preloaded clip on demand.
                var go = new GameObject("StandaloneAudioPlayer");
                m_Objects.Add(go);
                var source = go.AddComponent<AudioSource>();
                source.clip = preloaded;
                source.Play();
                Assert.True(source.isPlaying);
                Assert.Equal(2, audio.LoadClipDataCalls);
                Assert.Equal((long)pcmA.Length * sizeof(float), audio.ClipSampleBytes(preloaded.m_Handle));
                source.Stop();

                // UnloadAudioData after deferred LoadAudioData (when background native decode populated
                // native samples while managed NativeSamplesLoaded is still false) still releases native bytes.
                Assert.True(lazy.UnloadAudioData());
                Assert.Equal(0L, audio.ClipSampleBytes(lazy.m_Handle));
                Assert.True(lazy.LoadAudioData());
                Assert.Equal(2, audio.LoadClipDataCalls);
                // Simulate background worker completing native PCM decode before managed GetData/Play.
                Assert.True(audio.LoadClipData(lazy.m_Handle));
                Assert.True(audio.ClipSampleBytes(lazy.m_Handle) > 0L);
                Assert.True(lazy.UnloadAudioData());
                Assert.Equal(AudioDataLoadState.Unloaded, lazy.loadState);
                Assert.Equal(0L, audio.ClipSampleBytes(lazy.m_Handle));

                // Control (non-standalone / Editor): LoadAudioData hydrates synchronously immediately.
                ProjectInfo.IsAndroidPlayer = false;
                var ctrl = AudioClip.FromImport("ed-ctrl", "EditorControl");
                m_Objects.Add(ctrl);
                int callsBeforeCtrl = audio.LoadClipDataCalls;
                Assert.True(ctrl.LoadAudioData());
                Assert.Equal(callsBeforeCtrl + 1, audio.LoadClipDataCalls);
                Assert.Equal((long)pcmCtrl.Length * sizeof(float), audio.ClipSampleBytes(ctrl.m_Handle));
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsIosPlayer = prevIos;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                AudioBackend.Use(null);
            }
        }

        // ------------------------------------------------------------------
        // Goal 4: Standalone Boot starts prefetch early & flushes GfxStream before AfterSceneLoad
        // ------------------------------------------------------------------

        sealed class BootDriverSnapshot
        {
            static readonly BindingFlags StaticNonPublic = BindingFlags.Static | BindingFlags.NonPublic;
            static readonly FieldInfo BootedField = typeof(PlayerLoopDriver).GetField("s_Booted", StaticNonPublic)!;
            static readonly FieldInfo DeferEofField = typeof(PlayerLoopDriver).GetField("s_DeferFirstEndOfFrame", StaticNonPublic)!;
            static readonly FieldInfo CrtLastUpdateFrameField = typeof(CustomRenderTextureManager).GetField("s_LastUpdateFrame", StaticNonPublic)!;
            static readonly FieldInfo PlayerPrefsValuesField = typeof(PlayerPrefs).GetField("s_Values", StaticNonPublic)!;
            static readonly FieldInfo PlayerPrefsDirtyField = typeof(PlayerPrefs).GetField("s_Dirty", StaticNonPublic)!;
            static readonly FieldInfo IdentifiersIdField = typeof(UnityEngine.Identifiers.Identifiers).GetField("s_Id", StaticNonPublic)!;
            static readonly FieldInfo CrashCaptureField = typeof(UnityEngine.CrashReportHandler.CrashReportHandler).GetField("s_Capture", StaticNonPublic)!;
            static readonly FieldInfo CrashLogBufferField = typeof(UnityEngine.CrashReportHandler.CrashReportHandler).GetField("s_LogBuffer", StaticNonPublic)!;
            static readonly FieldInfo[] AnalyticsFields = CaptureMutableStaticFields(typeof(UnityEngine.Analytics.AnalyticsSessionInfo));
            static readonly FieldInfo[] TimePrimitiveFields = CaptureMutablePrimitiveStaticFields(typeof(Time));

            readonly SynchronizationContext? m_Sync;
            readonly int m_MainThreadId;
            readonly bool m_Booted;
            readonly bool m_DeferFirstEof;
            readonly bool m_PlayModeEntry;
            readonly int m_CrtLastUpdateFrame;
            readonly bool m_IsFocused;
            readonly bool m_IsPlaying;
            readonly bool m_StartedInEditMode;
            readonly string m_GlobalRenderPipeline;
            readonly string? m_PlayerPrefsPath;
            readonly Dictionary<string, object>? m_PlayerPrefsValues;
            readonly bool m_PlayerPrefsDirty;
            readonly object? m_IdentifiersId;
            readonly object? m_CrashCapture;
            readonly object? m_CrashLogBuffer;
            readonly object?[] m_AnalyticsValues;
            readonly object[] m_TimeValues;

            static FieldInfo[] CaptureMutablePrimitiveStaticFields(Type type)
            {
                var list = new List<FieldInfo>();
                foreach (var field in type.GetFields(StaticNonPublic))
                    if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive)
                        list.Add(field);
                return list.ToArray();
            }

            static FieldInfo[] CaptureMutableStaticFields(Type type)
            {
                var list = new List<FieldInfo>();
                foreach (var field in type.GetFields(StaticNonPublic))
                {
                    if (field.IsInitOnly || field.IsLiteral) continue;
                    if (field.FieldType.IsPrimitive || field.FieldType.IsEnum || field.FieldType == typeof(string))
                        list.Add(field);
                }
                return list.ToArray();
            }

            BootDriverSnapshot()
            {
                m_Sync = SynchronizationContext.Current;
                m_MainThreadId = PlayerLoopDriver.s_MainThreadId;
                m_Booted = (bool)BootedField.GetValue(null)!;
                m_DeferFirstEof = (bool)DeferEofField.GetValue(null)!;
                m_PlayModeEntry = AnimationSystem.IsPlayModeEntry;
                m_CrtLastUpdateFrame = (int)CrtLastUpdateFrameField.GetValue(null)!;
                m_IsFocused = Application.isFocused;
                m_IsPlaying = EditorSession.IsPlaying;
                m_StartedInEditMode = EditorSession.StartedInEditMode;
                m_GlobalRenderPipeline = Shader.globalRenderPipeline;
                m_PlayerPrefsPath = ProjectInfo.PlayerPrefsPath;
                var prefs = (Dictionary<string, object>?)PlayerPrefsValuesField.GetValue(null);
                m_PlayerPrefsValues = prefs != null ? new Dictionary<string, object>(prefs) : null;
                m_PlayerPrefsDirty = (bool)PlayerPrefsDirtyField.GetValue(null)!;
                m_IdentifiersId = IdentifiersIdField.GetValue(null);
                m_CrashCapture = CrashCaptureField.GetValue(null);
                m_CrashLogBuffer = CrashLogBufferField.GetValue(null);
                m_AnalyticsValues = new object?[AnalyticsFields.Length];
                for (int i = 0; i < AnalyticsFields.Length; i++)
                    m_AnalyticsValues[i] = AnalyticsFields[i].GetValue(null);
                m_TimeValues = new object[TimePrimitiveFields.Length];
                for (int i = 0; i < TimePrimitiveFields.Length; i++)
                    m_TimeValues[i] = TimePrimitiveFields[i].GetValue(null)!;
            }

            internal static BootDriverSnapshot CaptureAndIsolatePrefs()
            {
                var snapshot = new BootDriverSnapshot();
                // Keep AnalyticsSessionInfo.BeginPlaySession() from touching the host's PlayerPrefs file.
                PlayerPrefsValuesField.SetValue(null, new Dictionary<string, object>());
                PlayerPrefsDirtyField.SetValue(null, false);
                return snapshot;
            }

            internal void Restore()
            {
                SynchronizationContext.SetSynchronizationContext(m_Sync);
                PlayerLoopDriver.s_MainThreadId = m_MainThreadId;
                BootedField.SetValue(null, m_Booted);
                DeferEofField.SetValue(null, m_DeferFirstEof);
                if (m_PlayModeEntry) AnimationSystem.BeginPlayMode();
                else AnimationSystem.EndPlayModeEntry();
                CrtLastUpdateFrameField.SetValue(null, m_CrtLastUpdateFrame);
                Application.Internal_SetFocusState(m_IsFocused);
                EditorSession.IsPlaying = m_IsPlaying;
                EditorSession.StartedInEditMode = m_StartedInEditMode;
                Shader.globalRenderPipeline = m_GlobalRenderPipeline;
                ProjectInfo.PlayerPrefsPath = m_PlayerPrefsPath;
                PlayerPrefsValuesField.SetValue(null, m_PlayerPrefsValues);
                PlayerPrefsDirtyField.SetValue(null, m_PlayerPrefsDirty);
                IdentifiersIdField.SetValue(null, m_IdentifiersId);
                CrashCaptureField.SetValue(null, m_CrashCapture);
                CrashLogBufferField.SetValue(null, m_CrashLogBuffer);
                for (int i = 0; i < AnalyticsFields.Length; i++)
                    AnalyticsFields[i].SetValue(null, m_AnalyticsValues[i]);
                for (int i = 0; i < TimePrimitiveFields.Length; i++)
                    TimePrimitiveFields[i].SetValue(null, m_TimeValues[i]);
                SceneRegistry.ResetToUntitled();
            }
        }

        [Fact]
        public void BootStandaloneStartsPrefetchBeforeSceneLoadAndFlushesPendingGfxStreamBeforePlayModeStart()
        {
            var prevDriverState = BootDriverSnapshot.CaptureAndIsolatePrefs();
            var prevHooks = EditorHooks.Current;
            var prevCall = Native.CallOverride;
            var prevDocLoader = Native.DocumentLoaderOverride;
            var prevReader = SceneLoader.DocumentReader;
            var prevRefs = new List<(string Guid, long FileId)>(PreloadedAssets.Refs);
            var prevConfigRefs = new List<(string Guid, long FileId)>(PreloadedAssets.ConfigRefs);
            var prevLoaded = PreloadedAssets.Loaded;
            var prevBuildScenes = new List<(string Path, string Guid)>(ProjectInfo.BuildScenes);
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            bool prevDesktop = ProjectInfo.IsDesktopPlayer;
            bool prevIos = ProjectInfo.IsIosPlayer;

            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                SceneLoader.DocumentReader = Native.LoadDocuments;
                SceneLoader.ClearBootScenePrefetch();
                AssetDatabaseRuntime.ClearInfoCache();

                var events = new List<string>();
                ulong nextGen = 0;
                Native.CallOverride = (method, req) =>
                {
                    if (method == "assets-prefetch")
                    {
                        nextGen++;
                        events.Add($"assets-prefetch:{nextGen}");
                        return $"{{\"generation\":{nextGen}}}";
                    }
                    if (method == "scene-prefetch")
                    {
                        nextGen++;
                        events.Add($"scene-prefetch:{nextGen}");
                        return $"{{\"generation\":{nextGen},\"guids\":[],\"warmPrefabs\":[]}}";
                    }
                    if (method == "scene-prefetch-clear")
                    {
                        events.Add($"clear:{req}");
                        return "true";
                    }
                    if (method == "asset-info")
                        throw new InvalidOperationException("missing");
                    return "{}";
                };
                Native.DocumentLoaderOverride = key =>
                {
                    events.Add($"load-docs:{key}");
                    // Simulate scene deserialization recording GPU mesh/texture commands into GfxStream.
                    GfxStream.Viewport(new Rect(0, 0, 64, 64));
                    return new List<YDocument>();
                };

                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.Add(("cccccccccccccccccccccccccccccccc", 11400000));
                PreloadedAssets.ConfigRefs.Clear();
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.Add(("Assets/Scenes/BootTest.unity", "dddddddddddddddddddddddddddddddd"));

                GfxStream.Flush();
                long flushesBefore = GfxStream.FlushCount;

                PlayerLoopDriver.Boot("Assets/Scenes/BootTest.unity");

                // 1) assets-prefetch (gen=1) and scene-prefetch (gen=2) both fire BEFORE scene docs load,
                //    and clear(gen=1) runs after preload while gen=2 stays alive until scene load completes.
                int idxAssets = events.IndexOf("assets-prefetch:1");
                int idxScene = events.IndexOf("scene-prefetch:2");
                int idxLoad = events.FindIndex(e => e.StartsWith("load-docs:", StringComparison.Ordinal));
                int idxClear1 = events.FindIndex(e => e.StartsWith("clear:", StringComparison.Ordinal) && e.Contains("\"generation\":1"));
                int idxClear2 = events.FindIndex(e => e.StartsWith("clear:", StringComparison.Ordinal) && e.Contains("\"generation\":2"));
                Assert.True(idxAssets >= 0, "expected early assets-prefetch");
                Assert.True(idxScene > idxAssets, "scene-prefetch must follow assets-prefetch");
                Assert.True(idxClear1 > idxScene && idxClear1 < idxLoad, "preload clear must precede scene load without clearing scene gen");
                Assert.True(idxLoad > idxScene, "scene docs must load after early scene-prefetch started");
                Assert.True(idxClear2 > idxLoad, "scene prefetch gen=2 must clear after scene load completes");

                // 2) Pending GfxStream commands recorded during initial scene load were flushed in Boot.
                Assert.False(GfxStream.Pending);
                Assert.True(GfxStream.FlushCount > flushesBefore, "Boot must flush pending GfxStream uploads after initial scene load");

                // Control A: Non-standalone Boot skips the standalone-only early GfxStream.Flush() guard.
                events.Clear();
                EditorHooks.Register(StandaloneEditorHooks.Instance);
                EditorSession.IsPlaying = true;
                ProjectInfo.IsAndroidPlayer = false;
                ProjectInfo.IsDesktopPlayer = false;
                ProjectInfo.IsIosPlayer = false;
                GfxStream.Flush();
                long flushesBeforeEditor = GfxStream.FlushCount;

                PlayerLoopDriver.Boot("Assets/Scenes/BootTest.unity");

                Assert.True(GfxStream.Pending, "non-standalone Boot must not trigger standalone-only GfxStream.Flush");
                Assert.Equal(flushesBeforeEditor, GfxStream.FlushCount);
                GfxStream.Flush();

                // Control B: PreloadPlayerAssets with an existingPreloadGen and empty refs still clears that generation.
                events.Clear();
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.ConfigRefs.Clear();
                PlayerLoopDriver.PreloadPlayerAssets(overlapFirstScene: null, existingPreloadGen: 77);
                Assert.Contains(events, e => e.StartsWith("clear:", StringComparison.Ordinal) && e.Contains("\"generation\":77"));

                // Control C: When initial scene loading throws during standalone Boot, Boot still clears
                // both the preload generation and the early boot scene prefetch before returning.
                events.Clear();
                ProjectInfo.IsAndroidPlayer = true;
                PreloadedAssets.Refs.Add(("cccccccccccccccccccccccccccccccc", 11400000));
                Native.DocumentLoaderOverride = _ => throw new InvalidOperationException("simulated scene load failure");
                PlayerLoopDriver.Boot("Assets/Scenes/BootTest.unity");
                string failedAssetEvt = Assert.Single(events, e => e.StartsWith("assets-prefetch:", StringComparison.Ordinal));
                string failedSceneEvt = Assert.Single(events, e => e.StartsWith("scene-prefetch:", StringComparison.Ordinal));
                string failedAssetGen = failedAssetEvt.Substring("assets-prefetch:".Length);
                string failedSceneGen = failedSceneEvt.Substring("scene-prefetch:".Length);
                Assert.Contains(events, e => e.StartsWith("clear:", StringComparison.Ordinal) && e.Contains($"\"generation\":{failedAssetGen}"));
                Assert.Contains(events, e => e.StartsWith("clear:", StringComparison.Ordinal) && e.Contains($"\"generation\":{failedSceneGen}"));
                Assert.False(SceneLoader.TryTakeBootScenePrefetch("Assets/Scenes/BootTest.unity", out _));
            }
            finally
            {
                SceneLoader.ClearBootScenePrefetch();
                SceneLoader.DocumentReader = prevReader;
                Native.CallOverride = prevCall;
                Native.DocumentLoaderOverride = prevDocLoader;
                PreloadedAssets.Refs.Clear();
                PreloadedAssets.Refs.AddRange(prevRefs);
                PreloadedAssets.ConfigRefs.Clear();
                PreloadedAssets.ConfigRefs.AddRange(prevConfigRefs);
                PreloadedAssets.Loaded = prevLoaded;
                ProjectInfo.BuildScenes.Clear();
                ProjectInfo.BuildScenes.AddRange(prevBuildScenes);
                ProjectInfo.IsAndroidPlayer = prevAndroid;
                ProjectInfo.IsDesktopPlayer = prevDesktop;
                ProjectInfo.IsIosPlayer = prevIos;
                AssetDatabaseRuntime.ClearInfoCache();
                EditorHooks.Register(prevHooks);
                prevDriverState.Restore();
                GfxStream.Flush();
            }
        }

        [Fact]
        public void BootStandaloneCleanupRestoresPlayModeEntryAndTimeForSubsequentPlayableUpdates()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var flags = BindingFlags.Static | BindingFlags.NonPublic;
            var crtLastFrameField = typeof(CustomRenderTextureManager).GetField("s_LastUpdateFrame", flags)!;
            var analyticsStateField = typeof(UnityEngine.Analytics.AnalyticsSessionInfo).GetField("s_State", flags)!;
            var analyticsCountField = typeof(UnityEngine.Analytics.AnalyticsSessionInfo).GetField("s_Count", flags)!;
            bool entryBefore = AnimationSystem.IsPlayModeEntry;
            float deltaBefore = Time.s_DeltaTime;
            bool playClockBefore = Time.s_PlayClockStarted;
            int crtLastFrameBefore = (int)crtLastFrameField.GetValue(null)!;
            var analyticsStateBefore = analyticsStateField.GetValue(null);
            var analyticsCountBefore = analyticsCountField.GetValue(null);
            try
            {
                AnimationSystem.EndPlayModeEntry();
                Time.s_DeltaTime = 0.25f;
                Time.s_PlayClockStarted = false;
                crtLastFrameField.SetValue(null, 42);

                BootStandaloneStartsPrefetchBeforeSceneLoadAndFlushesPendingGfxStreamBeforePlayModeStart();

                Assert.False(AnimationSystem.IsPlayModeEntry);
                Assert.Equal(0.1, AnimationSystem.AutomaticFrameDelta(0.1));
                Assert.Equal(0.25f, Time.s_DeltaTime);
                Assert.False(Time.s_PlayClockStarted);
                Assert.Equal(42, (int)crtLastFrameField.GetValue(null)!);
                Assert.Equal(analyticsStateBefore, analyticsStateField.GetValue(null));
                Assert.Equal(analyticsCountBefore, analyticsCountField.GetValue(null));

                // Reproduces the exact cross-test sequence that failed when PlayableCullingClockTests
                // ran after ColdBootDeserializePrefetchTests in the managed test suite.
                using var clockTests = new PlayableCullingClockTests();
                clockTests.InThePlayerLoopAScriptOutputsClipIsDoneBeforeTheFrameEnds(scriptOutput: false);
                clockTests.InThePlayerLoopAScriptOutputsClipIsDoneBeforeTheFrameEnds(scriptOutput: true);
            }
            finally
            {
                if (entryBefore) AnimationSystem.BeginPlayMode();
                else AnimationSystem.EndPlayModeEntry();
                Time.s_DeltaTime = deltaBefore;
                Time.s_PlayClockStarted = playClockBefore;
                crtLastFrameField.SetValue(null, crtLastFrameBefore);
            }
        }
    }
}
