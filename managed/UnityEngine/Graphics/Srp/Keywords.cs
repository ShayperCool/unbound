using System;
using System.Collections.Generic;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public sealed partial class Shader
    {
        public LocalKeywordSpace keywordSpace => new LocalKeywordSpace(GetInstanceID());

        // A GlobalKeyword that names no global keyword stands for nothing (canonical
        // global.IsKeywordEnabled(GLOBAL_A): enabling it leaves the name disabled).
        public static void EnableKeyword(in GlobalKeyword keyword)
        {
            if (keyword.m_Index != uint.MaxValue) EnableKeyword(keyword.name);
        }

        public static void DisableKeyword(in GlobalKeyword keyword)
        {
            if (keyword.m_Index != uint.MaxValue) DisableKeyword(keyword.name);
        }

        public static void SetKeyword(in GlobalKeyword keyword, bool value)
        {
            if (value) EnableKeyword(keyword);
            else DisableKeyword(keyword);
        }

        public static bool IsKeywordEnabled(in GlobalKeyword keyword) => keyword.m_Index != uint.MaxValue && IsKeywordEnabled(keyword.name);

        /// <summary>The enabled global keywords, in the order the keywords came to exist (the
        /// canonical records them sorted: Unity's registry order is not measured). None is enabled
        /// by this side at startup: which ones the engine enables depends on quality, pipeline and
        /// context.</summary>
        public static GlobalKeyword[] enabledGlobalKeywords
        {
            get
            {
                var list = new List<GlobalKeyword>();
                if (Unbound.Runtime.Compat.BuiltinGlobalKeywords == null)
                {
                    // Not measured: the name-based answer.
                    foreach (var k in s_GlobalKeywords) list.Add(new GlobalKeyword(k));
                    return list.ToArray();
                }
                var names = GlobalKeywordNames();
                foreach (var k in names) if (s_GlobalKeywords.Contains(k)) list.Add(GlobalKeyword.Existing(k));
                foreach (var k in s_GlobalKeywords) if (!names.Contains(k)) list.Add(GlobalKeyword.Existing(k));
                return list.ToArray();
            }
        }

        /// <summary>Every global keyword: the engine's built-in ones, then those made by
        /// <see cref="GlobalKeyword.Create"/> or by enabling a name (canonical global.all.*,
        /// global.create.*). Not measured for the release: the enabled ones, as before.</summary>
        public static GlobalKeyword[] globalKeywords
        {
            get
            {
                if (Unbound.Runtime.Compat.BuiltinGlobalKeywords == null) return enabledGlobalKeywords;
                var names = GlobalKeywordNames();
                var list = new GlobalKeyword[names.Count];
                for (int i = 0; i < list.Length; i++) list[i] = GlobalKeyword.Existing(names[i]);
                return list;
            }
        }
    }

    public partial class Material
    {
        public void EnableKeyword(in LocalKeyword keyword) => SetKeyword(keyword, true);
        public void DisableKeyword(in LocalKeyword keyword) => SetKeyword(keyword, false);

        /// <summary>Sets a keyword of the shader's space (canonical mat.otherSpace: one of another
        /// shader's space logs an error and changes nothing; one the space lacks changes nothing).
        /// While the shader's keywords are not known: by name, as before.</summary>
        public void SetKeyword(in LocalKeyword keyword, bool value)
        {
            if (KeywordDeclarations != null)
            {
                if (keyword.m_SpaceInfo != shader.keywordSpace)
                {
                    Debug.LogError("Local keyword " + keyword.name + " comes from a different shader.");
                    return;
                }
                if (keyword.m_SpaceInfo.IndexOf(keyword.name) < 0) return;
            }
            if (value) EnableKeyword(keyword.name);
            else DisableKeyword(keyword.name);
        }

        public bool IsKeywordEnabled(in LocalKeyword keyword)
        {
            if (KeywordDeclarations == null) return IsKeywordEnabled(keyword.name);
            return keyword.m_SpaceInfo == shader.keywordSpace && keyword.m_SpaceInfo.IndexOf(keyword.name) >= 0 && IsKeywordEnabled(keyword.name);
        }

        /// <summary>The keywords of the shader's space that are on, in the space's order (canonical
        /// mat.*.enabledKeywords); while the space is not known, every name that is on, sorted.</summary>
        public LocalKeyword[] enabledKeywords
        {
            get
            {
                Inherit();
                var list = new List<LocalKeyword>();
                if (shader == null) return list.ToArray();
                var space = shader.keywordSpace;
                var declarations = KeywordDeclarations;
                if (declarations == null)
                {
                    var names = new List<string>(m_Keywords);
                    names.Sort(StringComparer.Ordinal);
                    foreach (var k in names) list.Add(new LocalKeyword(space, k, -1));
                    return list.ToArray();
                }
                for (int i = 0; i < declarations.Keywords.Count; i++)
                    if (m_Keywords.Contains(declarations.Keywords[i].Name)) list.Add(new LocalKeyword(space, declarations.Keywords[i].Name, i));
                return list.ToArray();
            }
            set
            {
                OwnKeywords();
                var declarations = KeywordDeclarations;
                if (declarations == null)
                {
                    m_Keywords.Clear();
                    m_KeywordExtras.Clear();
                    if (value != null) foreach (var k in value) if (!string.IsNullOrEmpty(k.name)) m_Keywords.Add(k.name);
                }
                else
                {
                    // Replaces the declared keywords that are on; names the shader does not declare
                    // stay (canonical mat.setEnabled.shaderKeywords).
                    m_Keywords.RemoveWhere(k => declarations.IndexOf(k) >= 0);
                    if (value != null)
                        foreach (var k in value)
                            if (k.m_SpaceInfo == shader.keywordSpace && k.m_SpaceInfo.IndexOf(k.name) >= 0) m_Keywords.Add(k.name);
                }
                RecordProfilerEnabledLocalKeywords(declarations);
                MarkDirty();
            }
        }
    }

    public sealed partial class ComputeShader
    {
        public LocalKeywordSpace keywordSpace => new LocalKeywordSpace(GetInstanceID());

        public void EnableKeyword(in LocalKeyword keyword) => EnableKeyword(keyword.name);
        public void DisableKeyword(in LocalKeyword keyword) => DisableKeyword(keyword.name);

        public void SetKeyword(in LocalKeyword keyword, bool value)
        {
            if (value) EnableKeyword(keyword.name);
            else DisableKeyword(keyword.name);
        }

        public bool IsKeywordEnabled(in LocalKeyword keyword) => IsKeywordEnabled(keyword.name);

        /// <summary>The enabled keywords, in the keyword space's order (canonical
        /// compute.enabledKeywords).</summary>
        public LocalKeyword[] enabledKeywords
        {
            get
            {
                var space = keywordSpace;
                var list = new List<LocalKeyword>();
                foreach (var (name, index) in KeywordsInSpaceOrder()) list.Add(new LocalKeyword(space, name, index));
                return list.ToArray();
            }
            set
            {
                var names = new List<string>();
                if (value != null)
                    foreach (var k in value)
                        if (k.m_SpaceInfo == keywordSpace ? k.m_SpaceInfo.Has(k.name) : !string.IsNullOrEmpty(k.name)) names.Add(k.name);
                shaderKeywords = names.ToArray();
            }
        }
    }
}

namespace UnityEngine.Rendering
{
    public partial class CommandBuffer
    {
        public void EnableKeyword(in GlobalKeyword keyword) => AddCmd(new Cmd { Kind = CmdKind.EnableGlobalKeyword, Obj0 = keyword.name }, 12);
        public void DisableKeyword(in GlobalKeyword keyword) => AddCmd(new Cmd { Kind = CmdKind.DisableGlobalKeyword, Obj0 = keyword.name }, 12);

        public void SetKeyword(in GlobalKeyword keyword, bool value) =>
            AddCmd(new Cmd { Kind = value ? CmdKind.EnableGlobalKeyword : CmdKind.DisableGlobalKeyword, Obj0 = keyword.name }, 12);

        public void EnableKeyword(Material material, in LocalKeyword keyword) =>
            AddCmd(new Cmd { Kind = CmdKind.EnableMaterialKeyword, Obj0 = material, Obj1 = keyword.name }, 12);
        public void DisableKeyword(Material material, in LocalKeyword keyword) =>
            AddCmd(new Cmd { Kind = CmdKind.DisableMaterialKeyword, Obj0 = material, Obj1 = keyword.name }, 12);

        public void SetKeyword(Material material, in LocalKeyword keyword, bool value) =>
            AddCmd(new Cmd { Kind = value ? CmdKind.EnableMaterialKeyword : CmdKind.DisableMaterialKeyword, Obj0 = material, Obj1 = keyword.name }, 12);

        public void EnableKeyword(ComputeShader computeShader, in LocalKeyword keyword) =>
            AddCmd(new Cmd { Kind = CmdKind.EnableComputeKeyword, Obj0 = computeShader, Obj1 = keyword.name }, 12);
        public void DisableKeyword(ComputeShader computeShader, in LocalKeyword keyword) =>
            AddCmd(new Cmd { Kind = CmdKind.DisableComputeKeyword, Obj0 = computeShader, Obj1 = keyword.name }, 12);

        public void SetKeyword(ComputeShader computeShader, in LocalKeyword keyword, bool value) =>
            AddCmd(new Cmd { Kind = value ? CmdKind.EnableComputeKeyword : CmdKind.DisableComputeKeyword, Obj0 = computeShader, Obj1 = keyword.name }, 12);

        // Profiler samples: nothing a game observes (no profiler is attached) but their size
        // (measured: tests/projects/runtimeapis size.*_sample_marker).
        [global::System.Diagnostics.Conditional("ENABLE_PROFILER")]
        public void BeginSample(Unity.Profiling.ProfilerMarker marker) => Grow(16);
        [global::System.Diagnostics.Conditional("ENABLE_PROFILER")]
        public void EndSample(Unity.Profiling.ProfilerMarker marker) => Grow(16);

        /// <summary>When executed, the texture's <c>updateCount</c> goes up (only a texture object
        /// has one to read; temporaries and built-in targets have none).</summary>
        public void IncrementUpdateCount(RenderTargetIdentifier dest) =>
            AddCmd(new Cmd { Kind = CmdKind.IncrementUpdateCount, Int0 = AddTarget(dest) }, 16);

        public void SetShadowSamplingMode(RenderTargetIdentifier shadowmap, ShadowSamplingMode mode) =>
            AddCmd(new Cmd { Kind = CmdKind.SetShadowSamplingMode, Int0 = AddTarget(shadowmap), Int1 = (int)mode });

        /// <summary>Draws a renderer list (made by ScriptableRenderContext.CreateRendererList).</summary>
        public void DrawRendererList(RendererList rendererList) =>
            AddCmd(new Cmd { Kind = CmdKind.DrawRendererList, Int0 = AddRendererList(rendererList) }, 32);

        public void SetupCameraProperties(Camera camera) =>
            AddCmd(new Cmd { Kind = CmdKind.SetupCameraProperties, Obj0 = camera });

        public void InvokeOnRenderObjectCallbacks() =>
            AddCmd(new Cmd { Kind = CmdKind.InvokeOnRenderObjectCallbacks });

        /// <summary>The binding's colors and depth target at the given level, whatever level its
        /// identifiers carry; a negative slice is slice 0 (measured, tests/projects/cmdbuffers
        /// bind.mip.*, bind.slice.*, bind.face). Its arrays are checked when the command is
        /// recorded, with the release's messages (bind.empty, bind.nine, bind.mismatch.*,
        /// bind.load.*); a default binding has no arrays and throws NullReferenceException.
        /// The load and store actions change nothing a later read sees on the GL device
        /// (bind.load.dontCare*, bind.store.*).</summary>
        public void SetRenderTarget(RenderTargetBinding binding, int mipLevel, CubemapFace cubemapFace, int depthSlice)
        {
            CheckThrowOnSetRenderTarget();
            // A default binding has no arrays: the release's NullReferenceException (Mono's message).
            var colors = binding.colorRenderTargets ?? throw Unbound.Runtime.MonoExceptions.NullReference();
            var loads = binding.colorLoadActions ?? throw Unbound.Runtime.MonoExceptions.NullReference();
            var stores = binding.colorStoreActions ?? throw Unbound.Runtime.MonoExceptions.NullReference();
            if (colors.Length < 1)
                throw new ArgumentException($"The number of color render targets must be at least 1, but was {colors.Length}");
            if (colors.Length > SystemInfo.supportedRenderTargetCount)
                throw new ArgumentException($"The number of color render targets ({colors.Length}) and exceeds the maximum supported number of render targets ({SystemInfo.supportedRenderTargetCount})");
            if (loads.Length != colors.Length)
                throw new ArgumentException($"The number of color load actions provided ({loads.Length}) does not match the number of color render targets ({colors.Length})");
            // The release's message names the color count twice.
            if (stores.Length != colors.Length)
                throw new ArgumentException($"The number of color store actions provided ({colors.Length}) does not match the number of color render targets ({colors.Length})");
            foreach (var action in loads) RefuseClearLoad(action);
            RefuseClearLoad(binding.depthLoadAction);
            SetColorTargets(colors, binding.depthRenderTarget, mipLevel,
                cubemapFace != CubemapFace.Unknown ? (int)cubemapFace : System.Math.Max(depthSlice, 0));
        }

        public void SetRenderTarget(RenderTargetBinding binding)
        {
            CheckThrowOnSetRenderTarget();
            SetRenderTarget(binding, 0, CubemapFace.Unknown, 0);
        }

        // ------------------------------------------------------------ render passes

        public void BeginRenderPass(int width, int height, int volumeDepth, int samples, Unity.Collections.NativeArray<AttachmentDescriptor> attachments, int depthAttachmentIndex,
            Unity.Collections.NativeArray<SubPassDescriptor> subPasses, System.ReadOnlySpan<byte> debugNameUtf8)
        {
            // Copy into per-buffer pooled lists so the caller's temporary NativeArrays may be disposed
            // immediately without allocating managed arrays or persistent NativeArrays each frame.
            m_PassAttachments ??= new List<AttachmentDescriptor>();
            m_PassSubPasses ??= new List<SubPassDescriptor>();
            m_PassMetas ??= new List<RenderPassMeta>();
            int attStart = m_PassAttachments.Count;
            int attCount = attachments.IsCreated ? attachments.Length : 0;
            for (int i = 0; i < attCount; i++) m_PassAttachments.Add(attachments[i]);
            int subStart = m_PassSubPasses.Count;
            int subCount = subPasses.IsCreated ? subPasses.Length : 0;
            for (int i = 0; i < subCount; i++) m_PassSubPasses.Add(subPasses[i]);
            int metaIndex = m_PassMetas.Count;
            m_PassMetas.Add(new RenderPassMeta
            {
                Width = width,
                Height = height,
                Samples = samples,
                DepthIndex = depthAttachmentIndex,
                AttStart = attStart,
                AttCount = attCount,
                SubStart = subStart,
                SubCount = subCount,
            });
            AddCmd(new Cmd { Kind = CmdKind.BeginRenderPass, Int0 = metaIndex });
        }

        public void BeginRenderPass(int width, int height, int volumeDepth, int samples, Unity.Collections.NativeArray<AttachmentDescriptor> attachments, int depthAttachmentIndex,
            Unity.Collections.NativeArray<SubPassDescriptor> subPasses) =>
            BeginRenderPass(width, height, volumeDepth, samples, attachments, depthAttachmentIndex, subPasses, default);

        public void BeginRenderPass(int width, int height, int samples, Unity.Collections.NativeArray<AttachmentDescriptor> attachments, int depthAttachmentIndex,
            Unity.Collections.NativeArray<SubPassDescriptor> subPasses) =>
            BeginRenderPass(width, height, 1, samples, attachments, depthAttachmentIndex, subPasses, default);

        public void BeginRenderPass(int width, int height, int samples, Unity.Collections.NativeArray<AttachmentDescriptor> attachments, int depthAttachmentIndex,
            Unity.Collections.NativeArray<SubPassDescriptor> subPasses, System.ReadOnlySpan<byte> debugNameUtf8) =>
            BeginRenderPass(width, height, 1, samples, attachments, depthAttachmentIndex, subPasses, default);

        public void NextSubPass() => AddCmd(new Cmd { Kind = CmdKind.NextSubPass });

        public void EndRenderPass() => AddCmd(new Cmd { Kind = CmdKind.EndRenderPass });

        int m_ActiveSubPassStart, m_ActiveSubPassCount, m_SubPass;
        List<AttachmentDescriptor> m_PassAttachments;
        List<SubPassDescriptor> m_PassSubPasses;
        List<RenderPassMeta> m_PassMetas;

        /// <summary>Clears the render pass descriptor lists (on Clear and Dispose).</summary>
        void ReleaseOwnedArrays()
        {
            m_PassAttachments?.Clear();
            m_PassSubPasses?.Clear();
            m_PassMetas?.Clear();
            m_ActiveSubPassStart = m_ActiveSubPassCount = m_SubPass = 0;
        }
    }
}
