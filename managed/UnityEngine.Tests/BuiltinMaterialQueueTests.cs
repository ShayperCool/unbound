using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// A built-in Material (`unity_builtin_extra`, `unity default resources`) is made from its
    /// installed record, with the render queue override it stores, `m_CustomRenderQueue`: -1 is
    /// none (the material follows its shader's queue), another value is its override
    /// (Material.rawRenderQueue and Material.renderQueue, 6000.0). A stand-in host answers the
    /// `editor-resource` call with the record (scalars as text, as the host writes them). Where a row names an installed object, its value is the byte the 6000.0.71f1 install
    /// stores (a Native asset-state observation of the resource file, not a measured API readout);
    /// the host's own reading of the installed files is tested on the Rust side. Rows without an
    /// installed object, the malformed answers and the shader declarations are mechanism
    /// stand-ins (unit extrapolations), not claims about Unity.
    /// </summary>
    [Collection("Frames")]
    public unsafe class BuiltinMaterialQueueTests : IDisposable
    {
        const string Extra = BuiltinShaders.ExtraGuid;
        const string Default = BuiltinShaders.DefaultGuid;
        const BindingFlags PrivateStatic = BindingFlags.NonPublic | BindingFlags.Static;

        static readonly FieldInfo Api = typeof(Native).GetField("s_Api", PrivateStatic);
        static readonly FieldInfo Ready = typeof(Native).GetField("s_Ready", PrivateStatic);
        static readonly IDictionary Objects = (IDictionary)typeof(BuiltinObjects).GetField("s_Objects", PrivateStatic).GetValue(null);
        static readonly IDictionary ShadersByName = (IDictionary)typeof(Shader).GetField("s_ByName", PrivateStatic).GetValue(null);
        static readonly IDictionary BuiltinShaderCache = (IDictionary)typeof(BuiltinShaders).GetField("s_Shaders", PrivateStatic).GetValue(null);
        static readonly IDictionary Replacements = (IDictionary)typeof(FrameBuilder).GetField("s_ReplacementMaterials", PrivateStatic).GetValue(null);
        static readonly MethodInfo ReplacementMaterial = typeof(FrameBuilder).GetMethod("ReplacementMaterial", PrivateStatic);

        /// <summary>The stand-in host's material records (`editor-resource`) by (guid, fileId):
        /// status 0 with JSON, else an error.</summary>
        static readonly Dictionary<(string, long), (int Status, string Answer)> s_Records = new Dictionary<(string, long), (int, string)>();
        /// <summary>Every native call in order: "method guid fileId" for record calls, else the method.</summary>
        static readonly List<string> s_Calls = new List<string>();

        readonly object m_PreviousApi = Api.GetValue(null), m_PreviousReady = Ready.GetValue(null);
        readonly List<(Dictionary<long, string> Names, Dictionary<long, int> Classes, long Id, string Name, int Class, bool Had)> m_Registered =
            new List<(Dictionary<long, string>, Dictionary<long, int>, long, string, int, bool)>();
        readonly HashSet<object> m_Objects, m_ShadersByName, m_BuiltinShaders, m_Replacements;
        readonly List<string> m_Declared = new List<string>();
        readonly List<Object> m_Owned = new List<Object>();

        const string NotFound = "{\"found\":false,\"subshaders_known\":false,\"keywords_known\":false,\"transient\":false,\"reason\":\"\",\"subshaders\":[],\"keywords\":[]}";
        /// <summary>Two SubShaders without a Queue tag, as the committed 6000.0.71f1
        /// shaderkeywords rows record Particles/Standard Unlit's (stand-in for the host's answer).</summary>
        const string TwoWithoutQueue = "{\"found\":true,\"builtin\":true,\"subshaders_known\":true,\"keywords_known\":true,\"transient\":false,\"reason\":\"\",\"subshaders\":["
            + "{\"tags\":[],\"passes\":[{\"name\":\"P\",\"tags\":[]}],\"lod\":0,\"runs\":true},"
            + "{\"tags\":[],\"passes\":[{\"name\":\"P\",\"tags\":[]}],\"lod\":0,\"runs\":true}],\"keywords\":[]}";

        public BuiltinMaterialQueueTests()
        {
            m_Objects = Keys(Objects);
            m_ShadersByName = Keys(ShadersByName);
            m_BuiltinShaders = Keys(BuiltinShaderCache);
            m_Replacements = Keys(Replacements);
            s_Records.Clear();
            s_Calls.Clear();
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            ShaderDeclarations.s_CallForTests = Declarations;
            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion, Call = &Call, FreeBuffer = &Free, SubmitCommands = &Submit,
                ReleaseMaterial = &Release, ReleaseTexture = &Release, ReleaseMesh = &Release,
            };
            Native.Initialize(&api);
        }

        public void Dispose()
        {
            foreach (var key in Keys(Replacements).Where(k => !m_Replacements.Contains(k)).ToList())
            {
                var copy = (Material)((ITuple)Replacements[key])[0];
                Replacements.Remove(key);
                if (copy) Object.DestroyImmediate(copy, true);
            }
            foreach (var key in Keys(Objects).Where(k => !m_Objects.Contains(k)).ToList())
            {
                var obj = (Object)Objects[key];
                Objects.Remove(key);
                if (obj) Object.DestroyImmediate(obj, true);
            }
            foreach (var key in Keys(ShadersByName).Where(k => !m_ShadersByName.Contains(k)).ToList()) ShadersByName.Remove(key);
            foreach (var key in Keys(BuiltinShaderCache).Where(k => !m_BuiltinShaders.Contains(k)).ToList()) BuiltinShaderCache.Remove(key);
            for (int i = m_Owned.Count - 1; i >= 0; i--)
                if (m_Owned[i]) Object.DestroyImmediate(m_Owned[i], true);
            for (int i = m_Registered.Count - 1; i >= 0; i--)
            {
                var r = m_Registered[i];
                if (r.Had)
                {
                    r.Names[r.Id] = r.Name;
                    r.Classes[r.Id] = r.Class;
                }
                else
                {
                    r.Names.Remove(r.Id);
                    r.Classes.Remove(r.Id);
                }
            }
            ShaderDeclarations.s_CallForTests = null;
            ShaderDeclarations.s_FrameForTests = null;
            ShaderDeclarations.ResetForTests();
            Ready.SetValue(null, m_PreviousReady);
            Api.SetValue(null, m_PreviousApi);
            s_Records.Clear();
            s_Calls.Clear();
        }

        static HashSet<object> Keys(IDictionary dictionary) => new HashSet<object>(dictionary.Keys.Cast<object>());

        string Declarations(string method, string request)
        {
            using var document = JsonDocument.Parse(request);
            var name = document.RootElement.GetProperty("name").GetString();
            m_Declared.Add(name);
            return method == "shader-declarations" && (name == "Particles/Standard Unlit" || name == "Standard") ? TwoWithoutQueue : NotFound;
        }

        [UnmanagedCallersOnly]
        static int Call(byte* method, int methodLength, byte* request, int requestLength, NativeBuffer* response)
        {
            int status = 0;
            string result;
            var name = Encoding.UTF8.GetString(method, methodLength);
            try
            {
                if (name == "editor-resource")
                {
                    // The material's record: its name and the shader it references (in its own file).
                    using var input = JsonDocument.Parse(Encoding.UTF8.GetString(request, requestLength));
                    var guid = input.RootElement.GetProperty("guid").GetString();
                    long fileId = input.RootElement.GetProperty("fileId").GetInt64();
                    s_Calls.Add(name + " " + guid + " " + fileId);
                    (status, result) = s_Records.TryGetValue((guid, fileId), out var record) ? record : (1, "no object " + fileId);
                }
                else
                {
                    s_Calls.Add(name);
                    // Built-in shaders have no source here; nothing else is answered.
                    (status, result) = name == "builtin-shader-source" ? (0, "null") : (1, "not answered by this stand-in host");
                }
            }
            catch (Exception e)
            {
                (status, result) = (1, e.Message);
            }
            var bytes = Encoding.UTF8.GetBytes(result);
            response->Data = (byte*)NativeMemory.Alloc((nuint)Math.Max(1, bytes.Length));
            response->Length = bytes.Length;
            bytes.CopyTo(new Span<byte>(response->Data, bytes.Length));
            return status;
        }

        [UnmanagedCallersOnly]
        static void Free(NativeBuffer buffer) => NativeMemory.Free(buffer.Data);

        [UnmanagedCallersOnly]
        static void Submit(byte* commands, long length) { }

        [UnmanagedCallersOnly]
        static void Release(ulong handle) { }

        void Register(string guid, long fileId, string name, int classId)
        {
            bool extra = guid == Extra;
            var names = extra ? BuiltinShaders.ExtraNames : BuiltinShaders.DefaultNames;
            var classes = extra ? BuiltinObjects.ExtraClasses : BuiltinObjects.DefaultClasses;
            bool had = names.TryGetValue(fileId, out var oldName) & classes.TryGetValue(fileId, out var oldClass);
            m_Registered.Add((names, classes, fileId, oldName, oldClass, had));
            names[fileId] = name;
            classes[fileId] = classId;
        }

        /// <summary>A built-in Material in the profile's table whose record the host answers with
        /// <paramref name="answer"/> (status 0) or an error; its shader is the built-in shader
        /// <paramref name="shaderFileId"/> of its own file.</summary>
        void Builtin(string guid, long fileId, string name, string shader, long shaderFileId, int status, string answer)
        {
            Register(guid, fileId, name, 21);
            Register(guid, shaderFileId, shader, 48);
            s_Records[(guid, fileId)] = (status, answer);
        }

        /// <summary>The record of a Material named <paramref name="name"/> with the shader
        /// <paramref name="shaderFileId"/> and the given stored queue field (null: none) and
        /// further fields.</summary>
        static string Record(string guid, string name, long shaderFileId, string queueField, string more = "") =>
            "{\"classId\":21,\"fields\":{\"m_Name\":\"" + name + "\",\"m_Shader\":{\"fileID\":" + shaderFileId + ",\"guid\":\"" + guid + "\"}"
            + (queueField != null ? ",\"m_CustomRenderQueue\":" + queueField : "") + more + "}}";

        void Builtin(string guid, long fileId, string name, string shader, long shaderFileId, int stored) =>
            Builtin(guid, fileId, name, shader, shaderFileId, 0, Record(guid, name, shaderFileId, "\"" + stored + "\""));

        static int Asked(string guid, long fileId) => s_Calls.Count(c => c == "editor-resource " + guid + " " + fileId);

        sealed class CaptureHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            readonly List<string> m_Errors;

            internal CaptureHandler(ILogHandler inner, List<string> errors)
            {
                m_Inner = inner;
                m_Errors = errors;
            }

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Error)
                {
                    string message = args == null || args.Length == 0 ? format
                        : string.Format(System.Globalization.CultureInfo.InvariantCulture, format, args);
                    m_Errors.Add(message);
                }
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context)
            {
                m_Inner.LogException(exception, context);
            }
        }

        static List<string> Errors(Action action)
        {
            var errors = new List<string>();
            var logger = Debug.unityLogger;
            var previousHandler = logger.logHandler;
            bool previousLogEnabled = logger.logEnabled;
            var previousFilter = logger.filterLogType;
            try
            {
                // Observe diagnostics before routing; forward each call once.
                logger.logHandler = new CaptureHandler(previousHandler, errors);
                logger.logEnabled = true;
                logger.filterLogType = LogType.Log;
                action();
            }
            finally
            {
                logger.logHandler = previousHandler;
                logger.logEnabled = previousLogEnabled;
                logger.filterLogType = previousFilter;
            }
            return errors;
        }

        // ------------------------------------------------------------------ installed objects

        /// <summary>Red on 1f41393e (assertion): the override rows come out -1 instead of the
        /// stored 3000 / 2000. Every row is the
        /// 6000.0.71f1 install's class-21 object (Native asset-state observation:
        /// builtin-material-state.json), with the shader its record references (`m_Shader`, as
        /// the Editor answers them: tests/projects/builtinresources).</summary>
        [Theory]
        [InlineData(Extra, 10301L, "Default-Particle", "Legacy Shaders/Particles/Alpha Blended Premultiply", 207L, -1)]
        [InlineData(Extra, 10302L, "Default-Diffuse", "Legacy Shaders/Diffuse", 7L, -1)]
        [InlineData(Extra, 10303L, "Default-Material", "Standard", 46L, -1)]
        [InlineData(Extra, 10304L, "Default-Skybox", "Skybox/Procedural", 106L, -1)]
        [InlineData(Extra, 10306L, "Default-Line", "Legacy Shaders/Particles/Alpha Blended Premultiply", 207L, -1)]
        [InlineData(Extra, 10308L, "Default-ParticleSystem", "Particles/Standard Unlit", 211L, 3000)]
        [InlineData(Extra, 10650L, "Default-Terrain-Diffuse", "Nature/Terrain/Diffuse", 10505L, -1)]
        [InlineData(Extra, 10651L, "Default-Terrain-Specular", "Nature/Terrain/Specular", 10620L, -1)]
        [InlineData(Extra, 10652L, "Default-Terrain-Standard", "Nature/Terrain/Standard", 10623L, -1)]
        [InlineData(Extra, 10754L, "Sprites-Default", "Sprites/Default", 10753L, -1)]
        [InlineData(Extra, 10758L, "Sprites-Mask", "Sprites/Mask", 10757L, -1)]
        [InlineData(Extra, 15302L, "SpatialMappingOcclusion", "VR/SpatialMapping/Occlusion", 15300L, 2000)]
        [InlineData(Extra, 15303L, "SpatialMappingWireframe", "VR/SpatialMapping/Wireframe", 15301L, 2000)]
        [InlineData(Default, 10756L, "FrameDebuggerRenderTargetDisplay", "Hidden/FrameDebuggerRenderTargetDisplay", 10755L, -1)]
        public void InstalledBuiltinMaterialsAreMadeWithTheirStoredRawQueue(string guid, long fileId, string name, string shader, long shaderFileId, int stored)
        {
            Builtin(guid, fileId, name, shader, shaderFileId, stored);
            var material = BuiltinShaders.Resolve(guid, fileId) as Material;
            Assert.NotNull(material);
            Assert.Equal(1, Asked(guid, fileId));
            Assert.Equal(stored, material.rawRenderQueue);
            Assert.Equal(name, material.name);
            Assert.Equal(shader, material.shader.name);
        }

        /// <summary>Red on c8b396025 (its built-in GUID was looked up as a project asset): a built-in material named by a reference (an
        /// imported model's Default-Material slot) reported an empty asset path once references
        /// remembered its location. Its path is its resource file's, as the Editor answers
        /// (tests/projects/modelimport `Materials/Cube_NoMat.mat0.asset`); the other file's
        /// object reports that file, also when it is made without a reference.</summary>
        [Fact]
        public void ABuiltinMaterialReportsItsResourceFileAsItsAssetPath()
        {
            Builtin(Extra, 10303, "Default-Material", "Standard", 46, -1);
            Builtin(Default, 10756, "FrameDebuggerRenderTargetDisplay", "Hidden/FrameDebuggerRenderTargetDisplay", 10755, -1);
            var referenced = AssetDatabaseRuntime.Load(Extra, 10303, typeof(Material));
            Assert.NotNull(referenced);
            Assert.Equal("Resources/unity_builtin_extra", UnityEditor.AssetDatabase.GetAssetPath(referenced));
            Assert.Equal("Resources/unity_builtin_extra", UnityEditor.AssetDatabase.GetAssetPath(referenced.GetInstanceID()));
            var direct = BuiltinShaders.Resolve(Default, 10756);
            Assert.NotNull(direct);
            Assert.Equal("Library/unity default resources", UnityEditor.AssetDatabase.GetAssetPath(direct));
            Assert.True(UnityEditor.AssetDatabase.TryGetGUIDAndLocalFileIdentifier(referenced, out var guid, out long fileId));
            Assert.Equal((Extra, 10303L), (guid, fileId));
        }

        /// <summary>Red on 1f41393e (assertion): Default-ParticleSystem's renderQueue is its
        /// shader's 2000, not its stored override 3000. -1 follows the shader (documented); the
        /// override does not, whatever the shader's queue. Both values are the install's (Native
        /// asset-state observation); the shader declarations are stand-ins.</summary>
        [Fact]
        public void NoStoredOverrideFollowsTheShaderAndAStoredOverrideDoesNot()
        {
            Builtin(Extra, 10303, "Default-Material", "Standard", 46, -1);
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            var plain = (Material)BuiltinShaders.Resolve(Extra, 10303);
            var particles = (Material)BuiltinShaders.Resolve(Extra, 10308);
            Assert.Equal(-1, plain.rawRenderQueue);
            Assert.Equal(plain.shader.renderQueue, plain.renderQueue);
            Assert.Equal(2000, particles.shader.renderQueue);
            Assert.Equal(3000, particles.rawRenderQueue);
            Assert.Equal(3000, particles.renderQueue);
        }

        /// <summary>A built-in Material takes its record's keywords and saved properties, as a
        /// project material does, not its shader's defaults: the record's form is the host's
        /// (binary type trees: saved properties as first/second pairs, scalars as text). The
        /// stored queue is the record's. Mechanism stand-in (the install's
        /// Default-Skybox stores the simple sun disk: tests/projects/lightingdatanan sun.png).</summary>
        [Fact]
        public void TheRecordsKeywordsAndSavedPropertiesAreTheMaterials()
        {
            Builtin(Extra, 10304, "Default-Skybox", "Skybox/Procedural", 106, 0, Record(Extra, "Default-Skybox", 106, "\"2500\"",
                ",\"m_ValidKeywords\":[\"_SUNDISK_SIMPLE\"],\"m_InvalidKeywords\":[],\"m_LightmapFlags\":\"5\",\"m_EnableInstancingVariants\":\"1\","
                + "\"m_SavedProperties\":{\"m_TexEnvs\":[],\"m_Ints\":[],"
                + "\"m_Floats\":[{\"first\":{\"name\":\"_SunDisk\"},\"second\":\"1\"},{\"first\":{\"name\":\"_Exposure\"},\"second\":\"1.3\"}],"
                + "\"m_Colors\":[{\"first\":{\"name\":\"_SkyTint\"},\"second\":{\"r\":\"0.5\",\"g\":\"0.25\",\"b\":\"0.5\",\"a\":\"1\"}}]}"));
            var material = (Material)BuiltinObjects.Get(Extra, 10304, "Default-Skybox");
            Assert.Equal("Default-Skybox", material.name);
            Assert.Equal("Skybox/Procedural", material.shader.name);
            Assert.Equal(new[] { "_SUNDISK_SIMPLE" }, material.shaderKeywords);
            Assert.Equal(1f, material.m_Floats[Shader.PropertyToID("_SunDisk")]);
            Assert.Equal(1.3f, material.m_Floats[Shader.PropertyToID("_Exposure")]);
            Assert.Equal(new Vector4(0.5f, 0.25f, 0.5f, 1f), material.m_Vectors[Shader.PropertyToID("_SkyTint")]);
            Assert.Equal(MaterialGlobalIlluminationFlags.RealtimeEmissive | MaterialGlobalIlluminationFlags.EmissiveIsBlack, material.globalIlluminationFlags);
            Assert.True(material.enableInstancing);
            Assert.Equal(2500, material.rawRenderQueue);
            Assert.Equal(1, Asked(Extra, 10304));
        }

        /// <summary>Red on 1f41393e (assertion): the host is never asked (Asked 0) and the raw
        /// queue is -1. During the load only the record is read: no shader declarations or passes
        /// are asked for (no first use of Shader.renderQueue), and the record call comes before
        /// any shader call; the value is in place when the material is handed out.</summary>
        [Fact]
        public void TheStoredQueueIsReadBeforeTheMaterialIsHandedOutWithoutAShaderQueueQuery()
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            var material = (Material)BuiltinObjects.Get(Extra, 10308, "Default-ParticleSystem");
            Assert.Equal(1, Asked(Extra, 10308));
            Assert.Equal("editor-resource " + Extra + " 10308", s_Calls[0]);
            Assert.DoesNotContain("shader-passes", s_Calls);
            Assert.Empty(m_Declared);
            Assert.Equal(3000, material.rawRenderQueue);
        }

        /// <summary>Red on 1f41393e (assertion: Asked 0). The material is made once; later
        /// references get the same object without asking again.</summary>
        [Fact]
        public void AMaterialMadeOnceIsHandedOutAgainWithoutAskingAgain()
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            var first = BuiltinShaders.Resolve(Extra, 10308);
            var second = BuiltinShaders.Resolve(Extra.ToUpperInvariant(), 10308);
            Assert.Same(first, second);
            Assert.Equal(1, Asked(Extra, 10308));
        }

        /// <summary>Red on 1f41393e (assertion): the shader setter's documented reset needs the
        /// stored override first (raw is -1 before and after there). Preserved: a shader change
        /// resets the built-in's override to the new shader's queue.</summary>
        [Fact]
        public void AShaderChangeStillResetsTheStoredOverride()
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            Builtin(Extra, 10303, "Default-Material", "Standard", 46, -1);
            var particles = (Material)BuiltinShaders.Resolve(Extra, 10308);
            Assert.Equal(3000, particles.rawRenderQueue);
            particles.shader = Shader.Find("Standard");
            Assert.Equal(-1, particles.rawRenderQueue);
        }

        // ------------------------------------------------------------------ failures

        /// <summary>Red on 1f41393e (assertion): a material is made with -1 although nothing was
        /// read. A record the host cannot read, of another name or class, without a built-in
        /// shader or with no 32-bit integer queue makes no material: an error names the object,
        /// nothing is cached and the next reference asks again. Stand-in answers (mechanism, not
        /// Unity data).</summary>
        [Theory]
        [InlineData(1, "no object 10308")]
        [InlineData(0, "{\"classId\":48,\"fields\":{\"m_Name\":\"Default-ParticleSystem\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-Particle\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":\"3000\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_CustomRenderQueue\":\"3000\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"}}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":\"3000.5\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":\"Transparent\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":\"4294967295\"}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":{}}}")]
        [InlineData(0, "{\"classId\":21,\"fields\":{\"m_Name\":\"Default-ParticleSystem\",\"m_Shader\":{\"fileID\":211,\"guid\":\"" + Extra + "\"},\"m_CustomRenderQueue\":null}}")]
        [InlineData(0, "{\"classId\":21}")]
        [InlineData(0, "null")]
        [InlineData(0, "[]")]
        [InlineData(0, "not json")]
        public void AnUnreadableRecordMakesNoMaterial(int status, string answer)
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, status, answer);
            Object material = null;
            var errors = Errors(() => material = BuiltinShaders.Resolve(Extra, 10308));
            Assert.Null(material);
            var error = Assert.Single(errors);
            Assert.Contains("built-in Material 'Default-ParticleSystem' ({fileID: 10308, guid: " + Extra + "})", error);
            Assert.Contains("its record could not be read", error);
            Assert.DoesNotContain(Keys(Objects).Cast<ValueTuple<string, long>>(), k => k == (Extra, 10308L));
            Errors(() => BuiltinShaders.Resolve(Extra, 10308));
            Assert.Equal(2, Asked(Extra, 10308));
        }

        /// <summary>Red on 1f41393e (assertion): the material is made with -1. Without a host the
        /// installed object cannot be read: no material, an error naming it.</summary>
        [Fact]
        public void WithoutAHostNoBuiltinMaterialIsMade()
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            Ready.SetValue(null, false);
            Object material = null;
            var errors = Errors(() => material = BuiltinShaders.Resolve(Extra, 10308));
            Assert.Null(material);
            var error = Assert.Single(errors);
            Assert.Contains("built-in Material 'Default-ParticleSystem' ({fileID: 10308, guid: " + Extra + "})", error);
            Assert.Empty(s_Calls);
        }

        // ------------------------------------------------------------------ preserved paths

        /// <summary>Red on 1f41393e (assertion): the copy's raw queue is -1 and it sorts at the
        /// replacement's 2001. The replacement copy (D1) keeps the built-in's stored override
        /// across the replacement shader exactly as it keeps any material's; ordering of custom
        /// queues under replacement stays unmeasured. A no-override built-in still follows the
        /// replacement (guard: passes on 1f41393e too).</summary>
        [Fact]
        public void TheReplacementCopyKeepsAStoredOverrideAndFollowsTheReplacementWithoutOne()
        {
            Builtin(Extra, 10308, "Default-ParticleSystem", "Particles/Standard Unlit", 211, 3000);
            Builtin(Extra, 10303, "Default-Material", "Standard", 46, -1);
            var replacement = Shader.Create("Tests/BuiltinMaterialQueue/Replacement", 2001);
            m_Owned.Add(replacement);
            var particles = (Material)BuiltinShaders.Resolve(Extra, 10308);
            var plain = (Material)BuiltinShaders.Resolve(Extra, 10303);
            var plainCopy = (Material)ReplacementMaterial.Invoke(null, new object[] { plain, replacement });
            Assert.Same(replacement, plainCopy.shader);
            Assert.Equal(-1, plainCopy.rawRenderQueue);
            Assert.Equal(2001, plainCopy.renderQueue);
            var copy = (Material)ReplacementMaterial.Invoke(null, new object[] { particles, replacement });
            Assert.Same(replacement, copy.shader);
            Assert.Equal(3000, copy.rawRenderQueue);
            Assert.Equal(3000, copy.renderQueue);
            Assert.Equal(3000, particles.rawRenderQueue);
        }

        /// <summary>Guard (passes on 1f41393e too): a saved Material is read by its own reader
        /// with its own stored queue; no built-in record is asked for it, even when its
        /// shader is a built-in one.</summary>
        [Fact]
        public void ASavedMaterialKeepsItsOwnReader()
        {
            Register(Extra, 211, "Particles/Standard Unlit", 48);
            var material = new Material();
            m_Owned.Add(material);
            material.ReadSerialized(TestYaml.DocumentBody(@"Material:
  m_Name: Saved
  m_Shader: {fileID: 211, guid: 0000000000000000f000000000000000, type: 0}
  m_CustomRenderQueue: 2450
"), new BuiltinReferences());
            Assert.Equal("Particles/Standard Unlit", material.shader.name);
            Assert.Equal(2450, material.rawRenderQueue);
            Assert.DoesNotContain(s_Calls, c => c.StartsWith("editor-resource", StringComparison.Ordinal));
        }

        [Fact]
        public void StandaloneBuiltinLineAndParticleMaterialsMatchUnityDefaults()
        {
            Register(Extra, 207, "Legacy Shaders/Particles/Alpha Blended Premultiply", 48);
            Register(Extra, 211, "Particles/Standard Unlit", 48);
            Register(Extra, 10753, "Sprites/Default", 48);
            var premul = Shader.Create("Legacy Shaders/Particles/Alpha Blended Premultiply", 3000);
            var stdUnlit = Shader.Create("Particles/Standard Unlit", 2000);
            var spritesDefault = Shader.Create("Sprites/Default", 3000);
            m_Owned.Add(premul);
            m_Owned.Add(stdUnlit);
            m_Owned.Add(spritesDefault);

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            ProjectInfo.IsAndroidPlayer = true;
            BuiltinSpriteData.ClearStandaloneMaterialCache();
            try
            {
                // Default-Line (10306) uses Legacy Shaders/Particles/Alpha Blended Premultiply
                // and leaves _MainTex unassigned (defaults to solid white in the shader).
                var line = BuiltinSpriteData.LoadMaterial(Extra, 10306, "Default-Line");
                Assert.NotNull(line);
                Assert.Equal("Default-Line", line.name);
                Assert.Equal("Legacy Shaders/Particles/Alpha Blended Premultiply", line.shader.name);
                Assert.Null(line.mainTexture);

                // Default-Particle (10301) uses the same premultiply shader with the soft particle texture.
                var particle = BuiltinSpriteData.LoadMaterial(Extra, 10301, "Default-Particle");
                Assert.NotNull(particle);
                Assert.Equal("Default-Particle", particle.name);
                Assert.Equal("Legacy Shaders/Particles/Alpha Blended Premultiply", particle.shader.name);
                Assert.NotNull(particle.mainTexture);

                // Default-ParticleSystem (10308) uses Particles/Standard Unlit in Transparent Fade mode.
                var particleSystem = BuiltinSpriteData.LoadMaterial(Extra, 10308, "Default-ParticleSystem");
                Assert.NotNull(particleSystem);
                Assert.Equal("Default-ParticleSystem", particleSystem.name);
                Assert.Equal("Particles/Standard Unlit", particleSystem.shader.name);
                Assert.Contains("_ALPHABLEND_ON", particleSystem.shaderKeywords);
                Assert.Equal(3000, particleSystem.renderQueue);
                Assert.Equal(2f, particleSystem.GetFloat("_Mode"));
                Assert.Equal(5f, particleSystem.GetFloat("_SrcBlend"));
                Assert.Equal(10f, particleSystem.GetFloat("_DstBlend"));
                Assert.Equal(0f, particleSystem.GetFloat("_ZWrite"));
                Assert.NotNull(particleSystem.mainTexture);

                // Control: Sprites-Default still resolves to Sprites/Default.
                var spriteMat = BuiltinSpriteData.LoadMaterial(Extra, 10754, "Sprites-Default");
                Assert.NotNull(spriteMat);
                Assert.Equal("Sprites/Default", spriteMat.shader.name);
            }
            finally
            {
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void StandaloneBuiltinMaterialFallsBackWhenPrimaryShaderMissingFromPackedBundle()
        {
            Register(Extra, 207, "Legacy Shaders/Particles/Alpha Blended Premultiply", 48);
            Register(Extra, 10753, "Sprites/Default", 48);
            var premul = Shader.Create("Legacy Shaders/Particles/Alpha Blended Premultiply", 3000);
            var spritesDefault = Shader.Create("Sprites/Default", 3000);
            m_Owned.Add(premul);
            m_Owned.Add(spritesDefault);

            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            var prevLookup = BuiltinShaders.PackedSourceLookup;
            ProjectInfo.IsAndroidPlayer = true;
            try
            {
                // When the primary built-in shader is absent from the packed bundle, fall back to
                // a bundled shader (`Sprites/Default`) rather than keeping an unbundled shell.
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                BuiltinShaders.PackedSourceLookup = name =>
                    name == "Sprites/Default" ? "Shader \"Sprites/Default\" { SubShader { Pass {} } }" : null;
                var fallback = BuiltinSpriteData.LoadMaterial(Extra, 10301, "Default-Particle");
                Assert.NotNull(fallback);
                Assert.Equal("Sprites/Default", fallback.shader.name);

                // Control: when the primary built-in shader IS present in the packed bundle, use it.
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                BuiltinShaders.PackedSourceLookup = name =>
                    name == "Legacy Shaders/Particles/Alpha Blended Premultiply"
                        ? "Shader \"Legacy Shaders/Particles/Alpha Blended Premultiply\" { SubShader { Pass {} } }"
                        : name == "Sprites/Default"
                            ? "Shader \"Sprites/Default\" { SubShader { Pass {} } }"
                            : null;
                var primary = BuiltinSpriteData.LoadMaterial(Extra, 10301, "Default-Particle");
                Assert.NotNull(primary);
                Assert.Equal("Legacy Shaders/Particles/Alpha Blended Premultiply", primary.shader.name);
            }
            finally
            {
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                BuiltinShaders.PackedSourceLookup = prevLookup;
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void LegacyZeroGuidBuiltinShaderReferenceResolvesToBuiltinShader()
        {
            Register(Extra, 203, "Legacy Shaders/Particles/Alpha Blended", 48);
            var alphaBlended = Shader.Create("Legacy Shaders/Particles/Alpha Blended", 3000);
            m_Owned.Add(alphaBlended);

            var material = new Material();
            m_Owned.Add(material);
            material.ReadSerialized(TestYaml.DocumentBody(@"Material:
  m_Name: LegacyParticleMat
  m_Shader: {fileID: 203, guid: 00000000000000000000000000000000, type: 0}
"), new BuiltinReferences());
            Assert.Equal("Legacy Shaders/Particles/Alpha Blended", material.shader.name);
            Assert.Null(material.UnresolvedShaderReference);

            // Control: an unknown zero-GUID fileID remains unresolved (falls back to ErrorShader).
            var unknown = new Material();
            m_Owned.Add(unknown);
            unknown.ReadSerialized(TestYaml.DocumentBody(@"Material:
  m_Name: UnknownZeroGuidMat
  m_Shader: {fileID: 999999, guid: 00000000000000000000000000000000, type: 0}
"), new BuiltinReferences());
            Assert.NotNull(unknown.UnresolvedShaderReference);
            Assert.Same(Shader.Find("Hidden/InternalErrorShader"), unknown.shader);
        }

        sealed class BuiltinReferences : IReferenceResolver
        {
            public Object Resolve(ObjectRef reference, Type expected) =>
                reference.Guid != null ? BuiltinShaders.Resolve(reference.Guid, reference.FileId) : null;
        }
    }
}
