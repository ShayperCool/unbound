using System;
using System.Collections.Generic;
using System.Text.Json;
using System.Text.RegularExpressions;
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
        sealed class ComputeShaderState : Unbound.Runtime.ISharedAssetState
        {
            internal string m_File;
            internal string[] m_Kernels = Array.Empty<string>();
            internal readonly Dictionary<int, object> m_Values = new Dictionary<int, object>();
            internal readonly Dictionary<(int Kernel, int Name), object> m_Bound = new Dictionary<(int, int), object>();
            internal readonly HashSet<string> m_Keywords = new HashSet<string>();
            internal readonly Dictionary<(int, string), (uint, uint, uint)> m_Threads = new Dictionary<(int, string), (uint, uint, uint)>();
            internal UnityEditor.ShaderMessage[] m_CachedMessages;
            internal bool m_MessagesLoaded;
        }
        readonly ComputeShaderState m_State = new ComputeShaderState();

        /// <summary>The file, as the engine's working directory sees it.</summary>
        internal string m_File { get => m_State.m_File; set => m_State.m_File = value; }
        internal string[] m_Kernels { get => m_State.m_Kernels; set => m_State.m_Kernels = value; }
        internal UnityEditor.ShaderMessage[] m_CachedMessages { get => m_State.m_CachedMessages; set => m_State.m_CachedMessages = value; }
        internal bool m_MessagesLoaded { get => m_State.m_MessagesLoaded; set => m_State.m_MessagesLoaded = value; }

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
            m_Threads.Clear();
            ResetCachedMessages();
        }
        Dictionary<int, object> m_Values => m_State.m_Values;
        Dictionary<(int Kernel, int Name), object> m_Bound => m_State.m_Bound;
        HashSet<string> m_Keywords => m_State.m_Keywords;
        Dictionary<(int, string), (uint, uint, uint)> m_Threads => m_State.m_Threads;

        ComputeShader() { }

        static readonly Regex s_Kernel = new Regex(@"^[ \t]*#[ \t]*pragma[ \t]+kernel[ \t]+(\w+)", RegexOptions.Multiline);

        static string[] ParseKernels(string source)
        {
            var kernels = new List<string>();
            foreach (Match m in s_Kernel.Matches(source))
                if (!kernels.Contains(m.Groups[1].Value)) kernels.Add(m.Groups[1].Value);
            return kernels.ToArray();
        }

        internal static ComputeShader FromFile(string file, string name, string source)
        {
            ComputeShader shader;
            using (ObjectRegistry.AsAssets())
                shader = new ComputeShader { m_Name = name, m_File = file, IsPersistentAsset = true, hideFlags = HideFlags.NotEditable };
            shader.m_Kernels = ParseKernels(source);
            return shader;
        }

        internal bool ReloadImported(string assetName)
        {
            if (string.IsNullOrEmpty(m_File) || !System.IO.File.Exists(m_File)) return false;
            var source = System.IO.File.ReadAllText(m_File);
            m_Kernels = ParseKernels(source);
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

        public void SetFloat(int nameID, float val) => m_Values[nameID] = val;
        public void SetFloat(string name, float val) => SetFloat(Shader.PropertyToID(name), val);
        public void SetInt(int nameID, int val) => m_Values[nameID] = val;
        /// <summary>A value kept boxed by its caller (an integer, a float, a vector or a matrix):
        /// set per dispatch without a new box each time; a box its caller changes in place is
        /// read as it is when a dispatch is made.</summary>
        internal void SetBoxed(int nameID, object boxed) =>
            m_Values[nameID] = boxed is int || boxed is float || boxed is Vector4 || boxed is Matrix4x4
                ? boxed : throw new ArgumentException("not a boxed integer, float, vector or matrix", nameof(boxed));
        public void SetInt(string name, int val) => SetInt(Shader.PropertyToID(name), val);
        public void SetBool(int nameID, bool val) => m_Values[nameID] = val ? 1 : 0;
        public void SetBool(string name, bool val) => SetBool(Shader.PropertyToID(name), val);
        public void SetVector(int nameID, Vector4 val) => m_Values[nameID] = val;
        public void SetVector(string name, Vector4 val) => SetVector(Shader.PropertyToID(name), val);
        public void SetMatrix(int nameID, Matrix4x4 val) => m_Values[nameID] = val;
        public void SetMatrix(string name, Matrix4x4 val) => SetMatrix(Shader.PropertyToID(name), val);
        public void SetVectorArray(int nameID, Vector4[] values) => SetArray(nameID, values);
        public void SetVectorArray(string name, Vector4[] values) => SetVectorArray(Shader.PropertyToID(name), values);
        public void SetMatrixArray(int nameID, Matrix4x4[] values) => SetArray(nameID, values);
        public void SetMatrixArray(string name, Matrix4x4[] values) => SetMatrixArray(Shader.PropertyToID(name), values);
        /// <summary>Consecutive floats from the variable's offset (an HLSL float array's elements are
        /// 16 bytes apart: pass 4 floats per element).</summary>
        public void SetFloats(int nameID, params float[] values) => SetArray(nameID, values);
        public void SetFloats(string name, params float[] values) => SetFloats(Shader.PropertyToID(name), values);
        public void SetInts(int nameID, params int[] values) => SetArray(nameID, values);
        public void SetInts(string name, params int[] values) => SetInts(Shader.PropertyToID(name), values);

        /// <summary>Keeps a copy of an array value: the shader takes the elements the array has at
        /// the call, so a caller may reuse its array for the next variable (the GPU Resident
        /// Drawer sets its wind parameter and history addresses from one scratch array). The copy
        /// of the variable's previous value is reused when it has the same length (a dispatch
        /// takes the values it needs when it is made).</summary>
        void SetArray<T>(int nameID, T[] values)
        {
            if (values is null)
            {
                m_Values[nameID] = null;
                return;
            }
            if (!(m_Values.TryGetValue(nameID, out var held) && held is T[] copy && copy.Length == values.Length))
                copy = new T[values.Length];
            Array.Copy(values, copy, values.Length);
            m_Values[nameID] = copy;
        }

        // ------------------------------------------------------------ resources

        public void SetTexture(int kernelIndex, int nameID, Texture texture, int mipLevel)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = (texture, mipLevel);
        }

        public void SetTexture(int kernelIndex, int nameID, Texture texture) => SetTexture(kernelIndex, nameID, texture, 0);
        public void SetTexture(int kernelIndex, string name, Texture texture) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, 0);
        public void SetTexture(int kernelIndex, string name, Texture texture, int mipLevel) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, mipLevel);

        /// <summary>A render texture and the element of it the kernel reads. Multisampled Depth
        /// bindings select the samples of a bindTextureMS target on the measured rendering profile.
        /// Other Depth and Stencil bindings remain unsupported and report their default binding.</summary>
        public void SetTexture(int kernelIndex, int nameID, RenderTexture texture, int mipLevel, RenderTextureSubElement element)
        {
            if (Compat.RenderingMeasured && texture != null && texture.bindTextureMS
                && texture.antiAliasing > 1 && element == RenderTextureSubElement.Depth)
            {
                Kernel(kernelIndex);
                m_Bound[(kernelIndex, nameID)] = ((Texture)texture, mipLevel, element);
                return;
            }
            SetTexture(kernelIndex, nameID, texture, mipLevel);
            if (texture == null) return;
            if (element == RenderTextureSubElement.Depth)
                Stubs.Ignored("ComputeShader.SetTexture(RenderTextureSubElement.Depth)", UnselectedElement);
            else if (element == RenderTextureSubElement.Stencil)
                Stubs.Ignored("ComputeShader.SetTexture(RenderTextureSubElement.Stencil)", UnselectedElement);
        }

        public void SetTexture(int kernelIndex, string name, RenderTexture texture, int mipLevel, RenderTextureSubElement element) => SetTexture(kernelIndex, Shader.PropertyToID(name), texture, mipLevel, element);

        const string UnselectedElement = "is not honoured yet: the render texture is bound to the kernel as with RenderTextureSubElement.Default";

        public void SetTextureFromGlobal(int kernelIndex, int nameID, int globalTextureNameID)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = globalTextureNameID;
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
            m_Bound[(kernelIndex, nameID)] = buffer;
        }

        public void SetBuffer(int kernelIndex, int nameID, GraphicsBuffer buffer)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = buffer;
        }

        public void SetBuffer(int kernelIndex, string name, ComputeBuffer buffer) => SetBuffer(kernelIndex, Shader.PropertyToID(name), buffer);

        /// <summary>A buffer by its handle (CommandBuffer.SetComputeBufferParam).</summary>
        internal void SetBuffer(int kernelIndex, int nameID, GraphicsBufferHandle bufferHandle)
        {
            Kernel(kernelIndex);
            m_Bound[(kernelIndex, nameID)] = bufferHandle;
        }

        /// <summary>The suffix of the int property a constant buffer's byte offset goes in: the
        /// renderer fills the cbuffer of the name from the buffer at that offset.</summary>
        internal const string ConstantOffsetSuffix = "@offset";

        /// <summary>A constant buffer bound to the cbuffer of the name in every kernel, read from
        /// <paramref name="offset"/> bytes (measured: cmdbuffers cmd.cbuffer.*), retaining the GPU
        /// buffer so preceding dispatches and copies are observed.</summary>
        public void SetConstantBuffer(int nameID, ComputeBuffer buffer, int offset, int size) => SetConstantBuffer(nameID, (object)buffer, offset, size);
        public void SetConstantBuffer(string name, ComputeBuffer buffer, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), (object)buffer, offset, size);
        public void SetConstantBuffer(int nameID, GraphicsBuffer buffer, int offset, int size) => SetConstantBuffer(nameID, (object)buffer, offset, size);
        public void SetConstantBuffer(string name, GraphicsBuffer buffer, int offset, int size) => SetConstantBuffer(Shader.PropertyToID(name), (object)buffer, offset, size);

        void SetConstantBuffer(int nameID, object buffer, int offset, int size)
        {
            m_Values[nameID] = buffer;
            var name = Shader.IdToName(nameID);
            if (name != null)
            {
                m_Values[Shader.PropertyToID(name + ConstantOffsetSuffix)] = offset;
                m_Values[Shader.PropertyToID(name + "@size")] = size;
            }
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
            var keywords = string.Join(" ", m_Keywords);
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
            GfxStream.Dispatch(m_File, kernel, string.Join(" ", m_Keywords), threadGroupsX, threadGroupsY, threadGroupsZ, properties);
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
            GfxStream.Dispatch(m_File, kernel, string.Join(" ", m_Keywords), 0, 0, 0, properties, args.Handle, argsOffset);
        }

        static readonly List<GfxStream.DispatchProperty> s_Properties = new List<GfxStream.DispatchProperty>();

        /// <summary>The dispatch's properties, handles resolved (resolving can upload, which must
        /// come before the command).</summary>
        internal List<GfxStream.DispatchProperty> Properties(int kernelIndex, Dictionary<int, object> overrides)
        {
            s_Properties.Clear();
            void Add(int id, object value)
            {
                var name = Shader.IdToName(id);
                if (name == null) return;
                var p = new GfxStream.DispatchProperty { Name = name };
                switch (value)
                {
                    case float f: p.Kind = GfxStream.FloatKind; p.Vector = new Vector4(f, 0, 0, 0); break;
                    case int i: p.Kind = GfxStream.IntKind; p.Int = i; break;
                    case Vector4 v: p.Kind = GfxStream.VectorKind; p.Vector = v; break;
                    case Matrix4x4 m: p.Kind = GfxStream.MatrixKind; p.Matrix = m; break;
                    // SetFloats/SetInts: consecutive values from the variable's offset.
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
            foreach (var v in m_Values) if (overrides == null || !overrides.ContainsKey(v.Key)) Add(v.Key, v.Value);
            if (overrides != null) foreach (var v in overrides) Add(v.Key, v.Value);
            foreach (var b in m_Bound)
            {
                if (b.Key.Kernel != kernelIndex) continue;
                var value = b.Value is int globalId ? (Shader.GetGlobalTexture(globalId), 0) : b.Value;
                Add(b.Key.Name, value);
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
                UnityEditor.AssetPostprocessing.EnsurePreprocessed(info.Path, "compute", info.Guid);
            var source = System.IO.File.ReadAllText(info.File);
            var shader = UnityEngine.ComputeShader.FromFile(info.File, System.IO.Path.GetFileNameWithoutExtension(info.Path), source);
            var file = new LoadedFile { MainObject = shader };
            file.Objects[FileId] = shader;
            return file;
        }
    }
}
