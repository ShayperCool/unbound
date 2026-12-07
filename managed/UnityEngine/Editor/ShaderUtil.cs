using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using Unbound.Runtime;
using UnityEditor.AssetImporters;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Rendering;

namespace UnityEditor
{
    public sealed partial class ShaderUtil
    {
        /// <summary>Whether a pass of the shader's active SubShader declares procedural instancing
        /// (<c>#pragma instancing_options procedural:...</c>); no shader: ArgumentNullException
        /// (matches the Unity 6000.0.71f1 Editor, tests/projects/smallstubs shader.hasProceduralInstancing.*;
        /// unmeasured: a shader with several SubShaders). A shader whose passes Unbound cannot all
        /// read answers false, noticed.</summary>
        public static bool HasProceduralInstancing(Shader s)
        {
            if (s == null) throw new ArgumentNullException(nameof(s));
            return s.HasProceduralInstancingPass("ShaderUtil.HasProceduralInstancing");
        }

        /// <summary>Whether a pass of the shader's active SubShader supports GPU instancing
        /// (<c>#pragma multi_compile_instancing</c>, or a surface shader without <c>noinstancing</c>);
        /// no shader: ArgumentNullException (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/materialeditorfields instancing.*).</summary>
        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        internal static bool HasInstancing(Shader s)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.HasInstancing");
                return default;
            }
            if (s == null) throw new ArgumentNullException(nameof(s));
            return s.HasInstancingPass("ShaderUtil.HasInstancing");
        }

        /// <summary>Whether a pass of the shader's active SubShader requires the mesh tangent
        /// vertex channel; no shader: ArgumentNullException (matches the Unity 6000.0.71f1 Editor,
        /// tests/projects/terraintoolsstatic su.hasTan.*).</summary>
        [Unbound.ImplementedIn(Compat.EditorTerrainToolsStaticFamily)]
        internal static bool HasTangentChannel(Shader s)
        {
            if (!Compat.EditorTerrainToolsStaticMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.HasTangentChannel");
                return default;
            }
            if (s == null) throw new ArgumentNullException(nameof(s));
            return s.HasTangentChannelPass("ShaderUtil.HasTangentChannel");
        }

        /// <summary>True, as the Unity 6000.0.71f1 Editor answers on the measured GPU (tests/projects/smallstubs).</summary>
        [Unbound.EditorFaithful("true on the measured Linux GPU Editor (tests/projects/smallstubs shader.hardwareSupportsRectRenderTexture); the macOS Metal Editor's answer is unmeasured")]
        public static bool hardwareSupportsRectRenderTexture => true;

        [Unbound.EditorFaithful("true on the measured Linux GPU Editor (tests/projects/graphicscore su.npot.val); follows SystemInfo.npotSupport")]
        internal static bool hardwareSupportsFullNPOT => SystemInfo.npotSupport == NPOTSupport.Full;

        /// <summary>The raw graphics viewport rectangle tracked by <see cref="GfxStream"/>
        /// (Unity 6000.0.71f1, tests/projects/spriteeditorutils vp.*, savedRT.*).</summary>
        internal static Rect rawViewportRect
        {
            [Unbound.ImplementedIn(Compat.EditorSpriteUtilsFamily)]
            get
            {
                if (!Compat.EditorSpriteUtilsMeasured) { Stubs.NotImplemented("UnityEditor.ShaderUtil.rawViewportRect"); return default; }
                return GfxStream.EffectiveViewport();
            }
            [Unbound.ImplementedIn(Compat.EditorSpriteUtilsFamily)]
            set
            {
                if (!Compat.EditorSpriteUtilsMeasured) { Stubs.NotImplemented("UnityEditor.ShaderUtil.rawViewportRect"); return; }
                if (value.width > 0f && value.height > 0f)
                    GfxStream.Viewport(value);
                else
                    GfxStream.SetViewportStateOnly(value);
            }
        }

        /// <summary>The active raw graphics scissor rectangle tracked by <see cref="GfxStream"/>
        /// (zero when scissor testing is disabled; setting while disabled does not enable scissor;
        /// Unity 6000.0.71f1, tests/projects/spriteeditorutils scissor.*, savedRT.*).</summary>
        internal static Rect rawScissorRect
        {
            [Unbound.ImplementedIn(Compat.EditorSpriteUtilsFamily)]
            get
            {
                if (!Compat.EditorSpriteUtilsMeasured) { Stubs.NotImplemented("UnityEditor.ShaderUtil.rawScissorRect"); return default; }
                return GfxStream.Current.Scissor ?? default;
            }
            [Unbound.ImplementedIn(Compat.EditorSpriteUtilsFamily)]
            set
            {
                if (!Compat.EditorSpriteUtilsMeasured) { Stubs.NotImplemented("UnityEditor.ShaderUtil.rawScissorRect"); return; }
                if (GfxStream.Current.Scissor.HasValue && value.width > 0f && value.height > 0f)
                    GfxStream.Scissor(value);
            }
        }

        static bool s_AllowAsyncCompilation;

        /// <summary>Whether the Editor compiles shaders asynchronously (matches default false and
        /// round-trip in tests/projects/graphicscore su.async.*); Unbound compiles shaders synchronously
        /// on demand.</summary>
        public static bool allowAsyncCompilation
        {
            get => s_AllowAsyncCompilation;
            set
            {
                if (value) Stubs.Ignored("UnityEditor.ShaderUtil.allowAsyncCompilation", "async shader compilation is not simulated: Unbound compiles shaders synchronously on demand");
                s_AllowAsyncCompilation = value;
            }
        }

        /// <summary>Changes nothing Unbound answers: a pass compiled through CompilePass stays
        /// compiled (IsPassCompiled true after it); no shader: ArgumentNullException (matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/smallstubs shader.clearCachedData*).</summary>
        public static void ClearCachedData(Shader s)
        {
            if (s == null) throw new ArgumentNullException(nameof(s));
        }

        /// <summary>The pass variants compiled on request (CompilePass): a shader's pass with a set of
        /// keywords, compiled for every material of the shader with those keywords.</summary>
        static readonly HashSet<(Shader, int, string)> s_CompiledPasses = new HashSet<(Shader, int, string)>();

        /// <summary>The variant of a material's pass: its enabled keywords, sorted.</summary>
        static (Shader, int, string) Variant(Material material, int pass)
        {
            var keywords = (string[])material.shaderKeywords.Clone();
            Array.Sort(keywords, StringComparer.Ordinal);
            return (material.shader, pass, string.Join(" ", keywords));
        }

        /// <summary>Whether CompilePass compiled the material's pass variant (its shader's pass with
        /// the material's keywords, for any material with them); a pass the SubShader does not have
        /// logs Unity's error and answers false; no material: ArgumentNullException (matches the
        /// Unity 6000.0.71f1 Editor, tests/projects/smallstubs shader.isPassCompiled.*). A variant
        /// Unbound compiled for rendering but not on request answers false, noticed (the Editor's
        /// answer there is unmeasured).</summary>
        public static bool IsPassCompiled(Material material, int pass)
        {
            if (material == null) throw new ArgumentNullException(nameof(material));
            if (!ValidPass(material, pass)) return false;
            if (material.shader != null && s_CompiledPasses.Contains(Variant(material, pass))) return true;
            Stubs.Ignored("ShaderUtil.IsPassCompiled of a pass variant not compiled through ShaderUtil.CompilePass",
                "answers false for a variant not compiled on request; one the Editor compiled for rendering may answer true there (unmeasured)");
            return false;
        }

        /// <summary>Compiles the material's shader's pass (Unbound compiles its shaders itself: the
        /// pass then counts as compiled); a pass the SubShader does not have logs Unity's error
        /// (unmeasured for this call).</summary>
        public static void CompilePass(Material material, int pass, bool forceSync = false)
        {
            if (material == null) throw new ArgumentNullException(nameof(material));
            if (!ValidPass(material, pass) || material.shader == null) return;
            s_CompiledPasses.Add(Variant(material, pass));
        }

        static bool ValidPass(Material material, int pass)
        {
            int count = material.passCount;
            if (pass >= 0 && pass < count) return true;
            Debug.LogError($"Trying to access pass {pass}, but material '{material.name}' subshader (0) has only {count} valid passes.");
            return false;
        }

        /// <summary>Makes the shader findable by its name (Shader.Find); Unity's own C# binds it to
        /// the shader name registry, the shader not null.</summary>
        public static void RegisterShader(Shader shader)
        {
            UnityEngine.Object.ThrowIfNullArgument(shader, nameof(shader));
            Shader.Register(shader);
        }

        /// <summary>A shader from ShaderLab source, as a .shader asset would import: its declared
        /// name, render queue and properties (Unbound does not compile ShaderLab).</summary>
        public static Shader CreateShaderAsset(string source) => CreateShaderAsset(source, true);

        // A shader's properties, read as the shader answers them (out of range: its exception);
        // no shader: ArgumentNullException.

        public enum ShaderPropertyType
        {
            Color = 0,
            Vector = 1,
            Float = 2,
            Range = 3,
            TexEnv = 4,
            Int = 5,
        }

        static Shader Given(Shader s) => s ?? throw new ArgumentNullException(nameof(s));

        public static int GetPropertyCount(Shader s) => Given(s).GetPropertyCount();

        public static string GetPropertyDescription(Shader s, int propertyIdx) => Given(s).GetPropertyDescription(propertyIdx);

        public static string GetPropertyName(Shader s, int propertyIdx) => Given(s).GetPropertyName(propertyIdx);

        /// <summary>The runtime type of the property under the Editor's older names (Texture as
        /// TexEnv), value for value.</summary>
        public static ShaderPropertyType GetPropertyType(Shader s, int propertyIdx) => (ShaderPropertyType)Given(s).GetPropertyType(propertyIdx);

        /// <summary>A range property's default (0), minimum (1) or maximum (2).</summary>
        public static float GetRangeLimits(Shader s, int propertyIdx, int defminmax)
        {
            Given(s);
            if (defminmax < 0 || defminmax > 2) throw new ArgumentException("defminmax should be one of 0,1,2.");
            return defminmax > 0 ? s.GetPropertyRangeLimits(propertyIdx)[defminmax - 1] : s.GetPropertyDefaultFloatValue(propertyIdx);
        }

        public static TextureDimension GetTexDim(Shader s, int propertyIdx) => Given(s).GetPropertyTextureDimension(propertyIdx);

        public static bool IsShaderPropertyHidden(Shader s, int propertyIdx) => (Given(s).GetPropertyFlags(propertyIdx) & ShaderPropertyFlags.HideInInspector) != 0;

        public static bool IsShaderPropertyNonModifiableTexureProperty(Shader s, int propertyIdx) => (Given(s).GetPropertyFlags(propertyIdx) & ShaderPropertyFlags.NonModifiableTextureData) != 0;

        public static Shader CreateShaderAsset(string source, bool compileInitialShaderVariants)
        {
            if (source == null) throw new System.ArgumentNullException(nameof(source));
            var shader = Shader.Create(ShaderLab.Name(source) ?? "", ShaderLab.Queue(source));
            Fill(shader, source);
            return shader;
        }

        /// <summary>A shader an importer generates (Shader Graph): as from source, and its ShaderLab
        /// kept in <c>LibraryUnbound/GeneratedShaders</c> (includes made project paths), where the
        /// renderer finds it by name and compiles it like a <c>.shader</c> asset.</summary>
        public static Shader CreateShaderAsset(AssetImportContext context, string source, bool compileInitialShaderVariants)
        {
            if (source == null) throw new System.ArgumentNullException(nameof(source));
            GeneratedShaders.Write(context?.assetPath ?? "", source, ".shader", out string key);
            var shader = CreateShaderAsset(source, compileInitialShaderVariants);
            shader.m_SourceKey = key;
            return shader;
        }

        public static void UpdateShaderAsset(Shader shader, string source) => UpdateShaderAsset(shader, source, true);

        public static void UpdateShaderAsset(Shader shader, string source, bool compileInitialShaderVariants)
        {
            if (shader == null) throw new System.ArgumentNullException(nameof(shader));
            if (source == null) throw new System.ArgumentNullException(nameof(source));
            shader.m_Name = ShaderLab.Name(source) ?? shader.m_Name;
            shader.m_RenderQueue = ShaderLab.Queue(source);
            // Without a generated file the renderer knows the new source by its name only.
            SetSourceKey(shader, null);
            Fill(shader, source);
        }

        /// <summary>Gives a shader the name the renderer knows it by; materials that sent the
        /// earlier one send the new one.</summary>
        static void SetSourceKey(Shader shader, string key)
        {
            if (shader.m_SourceKey == key) return;
            shader.m_SourceKey = key;
            Shader.SourceKeysChanged();
        }

        public static void UpdateShaderAsset(AssetImportContext context, Shader shader, string source, bool compileInitialShaderVariants)
        {
            string key = null;
            if (source != null) GeneratedShaders.Write(context?.assetPath ?? "", source, ".shader", out key);
            UpdateShaderAsset(shader, source, compileInitialShaderVariants);
            SetSourceKey(shader, key);
        }

        static void Fill(Shader shader, string source)
        {
            shader.m_Properties.Clear();
            shader.m_Properties.AddRange(ShaderLab.Properties(source));
            ShaderLab.Editors(source, shader);
            shader.m_Fallback = ShaderLab.Fallback(source);
            shader.m_FallbackParsed = true;
            shader.m_SourceInstancing = ShaderLab.HasInstancing(source);
            shader.m_SourceTangentChannel = ShaderLab.HasTangentChannel(source);
            shader.PropertiesChanged();
            Shader.Register(shader);
        }

        /// <summary>
        /// A compute shader from source text, as an importer makes one (Shader Graph, the unified
        /// ray tracing shaders): the source is kept in <c>LibraryUnbound/GeneratedShaders</c>, its
        /// includes relative to the importing asset made project paths, and its kernels compile from
        /// there like a <c>.compute</c> asset's.
        /// </summary>
        public static ComputeShader CreateComputeShaderAsset(AssetImportContext context, string source)
        {
            if (source == null) throw new ArgumentNullException(nameof(source));
            var assetPath = context?.assetPath ?? "";
            var file = GeneratedShaders.Write(assetPath, source, ".compute");
            var name = assetPath.Length > 0 ? Path.GetFileNameWithoutExtension(assetPath) : "ComputeShader";
            return ComputeShader.FromFile(file, name, File.ReadAllText(file));
        }

        /// <summary>A ray tracing shader from source. The OpenGLCore device has no ray tracing
        /// (<see cref="SystemInfo.supportsRayTracingShaders"/> is false), so it exists to be
        /// referenced and is never dispatched.</summary>
        public static RayTracingShader CreateRayTracingShaderAsset(AssetImportContext context, string source)
        {
            if (source == null) throw new ArgumentNullException(nameof(source));
            var assetPath = context?.assetPath ?? "";
            GeneratedShaders.Write(assetPath, source, ".raytrace");
            return RayTracingShader.Create(assetPath.Length > 0 ? Path.GetFileNameWithoutExtension(assetPath) : "RayTracingShader");
        }

        const string NoMessages = "is not known: shaders compile when they first draw, so no compiler messages are reported";

        /// <summary>For unit tests without a native host: overrides fetching shader messages by file path.</summary>
        internal static Func<string, ShaderMessage[]> s_FetchShaderMessagesForTests;
        /// <summary>For unit tests without a native host: overrides fetching compute shader messages by file path.</summary>
        internal static Func<string, ShaderMessage[]> s_FetchComputeMessagesForTests;

        static ShaderMessage[] ParseMessagesJson(string json)
        {
            if (string.IsNullOrEmpty(json)) return Array.Empty<ShaderMessage>();
            using var doc = System.Text.Json.JsonDocument.Parse(json);
            if (doc.RootElement.ValueKind != System.Text.Json.JsonValueKind.Array) return Array.Empty<ShaderMessage>();
            int count = doc.RootElement.GetArrayLength();
            if (count == 0) return Array.Empty<ShaderMessage>();
            var list = new ShaderMessage[count];
            int i = 0;
            foreach (var elem in doc.RootElement.EnumerateArray())
            {
                string msg = elem.TryGetProperty("message", out var m) ? m.GetString() ?? "" : "";
                string details = elem.TryGetProperty("messageDetails", out var d) ? d.GetString() ?? "" : "";
                string file = elem.TryGetProperty("file", out var f) ? f.GetString() ?? "" : "";
                int line = elem.TryGetProperty("line", out var l) ? l.GetInt32() : 0;
                var platform = elem.TryGetProperty("platform", out var p) ? (ShaderCompilerPlatform)p.GetInt32() : ShaderCompilerPlatform.None;
                var severity = elem.TryGetProperty("severity", out var s) ? (ShaderCompilerMessageSeverity)s.GetInt32() : ShaderCompilerMessageSeverity.Error;
                list[i++] = new ShaderMessage(msg, details, file, line, platform, severity);
            }
            return list;
        }

        static ShaderMessage[] EnsureShaderMessages(Shader s)
        {
            if (s.m_MessagesCleared) return s.m_CachedMessages ?? Array.Empty<ShaderMessage>();
            if (s.m_MessagesLoaded) return s.m_CachedMessages ?? Array.Empty<ShaderMessage>();
            ShaderMessage[] fetched = Array.Empty<ShaderMessage>();
            if (!string.IsNullOrEmpty(s.m_AssetFile))
            {
                if (s_FetchShaderMessagesForTests != null)
                {
                    fetched = s_FetchShaderMessagesForTests(s.m_AssetFile) ?? Array.Empty<ShaderMessage>();
                }
                else if (Native.IsReady)
                {
                    try
                    {
                        var json = Native.Call("shader-messages", "{\"file\":" + System.Text.Json.JsonSerializer.Serialize(s.m_AssetFile) + "}");
                        fetched = ParseMessagesJson(json);
                    }
                    catch (Exception)
                    {
                        fetched = Array.Empty<ShaderMessage>();
                    }
                }
            }
            s.m_CachedMessages = fetched;
            s.m_MessagesLoaded = true;
            return fetched;
        }

        static ShaderMessage[] EnsureComputeMessages(ComputeShader s)
        {
            if (s.m_MessagesLoaded) return s.m_CachedMessages ?? Array.Empty<ShaderMessage>();
            ShaderMessage[] fetched = Array.Empty<ShaderMessage>();
            if (!string.IsNullOrEmpty(s.m_File))
            {
                if (s_FetchComputeMessagesForTests != null)
                {
                    fetched = s_FetchComputeMessagesForTests(s.m_File) ?? Array.Empty<ShaderMessage>();
                }
                else if (Native.IsReady)
                {
                    try
                    {
                        var json = Native.Call("compute-messages", "{\"file\":" + System.Text.Json.JsonSerializer.Serialize(s.m_File) + "}");
                        fetched = ParseMessagesJson(json);
                    }
                    catch (Exception)
                    {
                        fetched = Array.Empty<ShaderMessage>();
                    }
                }
            }
            s.m_CachedMessages = fetched;
            s.m_MessagesLoaded = true;
            return fetched;
        }

        static Shader RequireShader(Shader s, string paramName, string api)
        {
            if (s == null) throw new ArgumentNullException(paramName);
            if (!MainThreadCheck.Allowed) MainThreadCheck.Throw(api);
            return s;
        }

        static ComputeShader RequireCompute(ComputeShader s, string paramName, string api)
        {
            if (s == null) throw new ArgumentNullException(paramName);
            if (!MainThreadCheck.Allowed) MainThreadCheck.Throw(api);
            return s;
        }

        static RayTracingShader RequireRayTracing(RayTracingShader s, string paramName, string api)
        {
            if (s == null) throw new ArgumentNullException(paramName);
            if (!MainThreadCheck.Allowed) MainThreadCheck.Throw(api);
            return s;
        }

        [Unbound.ImplementedIn(Compat.ImporterReimportFamily)]
        internal static void FetchCachedMessages(Shader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.FetchCachedMessages");
                return;
            }
            RequireShader(s, nameof(s), "FetchCachedMessages");
            EnsureShaderMessages(s);
        }

        public static int GetShaderMessageCount(Shader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                if (!ScriptedImports.Importing) Stubs.Ignored("ShaderUtil.GetShaderMessageCount", NoMessages);
                return 0;
            }
            RequireShader(s, nameof(s), "GetShaderMessageCount");
            return EnsureShaderMessages(s).Length;
        }

        public static ShaderMessage[] GetShaderMessages(Shader s) =>
            Compat.ImporterReimportMeasured
                ? GetShaderMessages(s, ShaderCompilerPlatform.None)
                : UnmeasuredShaderMessages();

        static ShaderMessage[] UnmeasuredShaderMessages()
        {
            if (!ScriptedImports.Importing) Stubs.Ignored("ShaderUtil.GetShaderMessages", NoMessages);
            return Array.Empty<ShaderMessage>();
        }

        public static ShaderMessage[] GetShaderMessages(Shader s, ShaderCompilerPlatform platform)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                if (!ScriptedImports.Importing) Stubs.Ignored("ShaderUtil.GetShaderMessages", NoMessages);
                return Array.Empty<ShaderMessage>();
            }
            RequireShader(s, nameof(s), "GetShaderMessages");
            var all = EnsureShaderMessages(s);
            if (all.Length == 0) return Array.Empty<ShaderMessage>();
            if (platform == ShaderCompilerPlatform.None)
            {
                var copy = new ShaderMessage[all.Length];
                Array.Copy(all, copy, all.Length);
                return copy;
            }
            int matched = 0;
            for (int i = 0; i < all.Length; i++)
                if (all[i].platform == platform) matched++;
            if (matched == 0) return Array.Empty<ShaderMessage>();
            var filtered = new ShaderMessage[matched];
            int k = 0;
            for (int i = 0; i < all.Length; i++)
                if (all[i].platform == platform) filtered[k++] = all[i];
            return filtered;
        }

        public static void ClearShaderMessages(Shader s)
        {
            if (!Compat.ImporterReimportMeasured) return;
            RequireShader(s, nameof(s), "ClearShaderMessages");
            s.m_CachedMessages = Array.Empty<ShaderMessage>();
            s.m_MessagesLoaded = true;
            s.m_MessagesCleared = true;
        }

        public static int GetComputeShaderMessageCount(ComputeShader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                Stubs.Ignored("ShaderUtil.GetComputeShaderMessageCount", NoMessages);
                return 0;
            }
            RequireCompute(s, nameof(s), "GetComputeShaderMessageCount");
            return EnsureComputeMessages(s).Length;
        }

        public static ShaderMessage[] GetComputeShaderMessages(ComputeShader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                Stubs.Ignored("ShaderUtil.GetComputeShaderMessages", NoMessages);
                return Array.Empty<ShaderMessage>();
            }
            RequireCompute(s, nameof(s), "GetComputeShaderMessages");
            var all = EnsureComputeMessages(s);
            if (all.Length == 0) return Array.Empty<ShaderMessage>();
            var copy = new ShaderMessage[all.Length];
            Array.Copy(all, copy, all.Length);
            return copy;
        }

        public static int GetRayTracingShaderMessageCount(RayTracingShader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                Stubs.Ignored("ShaderUtil.GetRayTracingShaderMessageCount", NoMessages);
                return 0;
            }
            RequireRayTracing(s, nameof(s), "GetRayTracingShaderMessageCount");
            return 0;
        }

        public static ShaderMessage[] GetRayTracingShaderMessages(RayTracingShader s)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                Stubs.Ignored("ShaderUtil.GetRayTracingShaderMessages", NoMessages);
                return Array.Empty<ShaderMessage>();
            }
            RequireRayTracing(s, nameof(s), "GetRayTracingShaderMessages");
            return Array.Empty<ShaderMessage>();
        }

        public static bool ShaderHasError(Shader shader)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                if (!ScriptedImports.Importing) Stubs.Ignored("ShaderUtil.ShaderHasError", NoMessages);
                return false;
            }
            RequireShader(shader, nameof(shader), "ShaderHasError");
            var msgs = EnsureShaderMessages(shader);
            for (int i = 0; i < msgs.Length; i++)
                if (msgs[i].severity == ShaderCompilerMessageSeverity.Error) return true;
            return false;
        }

        public static bool ShaderHasWarnings(Shader shader)
        {
            if (!Compat.ImporterReimportMeasured)
            {
                if (!ScriptedImports.Importing) Stubs.Ignored("ShaderUtil.ShaderHasWarnings", NoMessages);
                return false;
            }
            RequireShader(shader, nameof(shader), "ShaderHasWarnings");
            var msgs = EnsureShaderMessages(shader);
            for (int i = 0; i < msgs.Length; i++)
                if (msgs[i].severity == ShaderCompilerMessageSeverity.Warning) return true;
            return false;
        }

        [global::System.@ObsoleteAttribute("ClearShaderErrors has been deprecated. Use ClearShaderMessages instead (UnityUpgradable) -> ClearShaderMessages(*)")]
        public static void ClearShaderErrors(Shader s) => ClearShaderMessages(s);

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        public static string GetCustomEditorForRenderPipeline(Shader shader, string renderPipelineType)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.GetCustomEditorForRenderPipeline");
                return default;
            }
            if (shader == null) return null;
            shader.Internal_GetCustomEditorForRenderPipeline(renderPipelineType, out var rpEditor);
            return string.IsNullOrEmpty(rpEditor) ? null : rpEditor;
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        public static string GetCustomEditorForRenderPipeline(Shader shader, Type renderPipelineType)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.GetCustomEditorForRenderPipeline");
                return default;
            }
            return GetCustomEditorForRenderPipeline(shader, renderPipelineType?.FullName);
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        public static string GetCurrentCustomEditor(Shader shader)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.GetCurrentCustomEditor");
                return default;
            }
            if (shader == null) return null;
            var rpEditor = GetCustomEditorForRenderPipeline(shader, GraphicsSettings.currentRenderPipeline?.GetType());
            return string.IsNullOrEmpty(rpEditor) ? shader.customEditor : rpEditor;
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        internal static string[] GetMaterialPropertyNames(UnityEngine.Object[] mats)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.ShaderUtil.GetMaterialPropertyNames");
                return Array.Empty<string>();
            }
            if (mats == null || mats.Length == 0 || mats[0] is not Material first || first.shader == null)
                return Array.Empty<string>();
            int count = first.shader.GetPropertyCount();
            var names = new string[count];
            for (int i = 0; i < count; i++) names[i] = first.shader.GetPropertyName(i);
            return names;
        }

        public static ShaderData GetShaderData(Shader shader) => new ShaderData(shader);

        public static ShaderInfo GetShaderInfo(Shader shader)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            return new ShaderInfo
            {
                m_Name = shader.name ?? "",
                m_Supported = shader.isSupported,
                m_HasErrors = ShaderHasError(shader),
                m_HasWarnings = ShaderHasWarnings(shader),
            };
        }

        public static ShaderInfo[] GetAllShaderInfo()
        {
            Stubs.Ignored("ShaderUtil.GetAllShaderInfo", "m_HasErrors and m_HasWarnings are not populated by GetAllShaderInfo; reported as false");
            var seen = new HashSet<string>(StringComparer.Ordinal);
            var list = new List<ShaderInfo>();
            foreach (var name in ShaderDeclarations.AllShaderNames())
            {
                if (string.IsNullOrEmpty(name) || !seen.Add(name)) continue;
                list.Add(new ShaderInfo { m_Name = name, m_Supported = true, m_HasErrors = false, m_HasWarnings = false });
            }
            foreach (var shader in Resources.FindObjectsOfTypeAll<Shader>())
            {
                if (shader == null || shader.m_Variant || string.IsNullOrEmpty(shader.name) || !seen.Add(shader.name)) continue;
                // Measured on Unity 6000.0.71f1 (tests/projects/shaderrenderqueue errorShader.allShaderInfo.supported):
                // GetAllShaderInfo reports supported == true for Hidden/InternalErrorShader while
                // Shader.isSupported and GetShaderInfo.supported report false.
                bool supported = (Compat.ShaderSubShaderSelectionMeasured
                    && string.Equals(shader.name, "Hidden/InternalErrorShader", StringComparison.Ordinal))
                    || shader.isSupported;
                list.Add(new ShaderInfo
                {
                    m_Name = shader.name,
                    m_Supported = supported,
                    m_HasErrors = false,
                    m_HasWarnings = false,
                });
            }
            return list.ToArray();
        }

        static void WarnUnknownSubShaders(ShaderDeclarations d, string api, string answer)
        {
            if (!d.SubShadersKnown && !d.ReasonLogged)
                Stubs.Ignored(api, $"shader SubShader declarations are not known; {answer}");
        }

        internal static int GetShaderActiveSubshaderIndex(Shader shader)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            WarnUnknownSubShaders(d, "ShaderUtil.GetShaderActiveSubshaderIndex", "returns 0");
            int idx = shader.ActiveSubShaderIndex("ShaderUtil.GetShaderActiveSubshaderIndex", "returns 0");
            return idx >= 0 ? idx : 0;
        }

        internal static int GetShaderSubshaderCount(Shader shader)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            return shader.subshaderCount;
        }

        internal static int GetShaderSerializedSubshaderCount(Shader shader)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (d.SerializedSubShaderCount is int sc) return sc;
            if (d.SubShadersKnown) return d.SerializedSubShaders.Count > 0 ? d.SerializedSubShaders.Count : d.SubShaders.Count;
            Stubs.Ignored("ShaderUtil.GetShaderSerializedSubshaderCount", "returns subshaderCount for a shader whose serialized SubShaders are not known");
            return shader.subshaderCount;
        }

        internal static int GetShaderTotalPassCount(Shader shader, int subShaderIndex)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.GetShaderTotalPassCount", "falls back to shader.passCount for subshader 0");
                return subShaderIndex == 0 ? shader.passCount : 0;
            }
            return subShaderIndex >= 0 && subShaderIndex < d.SubShaders.Count ? d.SubShaders[subShaderIndex].Passes.Count : 0;
        }

        internal static int GetSubshaderLOD(Shader shader, int subShaderIndex)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (d.SubShadersKnown)
            {
                if (subShaderIndex < 0 || subShaderIndex >= d.SubShaders.Count) return 0;
                if (d.SubShaders[subShaderIndex].Lod is int lod) return lod;
            }
            Stubs.Ignored("ShaderUtil.GetSubshaderLOD", "returns 0 for a shader whose SubShader LOD is not known");
            return 0;
        }

        internal static bool IsGrabPass(Shader shader, int subShaderIndex, int passId)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.IsGrabPass", "returns false");
                return false;
            }
            if (subShaderIndex < 0 || subShaderIndex >= d.SubShaders.Count) return false;
            var grabs = d.SubShaders[subShaderIndex].IsGrabPass;
            return passId >= 0 && passId < grabs.Count && grabs[passId];
        }

        internal static string GetShaderPassName(Shader shader, int subShaderIndex, int passId)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.GetShaderPassName", "returns empty string");
                return "";
            }
            if (subShaderIndex < 0 || subShaderIndex >= d.SubShaders.Count) return "";
            var names = d.SubShaders[subShaderIndex].PassNames;
            return passId >= 0 && passId < names.Count ? (names[passId] ?? "") : "";
        }

        internal static string GetShaderPassSourceCode(Shader shader, int subShaderIndex, int passId)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.GetShaderPassSourceCode", "returns empty string");
                return "";
            }
            if (subShaderIndex < 0 || subShaderIndex >= d.SubShaders.Count) return "";
            var sub = d.SubShaders[subShaderIndex];
            if (passId < 0 || passId >= sub.SourceCodes.Count) return "";
            var src = sub.SourceCodes[passId];
            if (src != null) return src;
            bool isGrab = passId < sub.IsGrabPass.Count && sub.IsGrabPass[passId];
            if (!isGrab)
                Stubs.Ignored("ShaderUtil.GetShaderPassSourceCode", "source code is not available for this pass (built-in, surface, fixed-function, or GLSL); returns empty string");
            return "";
        }

        internal static int FindSerializedSubShaderTagValue(Shader shader, int subShaderIndex, int tagName)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SerializedSubShadersKnown)
            {
                if (!d.ReasonLogged)
                    Stubs.Ignored("ShaderUtil.FindSerializedSubShaderTagValue", "serialized SubShader declarations are not known; returns 0");
                return 0;
            }
            var list = d.SerializedSubShaders;
            if (subShaderIndex < 0 || subShaderIndex >= list.Count) return 0;
            var value = ShaderDeclarations.Tag(list[subShaderIndex].Tags, Shader.IDToTag(tagName));
            return value != null ? Shader.TagToID(value) : 0;
        }

        internal static int FindPassTagValue(Shader shader, int subShaderIndex, int passIndex, int tagName)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            var d = ShaderDeclarations.Of(shader);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.FindPassTagValue", "returns 0");
                return 0;
            }
            if (subShaderIndex < 0 || subShaderIndex >= d.SubShaders.Count) return 0;
            var sub = d.SubShaders[subShaderIndex];
            if (passIndex < 0 || passIndex >= sub.Passes.Count) return 0;
            string tagKey = Shader.IDToTag(tagName);
            // In Unity 6000.0 (tests/projects/graphicsrest sdata.multi.p1), GrabPass does not expose the synthesized LightMode="GrabPass" tag in ShaderData.Pass.FindTagValue.
            if (passIndex < sub.IsGrabPass.Count && sub.IsGrabPass[passIndex]
                && string.Equals(tagKey, "LightMode", StringComparison.OrdinalIgnoreCase))
                return 0;
            var value = ShaderDeclarations.Tag(sub.Passes[passIndex], tagKey);
            return value != null ? Shader.TagToID(value) : 0;
        }

        static byte StageMaskOf(ShaderType shaderType) => shaderType switch
        {
            ShaderType.Vertex => 1 << 0,
            ShaderType.Fragment => 1 << 1,
            ShaderType.Geometry => 1 << 2,
            ShaderType.Hull => 1 << 3,
            ShaderType.Domain => 1 << 4,
            ShaderType.RayTracing => 1 << 5,
            _ => 0,
        };

        internal static bool PassHasShaderStage(Shader s, int subshaderIndex, int passIndex, ShaderType shaderType)
        {
            if (s == null) throw new ArgumentNullException(nameof(s));
            var d = ShaderDeclarations.Of(s);
            if (!d.SubShadersKnown)
            {
                WarnUnknownSubShaders(d, "ShaderUtil.PassHasShaderStage", "returns false");
                return false;
            }
            if (subshaderIndex < 0 || subshaderIndex >= d.SubShaders.Count) return false;
            var sub = d.SubShaders[subshaderIndex];
            if (passIndex < 0 || passIndex >= sub.Stages.Count) return false;
            if (sub.Stages[passIndex] is byte mask) return (mask & StageMaskOf(shaderType)) != 0;
            Stubs.Ignored("ShaderUtil.PassHasShaderStage", "stage metadata is not known for this pass (built-in, surface, fixed-function, or GLSL pass); answers false");
            return false;
        }

        static bool TryGetPassStageKeywords(Shader s, in PassIdentifier passIdentifier, out (string Name, byte StageMask)[] keywords, out byte passStages, string api)
        {
            keywords = null;
            passStages = 0;
            if (s == null) return false;
            var d = ShaderDeclarations.Of(s);
            if (!d.SerializedSubShadersKnown)
            {
                if (!d.ReasonLogged)
                    Stubs.Ignored(api, "shader serialized SubShader declarations are not known; answers empty/false");
                return false;
            }
            int subIdx = (int)passIdentifier.SubshaderIndex;
            int passIdx = (int)passIdentifier.PassIndex;
            // PassIdentifier.SubshaderIndex indexes only the shader's own serialized SubShaders (Fallback SubShaders are not indexed: tests/projects/graphicsrest passkw.fallback, edge.getKw0/edge.getKw1).
            if (subIdx < 0 || subIdx >= d.SerializedSubShaders.Count)
                return false;
            var sub = d.SerializedSubShaders[subIdx];
            if (passIdx < 0 || passIdx >= sub.Passes.Count) return false;
            passStages = passIdx < sub.Stages.Count && sub.Stages[passIdx] is byte st ? st : (byte)0x7F;
            if (passIdx < sub.StageKeywords.Count && sub.StageKeywords[passIdx] != null)
            {
                keywords = sub.StageKeywords[passIdx];
                return true;
            }
            Stubs.Ignored(api, "per-pass stage keywords are not known for this pass (built-in, surface, fixed-function, or GLSL); answers empty/false");
            return false;
        }

        static bool KeywordMatchesStage(byte kwMask, byte passStages, ShaderType? filterStage)
        {
            if (filterStage is not ShaderType st) return (kwMask & passStages) != 0;
            byte bit = StageMaskOf(st);
            if (bit == 0 || (passStages & bit) == 0) return false;
            return (kwMask & bit) != 0;
        }

        public static bool PassHasKeyword(Shader s, in PassIdentifier passIdentifier, in LocalKeyword keyword) =>
            PassHasKeywordCore(s, passIdentifier, keyword.m_Index, null, "ShaderUtil.PassHasKeyword");

        public static bool PassHasKeyword(Shader s, in PassIdentifier passIdentifier, in LocalKeyword keyword, ShaderType shaderType) =>
            PassHasKeywordCore(s, passIdentifier, keyword.m_Index, shaderType, "ShaderUtil.PassHasKeyword");

        public static bool PassHasKeyword(Shader s, in PassIdentifier passIdentifier, in LocalKeyword keyword, ShaderType shaderType, ShaderCompilerPlatform shaderCompilerPlatform)
        {
            Stubs.Ignored("ShaderUtil.PassHasKeyword(ShaderCompilerPlatform)", "per-compiler-platform filtering is not distinct; answers from the shader's declared stage keywords");
            return PassHasKeywordCore(s, passIdentifier, keyword.m_Index, shaderType, "ShaderUtil.PassHasKeyword");
        }

        static bool PassHasKeywordCore(Shader s, in PassIdentifier passIdentifier, uint keywordIndex, ShaderType? filterStage, string api)
        {
            if (!TryGetPassStageKeywords(s, passIdentifier, out var kws, out var passStages, api)) return false;
            var d = ShaderDeclarations.Of(s);
            if (!d.KeywordsKnown || keywordIndex >= (uint)d.Keywords.Count) return false;
            string name = d.Keywords[(int)keywordIndex].Name;
            // Unity's 4 built-in stereo keywords occupy indices 0..3 of every shader's keywordSpace and are active on non-grab passes.
            if (keywordIndex < 4 && passStages != 0)
                return filterStage == null || (passStages & StageMaskOf(filterStage.Value)) != 0;
            foreach (var (kwName, mask) in kws)
                if (kwName == name && KeywordMatchesStage(mask, passStages, filterStage)) return true;
            return false;
        }

        public static LocalKeyword[] GetPassKeywords(Shader s, in PassIdentifier passIdentifier) =>
            GetPassKeywordsCore(s, passIdentifier, null, "ShaderUtil.GetPassKeywords");

        public static LocalKeyword[] GetPassKeywords(Shader s, in PassIdentifier passIdentifier, ShaderType shaderType) =>
            GetPassKeywordsCore(s, passIdentifier, shaderType, "ShaderUtil.GetPassKeywords");

        public static LocalKeyword[] GetPassKeywords(Shader s, in PassIdentifier passIdentifier, ShaderType shaderType, ShaderCompilerPlatform shaderCompilerPlatform)
        {
            Stubs.Ignored("ShaderUtil.GetPassKeywords(ShaderCompilerPlatform)", "per-compiler-platform filtering is not distinct; answers from the shader's declared stage keywords");
            return GetPassKeywordsCore(s, passIdentifier, shaderType, "ShaderUtil.GetPassKeywords");
        }

        static LocalKeyword[] GetPassKeywordsCore(Shader s, in PassIdentifier passIdentifier, ShaderType? filterStage, string api)
        {
            if (!TryGetPassStageKeywords(s, passIdentifier, out var kws, out var passStages, api)) return Array.Empty<LocalKeyword>();
            var d = ShaderDeclarations.Of(s);
            if (!d.KeywordsKnown) return Array.Empty<LocalKeyword>();
            var space = s.keywordSpace;
            var result = new List<LocalKeyword>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            if (passStages != 0 && (filterStage == null || (passStages & StageMaskOf(filterStage.Value)) != 0))
            {
                for (int i = 0; i < Math.Min(4, d.Keywords.Count); i++)
                {
                    if (seen.Add(d.Keywords[i].Name))
                        result.Add(new LocalKeyword(space, d.Keywords[i].Name, i));
                }
            }
            foreach (var (kwName, mask) in kws)
            {
                if (!KeywordMatchesStage(mask, passStages, filterStage)) continue;
                int idx = d.IndexOf(kwName);
                if (idx >= 0 && seen.Add(kwName))
                    result.Add(new LocalKeyword(space, kwName, idx));
            }
            return result.ToArray();
        }
    }

    /// <summary>Default textures of a shader's texture properties, which materials made with it
    /// start with (Shader Graph sets them from its graph).</summary>
    public sealed partial class EditorMaterialUtility
    {
        static bool s_DisableApplyMaterialPropertyDrawers;

        internal static bool disableApplyMaterialPropertyDrawers
        {
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            get
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorMaterialUtility.disableApplyMaterialPropertyDrawers");
                    return default;
                }
                return s_DisableApplyMaterialPropertyDrawers;
            }
            [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
            set
            {
                if (!Compat.EditorMaterialEditorMeasured)
                {
                    Stubs.NotImplemented("UnityEditor.EditorMaterialUtility.disableApplyMaterialPropertyDrawers");
                    return;
                }
                s_DisableApplyMaterialPropertyDrawers = value;
            }
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        internal static Texture GetShaderDefaultTexture(Shader shader, string name)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorMaterialUtility.GetShaderDefaultTexture");
                return default;
            }
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            if (string.IsNullOrEmpty(name)) return null;
            shader.ImportedTextures();
            return shader.m_DefaultTextures.TryGetValue(name, out var tex) && tex != null ? tex : null;
        }

        [Unbound.ImplementedIn(Compat.EditorMaterialEditorFamily)]
        public static void ResetDefaultTextures(Material material, bool overrideSetTextures)
        {
            if (!Compat.EditorMaterialEditorMeasured)
            {
                Stubs.NotImplemented("UnityEditor.EditorMaterialUtility.ResetDefaultTextures");
                return;
            }
            if (material == null) throw new ArgumentNullException(nameof(material));
            var shader = material.shader;
            if (shader == null) return;
            shader.ImportedTextures();
            int count = shader.GetPropertyCount();
            for (int i = 0; i < count; i++)
            {
                if (shader.GetPropertyType(i) != UnityEngine.Rendering.ShaderPropertyType.Texture) continue;
                string propName = shader.GetPropertyName(i);
                if (!shader.m_DefaultTextures.TryGetValue(propName, out var defTex) || defTex == null) continue;
                if (overrideSetTextures || material.GetTexture(propName) == null)
                    material.SetTexture(propName, defTex);
            }
        }

        public static void SetShaderDefaults(Shader shader, string[] name, Texture[] textures) => Set(shader, name, textures, false);

        public static void SetShaderNonModifiableDefaults(Shader shader, string[] name, Texture[] textures) => Set(shader, name, textures, true);

        static void Set(Shader shader, string[] names, Texture[] textures, bool nonModifiable)
        {
            if (shader == null) throw new ArgumentNullException(nameof(shader));
            if (names == null || textures == null) return;
            if (names.Length != textures.Length) throw new ArgumentException("The names and textures arrays must have the same length.");
            shader.ImportedTextures();
            var into = nonModifiable ? shader.m_NonModifiableTextures : shader.m_DefaultTextures;
            var other = nonModifiable ? shader.m_DefaultTextures : shader.m_NonModifiableTextures;
            for (int i = 0; i < names.Length; i++)
            {
                if (string.IsNullOrEmpty(names[i])) continue;
                into[names[i]] = textures[i];
                other.Remove(names[i]);
            }
        }
    }
}

namespace UnityEngine.Rendering
{
    [global::UnityEngine.Rendering.@RayTracingShaderHelpURLAttribute] public sealed partial class RayTracingShader : Object
    {
        RayTracingShader() { }

        internal static RayTracingShader Create(string name)
        {
            using (ObjectRegistry.AsAssets())
                return new RayTracingShader { m_Name = name, IsPersistentAsset = true };
        }
    }
}

namespace Unbound.Runtime
{
    /// <summary>Shader sources importers generate, written where the shader compiler reads files:
    /// <c>LibraryUnbound/GeneratedShaders/&lt;hash&gt;&lt;extension&gt;</c>.</summary>
    internal static class GeneratedShaders
    {
        static readonly Regex s_Include = new Regex(@"^([ \t]*#[ \t]*include(?:_with_pragmas)?[ \t]+"")([^""]+)("")", RegexOptions.Multiline);

        /// <summary>The format of the files written: part of every file's name, so a change of
        /// what they hold never reads an older file (2: ShaderLab files declare their key).</summary>
        const string FormatVersion = "2";


        internal static string Write(string assetPath, string source, string extension) => Write(assetPath, source, extension, out _);

        /// <summary>Writes a generated source (includes made project paths) under a name of its
        /// asset's path and its text. A ShaderLab source's file declares its name with that
        /// hash joined (<paramref name="key"/>; null for other sources), which is the name the
        /// renderer knows the shader by (Shader.m_SourceKey): Unity draws each asset's own
        /// shader, also when two generated shaders share a name (graphs of one file name in
        /// different folders, a graph's earlier versions left here).</summary>
        internal static string Write(string assetPath, string source, string extension, out string key)
        {
            var text = AnchorIncludes(assetPath, source);
            string hash;
            using (var sha = SHA1.Create())
                hash = Convert.ToHexString(sha.ComputeHash(Encoding.UTF8.GetBytes(FormatVersion + "\n" + assetPath + "\n" + text))).ToLowerInvariant();
            key = null;
            if (extension == ".shader" && ShaderLab.Name(text) is string name)
            {
                key = name + Shader.SourceKeySeparator + hash.Substring(0, Shader.SourceKeyLength);
                text = ShaderLab.Renamed(text, key);
            }
            var dir = UnityEngine.ProjectInfo.UnboundPath("GeneratedShaders");
            Directory.CreateDirectory(dir);
            var file = Path.Combine(dir, hash + extension);
            if (!File.Exists(file)) File.WriteAllText(file, text);
            return file;
        }

        /// <summary>Includes the asset names relative to its own folder, made project paths
        /// (<c>Assets/...</c>, <c>Packages/...</c>): the generated file lives elsewhere.</summary>
        static string AnchorIncludes(string assetPath, string source)
        {
            var folder = Path.GetDirectoryName(assetPath.Replace('\\', '/'))?.Replace('\\', '/');
            if (string.IsNullOrEmpty(folder)) return source;
            return s_Include.Replace(source, m =>
            {
                var name = m.Groups[2].Value.Replace('\\', '/');
                if (name.StartsWith("Assets/", StringComparison.Ordinal) || name.StartsWith("Packages/", StringComparison.Ordinal) || Path.IsPathRooted(name))
                    return m.Value;
                var candidate = Normalize(folder + "/" + name);
                return File.Exists(UnityEditor.FileUtil.GetPhysicalPath(candidate)) || File.Exists(Path.Combine(UnityEngine.ProjectInfo.ProjectPath, candidate))
                    ? m.Groups[1].Value + candidate + m.Groups[3].Value
                    : m.Value;
            });
        }

        static string Normalize(string path)
        {
            var parts = new List<string>();
            foreach (var part in path.Split('/'))
            {
                if (part == "." || part.Length == 0) continue;
                if (part == ".." && parts.Count > 0) parts.RemoveAt(parts.Count - 1);
                else parts.Add(part);
            }
            return string.Join("/", parts);
        }
    }
}
