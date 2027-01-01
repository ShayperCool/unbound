using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    /// <summary>
    /// A <c>.compute</c> asset: its kernels compile from its source on the native side when first
    /// dispatched. Values set here are the shader's (all kernels); textures and buffers per kernel.
    /// </summary>
    [ClassId(72)]
    public sealed partial class ComputeShader : Object
    {
        enum ValueKind : byte
        {
            None,
            Float,
            Int,
            Vector,
            Matrix,
            Array,
            Boxed,
            ComputeBuffer,
            GraphicsBuffer,
        }

        struct ComputeValue
        {
            internal ValueKind Kind;
            internal int Int;
            internal Matrix4x4 Matrix;
            internal object Obj;

            internal Vector4 Vector
            {
                get => new Vector4(Matrix.m00, Matrix.m01, Matrix.m02, Matrix.m03);
                set { Matrix.m00 = value.x; Matrix.m01 = value.y; Matrix.m02 = value.z; Matrix.m03 = value.w; }
            }

            internal static ComputeValue OfFloat(float v) => new ComputeValue { Kind = ValueKind.Float, Matrix = new Matrix4x4 { m00 = v } };
            internal static ComputeValue OfInt(int v) => new ComputeValue { Kind = ValueKind.Int, Int = v };
            internal static ComputeValue OfVector(in Vector4 v)
            {
                var r = new ComputeValue { Kind = ValueKind.Vector };
                r.Vector = v;
                return r;
            }
            internal static ComputeValue OfMatrix(in Matrix4x4 m) => new ComputeValue { Kind = ValueKind.Matrix, Matrix = m };
            internal static ComputeValue OfArray(float[] data, int components) => new ComputeValue { Kind = ValueKind.Array, Int = components, Obj = data };
            internal static ComputeValue OfBoxed(object boxed) => new ComputeValue { Kind = ValueKind.Boxed, Obj = boxed };
            internal static ComputeValue OfBuffer(ComputeBuffer buffer) => new ComputeValue { Kind = ValueKind.ComputeBuffer, Obj = buffer };
            internal static ComputeValue OfBuffer(GraphicsBuffer buffer) => new ComputeValue { Kind = ValueKind.GraphicsBuffer, Obj = buffer };
        }

        enum BindingKind : byte
        {
            None,
            Texture,
            TextureElement,
            GlobalTexture,
            ComputeBuffer,
            GraphicsBuffer,
            GraphicsBufferHandle,
        }

        struct ComputeBinding
        {
            internal BindingKind Kind;
            internal object Obj;
            internal int Int;
            internal RenderTextureSubElement Element;
            internal ulong Handle;
        }

        static readonly Dictionary<int, (int OffsetId, int SizeId)> s_ConstantBufferIds = new Dictionary<int, (int, int)>();

        sealed class ComputeShaderState : Unbound.Runtime.ISharedAssetState
        {
            internal string m_File;
            internal string[] m_Kernels = Array.Empty<string>();
            internal int KernelGeneration = ShaderPassInfo.s_Generation;
            internal bool HasPragmaIncludes;
            internal readonly Dictionary<int, ComputeValue> m_Values = new Dictionary<int, ComputeValue>();
            internal readonly Dictionary<(int Kernel, int Name), ComputeBinding> m_Bound = new Dictionary<(int, int), ComputeBinding>();
            internal readonly HashSet<string> m_Keywords = new HashSet<string>();
            internal readonly Dictionary<(int, string), (uint, uint, uint)> m_Threads = new Dictionary<(int, string), (uint, uint, uint)>();
            internal object m_CachedMessages;
            internal bool m_MessagesLoaded;
            internal int MessageGeneration;
        }
        readonly ComputeShaderState m_State = new ComputeShaderState();

        /// <summary>The file, as the engine's working directory sees it.</summary>
        internal string m_File { get => m_State.m_File; set => m_State.m_File = value; }
        internal string[] m_Kernels
        {
            get
            {
                if (m_State.KernelGeneration != ShaderPassInfo.s_Generation) RefreshKernelMetadata();
                return m_State.m_Kernels;
            }
            set
            {
                m_State.KernelGeneration = ShaderPassInfo.s_Generation;
                m_State.m_Kernels = value;
            }
        }

        // Live include edits do not reimport the .compute asset itself. Keep dispatch values,
        // bindings and enabled keywords, and refresh only the metadata that can have changed.
        void RefreshKernelMetadata()
        {
            m_Threads.Clear();
            if (m_State.HasPragmaIncludes && File.Exists(m_File))
                m_Kernels = ReadKernelNames(File.ReadAllText(m_File), m_File);
            m_State.KernelGeneration = ShaderPassInfo.s_Generation;
        }

        string[] ReadKernelNames(string source, string file)
        {
            m_State.HasPragmaIncludes = !ProjectInfo.IsStandalonePlayer && !string.IsNullOrEmpty(file)
                && source?.Contains("include_with_pragmas", StringComparison.Ordinal) == true;
            if (m_State.HasPragmaIncludes && Native.IsReady)
                Native.Call("observe-compute-pragmas", file);
            return ParseKernels(source, file);
        }
        internal object m_CachedMessages { get => m_State.m_CachedMessages; set => m_State.m_CachedMessages = value; }
        internal bool m_MessagesLoaded
        {
            get => m_State.m_MessagesLoaded && m_State.MessageGeneration == Unbound.Runtime.ShaderPassInfo.s_Generation;
            set
            {
                m_State.MessageGeneration = Unbound.Runtime.ShaderPassInfo.s_Generation;
                m_State.m_MessagesLoaded = value;
            }
        }

        internal void ResetCachedMessages()
        {
            m_CachedMessages = null;
            m_MessagesLoaded = false;
        }

        internal void TakeImport(ComputeShader fresh)
        {
            m_Name = fresh.m_Name;
            m_File = fresh.m_File;
            m_Kernels = fresh.m_Kernels;
            m_State.HasPragmaIncludes = fresh.m_State.HasPragmaIncludes;
            m_Threads.Clear();
            ResetCachedMessages();
        }
        Dictionary<int, ComputeValue> m_Values => m_State.m_Values;
        Dictionary<(int Kernel, int Name), ComputeBinding> m_Bound => m_State.m_Bound;
        HashSet<string> m_Keywords => m_State.m_Keywords;
        Dictionary<(int, string), (uint, uint, uint)> m_Threads => m_State.m_Threads;

        ComputeShader() { }

        const int MaxIncludeDepth = 64;

        static StringComparer PathComparer =>
            OperatingSystem.IsLinux() ? StringComparer.Ordinal : StringComparer.OrdinalIgnoreCase;

        static StringComparison PathComparison =>
            OperatingSystem.IsLinux() ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;

        /// <summary>Parses <c>#pragma kernel</c> declarations from <paramref name="source"/> and
        /// any transitively included <c>#include_with_pragmas</c> files in preprocessing order,
        /// stripping comments and guarding against include cycles (matches Unity 6000.0 and
        /// <c>unbound-shaders</c>: plain <c>#include</c> files do not contribute pragmas).</summary>
        internal static string[] ParseKernels(string source, string file = null)
        {
            if (string.IsNullOrEmpty(source)) return Array.Empty<string>();
            var kernels = new List<string>();
            var seenKernels = new HashSet<string>(StringComparer.Ordinal);
            var visitedFiles = new HashSet<string>(PathComparer);
            if (!string.IsNullOrEmpty(file))
                visitedFiles.Add(NormalizePathKey(file));
            ScanKernels(source, file, file, kernels, seenKernels, visitedFiles, 0);
            return kernels.ToArray();
        }

        static void ScanKernels(
            string source,
            string currentFile,
            string rootFile,
            List<string> kernels,
            HashSet<string> seenKernels,
            HashSet<string> visitedFiles,
            int depth)
        {
            if (string.IsNullOrEmpty(source)) return;
            foreach (var line in EnumerateLogicalLines(source))
            {
                if (!TryParseDirective(line, out var directive, out var rest)) continue;
                if (directive == "pragma")
                {
                    if (TryParsePragmaKernel(rest, out var kernelName) && seenKernels.Add(kernelName))
                        kernels.Add(kernelName);
                }
                else if (directive == "include_with_pragmas")
                {
                    if (depth >= MaxIncludeDepth) continue;
                    if (!TryParseIncludeTarget(rest, out var includeTarget)) continue;
                    var resolved = ResolveIncludePath(includeTarget, currentFile, rootFile);
                    if (resolved == null) continue;
                    var key = NormalizePathKey(resolved);
                    if (!visitedFiles.Add(key)) continue;
                    string includedSource;
                    try
                    {
                        includedSource = File.ReadAllText(resolved);
                    }
                    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                    {
                        continue;
                    }
                    ScanKernels(includedSource, resolved, rootFile, kernels, seenKernels, visitedFiles, depth + 1);
                }
            }
        }

        static int NewlineLength(string source, int index)
        {
            char c = source[index];
            if (c == '\n') return 1;
            if (c == '\r') return index + 1 < source.Length && source[index + 1] == '\n' ? 2 : 1;
            return 0;
        }

        static IEnumerable<string> EnumerateLogicalLines(string source)
        {
            int i = source.Length > 0 && source[0] == '\uFEFF' ? 1 : 0;
            var sb = new StringBuilder();
            bool inBlock = false;
            char inString = '\0';

            while (i < source.Length)
            {
                if (inBlock)
                {
                    if (source[i] == '*' && i + 1 < source.Length && source[i + 1] == '/')
                    {
                        i += 2;
                        inBlock = false;
                        sb.Append(' ');
                    }
                    else
                    {
                        i++;
                    }
                    continue;
                }

                if (inString != '\0')
                {
                    int nl = NewlineLength(source, i);
                    if (nl > 0)
                    {
                        inString = '\0';
                        if (sb.Length > 0)
                        {
                            yield return sb.ToString();
                            sb.Clear();
                        }
                        i += nl;
                        continue;
                    }
                    if (source[i] == '\\')
                    {
                        sb.Append('\\');
                        i++;
                        if (i < source.Length)
                        {
                            int nl2 = NewlineLength(source, i);
                            if (nl2 > 0)
                            {
                                sb.Append('\n');
                                i += nl2;
                            }
                            else
                            {
                                sb.Append(source[i]);
                                i++;
                            }
                        }
                        continue;
                    }
                    char sc = source[i++];
                    sb.Append(sc);
                    if (sc == inString) inString = '\0';
                    continue;
                }

                char c = source[i];
                if (c == '\\' && i + 1 < source.Length)
                {
                    int nl = NewlineLength(source, i + 1);
                    if (nl > 0)
                    {
                        i += 1 + nl;
                        continue;
                    }
                }
                if (c == '/' && i + 1 < source.Length)
                {
                    char next = source[i + 1];
                    if (next == '/')
                    {
                        i += 2;
                        while (i < source.Length)
                        {
                            if (NewlineLength(source, i) > 0) break;
                            if (source[i] == '\\' && i + 1 < source.Length)
                            {
                                int nl = NewlineLength(source, i + 1);
                                if (nl > 0)
                                {
                                    i += 1 + nl;
                                    continue;
                                }
                            }
                            i++;
                        }
                        continue;
                    }
                    if (next == '*')
                    {
                        i += 2;
                        inBlock = true;
                        continue;
                    }
                }
                if (c == '"' || c == '\'')
                {
                    inString = c;
                    sb.Append(c);
                    i++;
                    continue;
                }
                int lineBreak = NewlineLength(source, i);
                if (lineBreak > 0)
                {
                    if (sb.Length > 0)
                    {
                        yield return sb.ToString();
                        sb.Clear();
                    }
                    i += lineBreak;
                    continue;
                }
                sb.Append(c);
                i++;
            }

            if (sb.Length > 0)
                yield return sb.ToString();
        }

        static bool IsHorizontalWhiteSpace(char c) => c == ' ' || c == '\t';

        static bool IsIdentifierStart(char c) =>
            (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_';

        static bool IsIdentifierPart(char c) =>
            IsIdentifierStart(c) || (c >= '0' && c <= '9');

        static bool TryParseDirective(string line, out string directive, out string rest)
        {
            directive = null;
            rest = null;
            int i = 0;
            while (i < line.Length && IsHorizontalWhiteSpace(line[i])) i++;
            if (i >= line.Length || line[i] != '#') return false;
            i++;
            while (i < line.Length && IsHorizontalWhiteSpace(line[i])) i++;
            int start = i;
            if (i >= line.Length || !IsIdentifierStart(line[i])) return false;
            i++;
            while (i < line.Length && IsIdentifierPart(line[i])) i++;
            directive = line.Substring(start, i - start);
            rest = line.Substring(i);
            return true;
        }

        static bool TryParsePragmaKernel(string rest, out string kernelName)
        {
            kernelName = null;
            int i = 0;
            while (i < rest.Length && IsHorizontalWhiteSpace(rest[i])) i++;
            int start = i;
            if (i >= rest.Length || !IsIdentifierStart(rest[i])) return false;
            i++;
            while (i < rest.Length && IsIdentifierPart(rest[i])) i++;
            if (i - start != 6 || !string.Equals(rest.Substring(start, 6), "kernel", StringComparison.Ordinal))
                return false;
            int afterKeyword = i;
            while (i < rest.Length && IsHorizontalWhiteSpace(rest[i])) i++;
            if (i == afterKeyword || i >= rest.Length || !IsIdentifierStart(rest[i])) return false;
            int nameStart = i;
            i++;
            while (i < rest.Length && IsIdentifierPart(rest[i])) i++;
            if (i < rest.Length && !IsHorizontalWhiteSpace(rest[i])) return false;
            kernelName = rest.Substring(nameStart, i - nameStart);
            return true;
        }

        static bool TryParseIncludeTarget(string rest, out string includeTarget)
        {
            includeTarget = null;
            int i = 0;
            while (i < rest.Length && IsHorizontalWhiteSpace(rest[i])) i++;
            if (i >= rest.Length) return false;
            char open = rest[i];
            char close;
            if (open == '"') close = '"';
            else if (open == '<') close = '>';
            else return false;
            int end = rest.IndexOf(close, i + 1);
            if (end <= i + 1) return false;
            string raw = rest.Substring(i + 1, end - i - 1);
            if (string.IsNullOrWhiteSpace(raw)) return false;
            includeTarget = raw;
            return true;
        }

        static bool IsAbsoluteIncludePath(string target) =>
            target.Length == 0
            || target[0] == '/'
            || target[0] == '\\'
            || (target.Length >= 2 && target[1] == ':' && ((target[0] >= 'A' && target[0] <= 'Z') || (target[0] >= 'a' && target[0] <= 'z')))
            || Path.IsPathRooted(target);

        static string NormalizePathKey(string path)
        {
            try { return Path.GetFullPath(path); }
            catch (Exception) { return path; }
        }

        static bool IsWithinRoot(string fullPath, string rootDir)
        {
            if (string.IsNullOrEmpty(rootDir)) return false;
            string rootFull;
            try { rootFull = Path.TrimEndingDirectorySeparator(Path.GetFullPath(rootDir)); }
            catch (Exception) { return false; }
            if (string.Equals(fullPath, rootFull, PathComparison)) return true;
            string prefix = rootFull + Path.DirectorySeparatorChar;
            return fullPath.StartsWith(prefix, PathComparison);
        }

        static string FindEnclosingProjectRoot(string baseDir, string rootFile)
        {
            string baseFull;
            try { baseFull = Path.GetFullPath(baseDir); }
            catch (Exception) { return null; }

            if (!string.IsNullOrEmpty(ProjectInfo.ProjectPath) && IsWithinRoot(baseFull, ProjectInfo.ProjectPath))
                return ProjectInfo.ProjectPath;
            if (!string.IsNullOrEmpty(ProjectInfo.ProjectRootPath) && IsWithinRoot(baseFull, ProjectInfo.ProjectRootPath))
                return ProjectInfo.ProjectRootPath;

            foreach (var ancestorRoot in EnumerateInferredProjectRoots(rootFile))
                if (IsWithinRoot(baseFull, ancestorRoot))
                    return ancestorRoot;

            return null;
        }

        static IEnumerable<string> EnumerateInferredProjectRoots(string file)
        {
            if (string.IsNullOrEmpty(file)) yield break;
            string dir;
            try { dir = Path.GetDirectoryName(Path.GetFullPath(file)); }
            catch (Exception) { yield break; }

            while (!string.IsNullOrEmpty(dir))
            {
                string leaf = Path.GetFileName(dir);
                if (string.Equals(leaf, "Assets", PathComparison)
                    || string.Equals(leaf, "Packages", PathComparison))
                {
                    string parent = Path.GetDirectoryName(dir);
                    if (!string.IsNullOrEmpty(parent))
                        yield return parent;
                }
                string next = Path.GetDirectoryName(dir);
                if (string.IsNullOrEmpty(next) || string.Equals(next, dir, PathComparison))
                    break;
                dir = next;
            }
        }

        static bool TryResolveRelative(string baseDir, string target, string rootFile, out string resolved)
        {
            resolved = null;
            if (string.IsNullOrEmpty(baseDir)) return false;
            string candidate;
            try { candidate = Path.GetFullPath(Path.Combine(baseDir, target)); }
            catch (Exception) { return false; }

            string enclosing = FindEnclosingProjectRoot(baseDir, rootFile);
            if (enclosing != null && !IsWithinRoot(candidate, enclosing))
                return false;

            if (!File.Exists(candidate)) return false;
            resolved = candidate;
            return true;
        }

        static bool TryResolveWithinRoot(string rootDir, string target, out string resolved)
        {
            resolved = null;
            if (string.IsNullOrEmpty(rootDir)) return false;
            string candidate;
            try { candidate = Path.GetFullPath(Path.Combine(rootDir, target)); }
            catch (Exception) { return false; }

            if (!IsWithinRoot(candidate, rootDir)) return false;
            if (!File.Exists(candidate)) return false;
            resolved = candidate;
            return true;
        }

        static bool TryCollapseRelativePath(string normalizedTarget, out string collapsed)
        {
            collapsed = null;
            var stack = new List<string>();
            foreach (var segment in normalizedTarget.Split('/'))
            {
                if (segment.Length == 0 || segment == ".") continue;
                if (segment == "..")
                {
                    if (stack.Count == 0) return false;
                    stack.RemoveAt(stack.Count - 1);
                }
                else
                {
                    stack.Add(segment);
                }
            }
            if (stack.Count == 0) return false;
            collapsed = string.Join("/", stack);
            return true;
        }

        static bool IsUnityRootPrefixed(string path) =>
            path.StartsWith("Assets/", StringComparison.OrdinalIgnoreCase)
            || path.StartsWith("Packages/", StringComparison.OrdinalIgnoreCase);

        static string ResolveIncludePath(string includeTarget, string currentFile, string rootFile)
        {
            string normalized = includeTarget.IndexOf('\\') >= 0 ? includeTarget.Replace('\\', '/') : includeTarget;
            if (IsAbsoluteIncludePath(normalized)) return null;
            bool isUnityRootPrefixed = IsUnityRootPrefixed(normalized);
            bool escapesStart = !TryCollapseRelativePath(normalized, out var collapsed);
            if (isUnityRootPrefixed && escapesStart) return null;

            string currentDir = null;
            if (!string.IsNullOrEmpty(currentFile))
            {
                try { currentDir = Path.GetDirectoryName(currentFile); }
                catch (Exception) { currentDir = null; }
                if (TryResolveRelative(currentDir, normalized, rootFile, out var fromCurrent))
                    return fromCurrent;
            }

            if (!string.IsNullOrEmpty(rootFile))
            {
                string rootDir;
                try { rootDir = Path.GetDirectoryName(rootFile); }
                catch (Exception) { rootDir = null; }
                if (!string.IsNullOrEmpty(rootDir)
                    && !string.Equals(rootDir, currentDir, PathComparison)
                    && TryResolveRelative(rootDir, normalized, rootFile, out var fromRoot))
                    return fromRoot;
            }

            if (!escapesStart)
            {
                if (!string.IsNullOrEmpty(ProjectInfo.ProjectPath)
                    && TryResolveWithinRoot(ProjectInfo.ProjectPath, collapsed, out var fromProjectView))
                    return fromProjectView;

                if (!string.IsNullOrEmpty(ProjectInfo.ProjectRootPath)
                    && !string.Equals(ProjectInfo.ProjectRootPath, ProjectInfo.ProjectPath, PathComparison)
                    && TryResolveWithinRoot(ProjectInfo.ProjectRootPath, collapsed, out var fromProjectRoot))
                    return fromProjectRoot;

                foreach (var inferredRoot in EnumerateInferredProjectRoots(rootFile))
                {
                    if (TryResolveWithinRoot(inferredRoot, collapsed, out var fromInferred))
                        return fromInferred;
                }

                if ((Native.IsReady || Native.CallOverride != null)
                    && IsUnityRootPrefixed(collapsed)
                    && AssetDatabaseRuntime.TryInfoByPath(collapsed, out var info)
                    && !string.IsNullOrEmpty(info?.File)
                    && File.Exists(info.File))
                {
                    return NormalizePathKey(info.File);
                }
            }

            return null;
        }

        internal static ComputeShader FromFile(string file, string name, string source)
        {
            ComputeShader shader;
            using (ObjectRegistry.AsAssets())
                shader = new ComputeShader { m_Name = name, m_File = file, IsPersistentAsset = true, hideFlags = HideFlags.NotEditable };
            shader.m_Kernels = shader.ReadKernelNames(source, file);
            return shader;
        }

        internal void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            string serializedName = body.Str("m_Name");
            if (!string.IsNullOrEmpty(serializedName))
                m_Name = serializedName;

            string sourcePath = body.Str("m_UnboundSourcePath");
            if (!string.IsNullOrEmpty(sourcePath) && sourcePath.IndexOf('\\') >= 0)
                sourcePath = sourcePath.Replace('\\', '/');

            string fileKey = null;
            if (!string.IsNullOrEmpty(sourcePath))
            {
                fileKey = sourcePath;
                if (!ProjectInfo.IsStandalonePlayer)
                {
                    if ((Native.IsReady || Native.CallOverride != null)
                        && AssetDatabaseRuntime.TryInfoByPath(sourcePath, out var info)
                        && !string.IsNullOrEmpty(info?.File)
                        && File.Exists(info.File))
                    {
                        fileKey = info.File;
                    }
                    else
                    {
                        foreach (var root in new[] { ProjectInfo.ProjectPath, ProjectInfo.ProjectRootPath })
                        {
                            if (string.IsNullOrEmpty(root)) continue;
                            try
                            {
                                string candidate = Path.Combine(root, sourcePath);
                                if (File.Exists(candidate))
                                {
                                    fileKey = candidate;
                                    break;
                                }
                            }
                            catch (Exception) { }
                        }
                    }
                }
            }
            else if (!string.IsNullOrEmpty(m_Name))
            {
                fileKey = m_Name;
            }

            string source = body.Str("m_Script");
            if (string.IsNullOrEmpty(source) && !string.IsNullOrEmpty(sourcePath))
                source = BuiltinShaders.Source(sourcePath) ?? "";
            if (string.IsNullOrEmpty(source) && !string.IsNullOrEmpty(fileKey) && File.Exists(fileKey))
            {
                try { source = File.ReadAllText(fileKey); }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
            }

            string[] kernels = ReadKernelNames(source, fileKey);
            if (kernels.Length == 0 && !string.IsNullOrEmpty(sourcePath))
            {
                // Standalone players precompile `#include_with_pragmas` kernels into packed
                // shader headers keyed by Unity asset path when include files are not on disk.
                string headerSource = BuiltinShaders.Source(sourcePath);
                if (!string.IsNullOrEmpty(headerSource))
                    kernels = ParseKernels(headerSource, fileKey);
            }
            if (kernels.Length == 0)
                kernels = ParseSerializedVariantKernels(body);

            m_File = fileKey;
            m_Kernels = kernels;
            m_Values.Clear();
            m_Bound.Clear();
            m_Keywords.Clear();
            m_Threads.Clear();
            ResetCachedMessages();
        }

        static string[] ParseSerializedVariantKernels(YNode body)
        {
            var variants = body.Get("variants");
            if (variants == null) return Array.Empty<string>();
            var names = new List<string>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (var variant in variants.Seq())
            {
                var kernels = variant.Get("kernels");
                if (kernels == null) continue;
                foreach (var kernel in kernels.Seq())
                {
                    var name = kernel.Str("name");
                    if (!string.IsNullOrEmpty(name) && seen.Add(name))
                        names.Add(name);
                }
            }
            return names.Count == 0 ? Array.Empty<string>() : names.ToArray();
        }

        internal bool ReloadImported(string assetName)
        {
            if (string.IsNullOrEmpty(m_File) || !File.Exists(m_File)) return false;
            var source = File.ReadAllText(m_File);
            m_Kernels = ReadKernelNames(source, m_File);
            m_Values.Clear();
            m_Bound.Clear();
            m_Keywords.Clear();
            m_Threads.Clear();
            ResetCachedMessages();
            m_Name = assetName;
            SetHideFlagsQuietly(HideFlags.NotEditable);
            return true;
        }

        public int FindKernel(string name)
        {
            int i = Array.IndexOf(m_Kernels, name);
            if (i < 0) throw new ArgumentException($"Kernel '{name}' not found.");
            return i;
        }

        public bool HasKernel(string name) => Array.IndexOf(m_Kernels, name) >= 0;

        public bool IsSupported(int kernelIndex) => kernelIndex >= 0 && kernelIndex < m_Kernels.Length;

        string Kernel(int index)
        {
            if (index < 0 || index >= m_Kernels.Length)
                throw new ArgumentException($"Kernel index ({index}) out of range");
            return m_Kernels[index];
        }

        // ------------------------------------------------------------ values

        public void SetFloat(int nameID, float val) => m_Values[nameID] = ComputeValue.OfFloat(val);
        public void SetFloat(string name, float val) => SetFloat(Shader.PropertyToID(name), val);
        public void SetInt(int nameID, int val) => m_Values[nameID] = ComputeValue.OfInt(val);
        /// <summary>A value kept boxed by its caller (an integer, a float, a vector or a matrix):
        /// set per dispatch without a new box each time; a box its caller changes in place is
        /// read as it is when a dispatch is made.</summary>
        internal void SetBoxed(int nameID, object boxed) =>
            m_Values[nameID] = boxed is int || boxed is float || boxed is Vector4 || boxed is Matrix4x4
                ? ComputeValue.OfBoxed(boxed) : throw new ArgumentException("not a boxed integer, float, vector or matrix", nameof(boxed));
        public void SetInt(string name, int val) => SetInt(Shader.PropertyToID(name), val);
        public void SetBool(int nameID, bool val) => m_Values[nameID] = ComputeValue.OfInt(val ? 1 : 0);
        public void SetBool(string name, bool val) => SetBool(Shader.PropertyToID(name), val);
        public void SetVector(int nameID, Vector4 val) => m_Values[nameID] = ComputeValue.OfVector(in val);
        public void SetVector(string name, Vector4 val) => SetVector(Shader.PropertyToID(name), val);
        public void SetMatrix(int nameID, Matrix4x4 val) => m_Values[nameID] = ComputeValue.OfMatrix(in val);
        public void SetMatrix(string name, Matrix4x4 val) => SetMatrix(Shader.PropertyToID(name), val);
        public void SetVectorArray(int nameID, Vector4[] values)
        {
            if (values is null) { m_Values[nameID] = default; return; }
            var copy = RentFloatCopy(nameID, values.Length * 4);
            for (int i = 0; i < values.Length; i++)
            {
                int o = i * 4;
                copy[o] = values[i].x; copy[o + 1] = values[i].y; copy[o + 2] = values[i].z; copy[o + 3] = values[i].w;
            }
            m_Values[nameID] = ComputeValue.OfArray(copy, 4);
        }
        public void SetVectorArray(string name, Vector4[] values) => SetVectorArray(Shader.PropertyToID(name), values);
        public void SetMatrixArray(int nameID, Matrix4x4[] values)
        {
            if (values is null) { m_Values[nameID] = default; return; }
            var copy = RentFloatCopy(nameID, values.Length * 16);
            for (int i = 0; i < values.Length; i++)
            {
                int o = i * 16;
                ref readonly var m = ref values[i];
                for (int k = 0; k < 16; k++) copy[o + k] = m[k];
            }
            m_Values[nameID] = ComputeValue.OfArray(copy, 16);
        }
        public void SetMatrixArray(string name, Matrix4x4[] values) => SetMatrixArray(Shader.PropertyToID(name), values);
        /// <summary>Consecutive floats from the variable's offset (an HLSL float array's elements are
        /// 16 bytes apart: pass 4 floats per element).</summary>
        public void SetFloats(int nameID, params float[] values)
        {
            if (values is null) { m_Values[nameID] = default; return; }
            var copy = RentFloatCopy(nameID, values.Length);
            Array.Copy(values, copy, values.Length);
            m_Values[nameID] = ComputeValue.OfArray(copy, 0);
        }
        public void SetFloats(string name, params float[] values) => SetFloats(Shader.PropertyToID(name), values);
        public void SetInts(int nameID, params int[] values)
        {
            if (values is null) { m_Values[nameID] = default; return; }
            var copy = RentFloatCopy(nameID, values.Length);
            for (int i = 0; i < values.Length; i++) copy[i] = values[i];
            m_Values[nameID] = ComputeValue.OfArray(copy, 0);
        }
        public void SetInts(string name, params int[] values) => SetInts(Shader.PropertyToID(name), values);

        /// <summary>Keeps a copy of an array value: the shader takes the elements the array has at
        /// the call, so a caller may reuse its array for the next variable (the GPU Resident
        /// Drawer sets its wind parameter and history addresses from one scratch array). The copy
        /// of the variable's previous value is reused when it has the same length (a dispatch
        /// takes the values it needs when it is made).</summary>
        float[] RentFloatCopy(int nameID, int length)
        {
            if (m_Values.TryGetValue(nameID, out var held) && held.Kind == ValueKind.Array
                && held.Obj is float[] copy && copy.Length == length)
                return copy;
            return new float[length];
        }

        // ------------------------------------------------------------ resources

        public void SetTexture(int kernelIndex, int nameID, Texture texture, int mipLevel)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.Texture, Obj = texture, Int = mipLevel };
        }

        public void SetTexture(int kernelIndex, int nameID, Texture texture) => SetTexture(kernelIndex, nameID, texture, 0);
        public void SetTexture(int kernelIndex, string name, Texture texture) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, 0);
        public void SetTexture(int kernelIndex, string name, Texture texture, int mipLevel) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, mipLevel);

        /// <summary>A render texture and the element of it the kernel reads: Default/Color bind
        /// the texture itself, Depth binds its depth view (single-sample or multisampled), and
        /// Stencil binds its stencil view when supported by the device.</summary>
        public void SetTexture(int kernelIndex, int nameID, RenderTexture texture, int mipLevel, RenderTextureSubElement element)
        {
            if (texture != null && element is RenderTextureSubElement.Depth or RenderTextureSubElement.Stencil)
            {
                Kernel(kernelIndex);
                m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.TextureElement, Obj = texture, Int = mipLevel, Element = element };
                return;
            }
            SetTexture(kernelIndex, nameID, texture, mipLevel);
        }

        public void SetTexture(int kernelIndex, string name, RenderTexture texture, int mipLevel, RenderTextureSubElement element) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, mipLevel, element);

        public void SetTextureFromGlobal(int kernelIndex, int nameID, int globalTextureNameID)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.GlobalTexture, Int = globalTextureNameID };
        }

        public void SetTextureFromGlobal(int kernelIndex, string name, string globalTextureName) =>
            SetTextureFromGlobal(kernelIndex, Shader.PropertyToID(name), Shader.PropertyToID(globalTextureName));

        /// <summary>Takes back what was bound to a kernel under a name: the kernel reads what
        /// it reads when nothing was ever bound.</summary>
        internal void Unbind(int kernelIndex, int nameID)
        {
            Kernel(kernelIndex);
            m_Bound.Remove((kernelIndex, nameID));
        }

        public void SetBuffer(int kernelIndex, int nameID, ComputeBuffer buffer)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.ComputeBuffer, Obj = buffer };
        }

        public void SetBuffer(int kernelIndex, int nameID, GraphicsBuffer buffer)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.GraphicsBuffer, Obj = buffer };
        }

        public void SetBuffer(int kernelIndex, string name, ComputeBuffer buffer) => SetBuffer(kernelIndex, Shader.PropertyToID(name), buffer);

        /// <summary>A buffer by its handle (CommandBuffer.SetComputeBufferParam).</summary>
        internal void SetBuffer(int kernelIndex, int nameID, GraphicsBufferHandle bufferHandle)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = new ComputeBinding { Kind = BindingKind.GraphicsBufferHandle, Handle = bufferHandle.value };
        }

        /// <summary>The suffix of the int property a constant buffer's byte offset goes in: the
        /// renderer fills the cbuffer of the name from the buffer at that offset.</summary>
        internal const string ConstantOffsetSuffix = "@offset";

        /// <summary>A constant buffer bound to the cbuffer of the name in every kernel, read from
        /// <paramref name="offset"/> bytes (measured: cmdbuffers cmd.cbuffer.*), retaining the GPU
        /// buffer so preceding dispatches and copies are observed.</summary>
        public void SetConstantBuffer(int nameID, ComputeBuffer buffer, int offset, int size) => SetConstantBuffer(nameID, ComputeValue.OfBuffer(buffer), offset, size);
        public void SetConstantBuffer(string name, ComputeBuffer buffer, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), ComputeValue.OfBuffer(buffer), offset, size);
        public void SetConstantBuffer(int nameID, GraphicsBuffer buffer, int offset, int size) => SetConstantBuffer(nameID, ComputeValue.OfBuffer(buffer), offset, size);
        public void SetConstantBuffer(string name, GraphicsBuffer buffer, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), ComputeValue.OfBuffer(buffer), offset, size);

        void SetConstantBuffer(int nameID, ComputeValue buffer, int offset, int size)
        {
            m_Values[nameID] = buffer;
            if (!s_ConstantBufferIds.TryGetValue(nameID, out var ids))
            {
                var name = Shader.IdToName(nameID);
                if (name == null) return;
                ids = (Shader.PropertyToID(name + ConstantOffsetSuffix), Shader.PropertyToID(name + "@size"));
                s_ConstantBufferIds[nameID] = ids;
            }
            m_Values[ids.OffsetId] = ComputeValue.OfInt(offset);
            m_Values[ids.SizeId] = ComputeValue.OfInt(size);
        }
        public void SetBuffer(int kernelIndex, string name, GraphicsBuffer buffer) => SetBuffer(kernelIndex, Shader.PropertyToID(name), buffer);

        // ------------------------------------------------------------ keywords

        /// <summary>The file's keyword space when it is known (it may be known and empty); null
        /// while it is not: every name then counts as declared, as before declarations were read.</summary>
        ShaderDeclarations KnownDeclarations
        {
            get
            {
                var d = ShaderDeclarations.OfCompute(this);
                return d.KeywordsKnown ? d : null;
            }
        }

        /// <summary>Enables a keyword the file declares (canonical compute.IsKeywordEnabled
        /// (NOT_DECLARED): a name it does not declare is ignored). The keywords dispatches compile
        /// with are the enabled ones, so an undeclared name no longer reaches a kernel variant.</summary>
        public void EnableKeyword(string keyword)
        {
            if (KnownDeclarations is ShaderDeclarations d && d.IndexOf(keyword) < 0) return;
            m_Keywords.Add(keyword);
        }

        public void DisableKeyword(string keyword) => m_Keywords.Remove(keyword);
        public bool IsKeywordEnabled(string keyword) => m_Keywords.Contains(keyword);

        /// <summary>The enabled keywords, sorted (canonical compute.shaderKeywords).</summary>
        public string[] shaderKeywords
        {
            get
            {
                var list = new List<string>(m_Keywords);
                if (KnownDeclarations != null) list.Sort(StringComparer.Ordinal);
                return list.ToArray();
            }
            set
            {
                m_Keywords.Clear();
                if (value != null) foreach (var k in value) EnableKeyword(k);
            }
        }

        /// <summary>The enabled keywords with their index in the space, in the space's order (the
        /// enabled names when the space is not known, index -1).</summary>
        internal List<(string Name, int Index)> KeywordsInSpaceOrder()
        {
            var list = new List<(string, int)>();
            if (KnownDeclarations is ShaderDeclarations d)
            {
                for (int i = 0; i < d.Keywords.Count; i++)
                    if (m_Keywords.Contains(d.Keywords[i].Name)) list.Add((d.Keywords[i].Name, i));
                return list;
            }
            foreach (var k in m_Keywords) list.Add((k, -1));
            return list;
        }

        // ------------------------------------------------------------ dispatch

        public void GetKernelThreadGroupSizes(int kernelIndex, out uint x, out uint y, out uint z)
        {
            var kernel = Kernel(kernelIndex);
            string keywords;
            if (m_Keywords.Count == 0)
            {
                keywords = "";
            }
            else if (m_Keywords.Count == 1)
            {
                using var e = m_Keywords.GetEnumerator();
                e.MoveNext();
                keywords = e.Current;
            }
            else
            {
                keywords = string.Join(" ", m_Keywords);
            }
            if (!m_Threads.TryGetValue((kernelIndex, keywords), out var threads))
            {
                var json = Native.Call("compute-kernel-threads", JsonSerializer.Serialize(new { file = m_File, kernel, keywords = new List<string>(m_Keywords) }));
                var root = JsonDocument.Parse(json).RootElement;
                threads = (root.GetProperty("x").GetUInt32(), root.GetProperty("y").GetUInt32(), root.GetProperty("z").GetUInt32());
                m_Threads[(kernelIndex, keywords)] = threads;
            }
            (x, y, z) = threads;
        }

        public void Dispatch(int kernelIndex, int threadGroupsX, int threadGroupsY, int threadGroupsZ)
        {
            var kernel = Kernel(kernelIndex);
            if (threadGroupsX <= 0 || threadGroupsY <= 0 || threadGroupsZ <= 0) return;
            var properties = Properties(kernelIndex, null);
            GfxStream.Dispatch(m_File, kernel, m_Keywords, threadGroupsX, threadGroupsY, threadGroupsZ, properties);
        }

        public void DispatchIndirect(int kernelIndex, ComputeBuffer argsBuffer) => DispatchIndirect(kernelIndex, argsBuffer, 0);
        public void DispatchIndirect(int kernelIndex, ComputeBuffer argsBuffer, uint argsOffset) =>
            DispatchIndirect(kernelIndex, argsBuffer?.Storage, argsOffset, null);
        public void DispatchIndirect(int kernelIndex, GraphicsBuffer argsBuffer) => DispatchIndirect(kernelIndex, argsBuffer, 0);
        public void DispatchIndirect(int kernelIndex, GraphicsBuffer argsBuffer, uint argsOffset) =>
            DispatchIndirect(kernelIndex, argsBuffer?.Storage, argsOffset, null);

        /// <summary>A dispatch whose thread group counts are three <c>uint</c>s of a buffer at a
        /// byte offset, read on the GPU when it runs.</summary>
        internal void DispatchIndirect(int kernelIndex, GpuBufferStorage args, uint argsOffset, Dictionary<int, object> overrides)
        {
            var kernel = Kernel(kernelIndex);
            if (!GpuBufferOps.IndirectArguments(args, ref argsOffset)) return;
            var properties = Properties(kernelIndex, overrides);
            GfxStream.Dispatch(m_File, kernel, m_Keywords, 0, 0, 0, properties, args.Handle, argsOffset);
        }

        static readonly List<GfxStream.DispatchProperty> s_Properties = new List<GfxStream.DispatchProperty>();

        /// <summary>The dispatch's properties, handles resolved (resolving can upload, which must
        /// come before the command).</summary>
        internal List<GfxStream.DispatchProperty> Properties(int kernelIndex, Dictionary<int, object> overrides)
        {
            s_Properties.Clear();
            static void AddObject(int id, object value)
            {
                var name = Shader.IdToName(id);
                if (name == null) return;
                var p = new GfxStream.DispatchProperty { Name = name, PropertyIdPlusOne = id + 1 };
                switch (value)
                {
                    case float f: p.Kind = GfxStream.FloatKind; p.Vector = new Vector4(f, 0, 0, 0); break;
                    case int i: p.Kind = GfxStream.IntKind; p.Int = i; break;
                    case Vector4 v: p.Kind = GfxStream.VectorKind; p.Vector = v; break;
                    case Matrix4x4 m: p.Kind = GfxStream.MatrixKind; p.Matrix = m; break;
                    case float[] fs: p.Kind = GfxStream.ArrayKind; p.Components = 0; p.Array = fs; break;
                    case int[] ints:
                        p.Kind = GfxStream.ArrayKind;
                        p.Components = 0;
                        p.Array = Array.ConvertAll(ints, i => (float)i);
                        break;
                    case Vector4[] vs:
                        p.Kind = GfxStream.ArrayKind;
                        p.Components = 4;
                        p.Array = new float[vs.Length * 4];
                        for (int i = 0; i < vs.Length; i++) { p.Array[i * 4] = vs[i].x; p.Array[i * 4 + 1] = vs[i].y; p.Array[i * 4 + 2] = vs[i].z; p.Array[i * 4 + 3] = vs[i].w; }
                        break;
                    case Matrix4x4[] ms:
                        p.Kind = GfxStream.ArrayKind;
                        p.Components = 16;
                        p.Array = new float[ms.Length * 16];
                        for (int i = 0; i < ms.Length; i++) for (int k = 0; k < 16; k++) p.Array[i * 16 + k] = ms[i][k];
                        break;
                    case ValueTuple<Texture, int, RenderTextureSubElement> element:
                        p.Kind = GfxStream.TextureKind;
                        p.Handle = TextureElements.MaterialHandle(element.Item1, element.Item3);
                        p.Int = element.Item2;
                        break;
                    case ValueTuple<Texture, int> t:
                        if (t.Item1 is RenderTexture rt) { p.Kind = GfxStream.ImageKind; p.Handle = rt.EnsureCreated(); p.Int = t.Item2; }
                        else { p.Kind = GfxStream.TextureKind; p.Handle = TextureHandles.Of(t.Item1); }
                        break;
                    case ComputeBuffer cb: p.Kind = GfxStream.BufferKind; p.Handle = cb.Handle; break;
                    case GraphicsBuffer gb: p.Kind = GfxStream.BufferKind; p.Handle = gb.Handle; break;
                    case GraphicsBufferHandle h: p.Kind = GfxStream.BufferKind; p.Handle = h.value; break;
                    default: return;
                }
                s_Properties.Add(p);
            }
            static void AddValue(int id, in ComputeValue val)
            {
                if (val.Kind == ValueKind.None) return;
                if (val.Kind == ValueKind.Boxed) { AddObject(id, val.Obj); return; }
                var name = Shader.IdToName(id);
                if (name == null) return;
                var p = new GfxStream.DispatchProperty { Name = name, PropertyIdPlusOne = id + 1 };
                switch (val.Kind)
                {
                    case ValueKind.Float: p.Kind = GfxStream.FloatKind; p.Vector = new Vector4(val.Matrix.m00, 0, 0, 0); break;
                    case ValueKind.Int: p.Kind = GfxStream.IntKind; p.Int = val.Int; break;
                    case ValueKind.Vector: p.Kind = GfxStream.VectorKind; p.Vector = val.Vector; break;
                    case ValueKind.Matrix: p.Kind = GfxStream.MatrixKind; p.Matrix = val.Matrix; break;
                    case ValueKind.Array: p.Kind = GfxStream.ArrayKind; p.Components = (uint)val.Int; p.Array = (float[])val.Obj; break;
                    case ValueKind.ComputeBuffer:
                        if (val.Obj is not ComputeBuffer cb) return;
                        p.Kind = GfxStream.BufferKind; p.Handle = cb.Handle;
                        break;
                    case ValueKind.GraphicsBuffer:
                        if (val.Obj is not GraphicsBuffer gb) return;
                        p.Kind = GfxStream.BufferKind; p.Handle = gb.Handle;
                        break;
                    default: return;
                }
                s_Properties.Add(p);
            }
            static void AddBinding(int id, in ComputeBinding b)
            {
                if (b.Kind == BindingKind.None) return;
                var name = Shader.IdToName(id);
                if (name == null) return;
                var p = new GfxStream.DispatchProperty { Name = name, PropertyIdPlusOne = id + 1 };
                switch (b.Kind)
                {
                    case BindingKind.Texture:
                        if (b.Obj is RenderTexture rt) { p.Kind = GfxStream.ImageKind; p.Handle = rt.EnsureCreated(); p.Int = b.Int; }
                        else { p.Kind = GfxStream.TextureKind; p.Handle = TextureHandles.Of(b.Obj as Texture); }
                        break;
                    case BindingKind.TextureElement:
                        p.Kind = GfxStream.TextureKind;
                        p.Handle = TextureElements.MaterialHandle(b.Obj as Texture, b.Element);
                        p.Int = b.Int;
                        break;
                    case BindingKind.GlobalTexture:
                    {
                        var globalTex = Shader.GetGlobalTexture(b.Int);
                        if (globalTex is RenderTexture grt) { p.Kind = GfxStream.ImageKind; p.Handle = grt.EnsureCreated(); p.Int = 0; }
                        else { p.Kind = GfxStream.TextureKind; p.Handle = TextureHandles.Of(globalTex); }
                        break;
                    }
                    case BindingKind.ComputeBuffer:
                        if (b.Obj is not ComputeBuffer cb) return;
                        p.Kind = GfxStream.BufferKind; p.Handle = cb.Handle;
                        break;
                    case BindingKind.GraphicsBuffer:
                        if (b.Obj is not GraphicsBuffer gb) return;
                        p.Kind = GfxStream.BufferKind; p.Handle = gb.Handle;
                        break;
                    case BindingKind.GraphicsBufferHandle:
                        p.Kind = GfxStream.BufferKind; p.Handle = b.Handle;
                        break;
                    default: return;
                }
                s_Properties.Add(p);
            }
            foreach (var v in m_Values) if (overrides == null || !overrides.ContainsKey(v.Key)) AddValue(v.Key, v.Value);
            if (overrides != null) foreach (var v in overrides) AddObject(v.Key, v.Value);
            foreach (var b in m_Bound)
            {
                if (b.Key.Kernel != kernelIndex) continue;
                AddBinding(b.Key.Name, b.Value);
            }
            return s_Properties;
        }
    }
}

namespace Unbound.Runtime
{
    internal static class ComputeShaderImporter
    {
        internal const long FileId = 7200000;

        internal static LoadedFile Import(AssetDatabaseRuntime.AssetInfo info)
        {
            if (Compat.AssetPostprocessorParityMeasured)
                EditorHooks.Current.EnsureAssetPreprocessed(info.Path, "compute", info.Guid);
            string fileKey = info.File;
            string source;
            if (!string.IsNullOrEmpty(info.File) && System.IO.File.Exists(info.File))
            {
                source = System.IO.File.ReadAllText(info.File);
                // Packed mobile raw files (e.g. Data/unbound/raw/<guid>.bin) carry hashed names
                // instead of the Unity asset path used to index precompiled kernels in shaders.ushader.
                if (!string.IsNullOrEmpty(info.Path)
                    && !info.File.EndsWith(".compute", StringComparison.OrdinalIgnoreCase))
                {
                    fileKey = info.Path;
                }
            }
            else
            {
                // Standalone players pack stripped `#pragma kernel` headers in `shader_headers`
                // keyed by Unity asset path while compiled WGSL kernels live in `shaders.ushader`.
                fileKey = !string.IsNullOrEmpty(info.Path) ? info.Path : info.File;
                source = BuiltinShaders.Source(info.Path) ?? "";
            }
            var shader = UnityEngine.ComputeShader.FromFile(fileKey, System.IO.Path.GetFileNameWithoutExtension(info.Path), source);
            var file = new LoadedFile { MainObject = shader };
            file.Objects[FileId] = shader;
            return file;
        }
    }
}
