using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class Material
    {
        /// <summary>The keywords its shader declares that are on (sorted), then the names it does
        /// not declare (sorted, as often and as empty as given; canonical mat.*.shaderKeywords and
        /// saved.*). Changing the shader sorts them out again by the new shader's space. While the
        /// space is not known: every name once, sorted, as before.</summary>
        public string[] shaderKeywords
        {
            get
            { MainThreadCheck.Check("GetShaderKeywords");
                var (valid, invalid) = SerializedKeywords();
                valid.AddRange(invalid);
                return valid.ToArray();
            }
            set
            { MainThreadCheck.Check("SetShaderKeywords");
                OwnKeywords();
                StopMeasuringPropertyStorage();
                m_Keywords.Clear();
                m_KeywordExtras.Clear();
                if (value != null)
                    foreach (var k in value)
                        if (k != null && (k.Length == 0 || !m_Keywords.Add(k))) m_KeywordExtras.Add(k);
                MarkDirty();
            }
        }

        /// <summary>The keywords as the material stores them (m_ValidKeywords, m_InvalidKeywords):
        /// those its shader declares that are on, and the others, each sorted.</summary>
        internal (List<string> Valid, List<string> Invalid) SerializedKeywords()
        {
            Inherit();
            var declarations = KeywordDeclarations;
            var valid = new List<string>();
            var invalid = new List<string>();
            foreach (var k in m_Keywords)
                if (k.Length > 0) (declarations == null || declarations.IndexOf(k) >= 0 ? valid : invalid).Add(k);
            if (declarations != null)
                foreach (var k in m_KeywordExtras) if (declarations.IndexOf(k) < 0) invalid.Add(k);
            valid.Sort(StringComparer.Ordinal);
            invalid.Sort(StringComparer.Ordinal);
            return (valid, invalid);
        }

        /// <summary>The disabled passes as stored (<see cref="DisabledPassList"/>).</summary>
        internal IEnumerable<string> DisabledPassNames()
        {
            if (m_DisabledPasses == null) yield break;
            for (int i = 0; i < m_DisabledPasses.Count; i++) yield return m_DisabledPasses[i];
        }

        /// <summary>The shader's keyword space when it is known (null: not known, every name then
        /// counts as declared, as before declarations were read).</summary>
        internal Unbound.Runtime.ShaderDeclarations KeywordDeclarations
        {
            get
            {
                var d = m_Shader != null ? Unbound.Runtime.ShaderDeclarations.Of(m_Shader) : null;
                return d != null && d.KeywordsKnown ? d : null;
            }
        }

        /// <summary>A keyword set from script: a variant then has its own keywords (it took its
        /// parent's until now) instead of taking the parent's again later.</summary>
        void OwnKeywords()
        {
            if (m_Parent == null) return;
            Inherit();
            m_InheritKeywords = false;
        }

        // ------------------------------------------------------------------ keywords

        public void EnableKeyword(string keyword)
        {
            MainThreadCheck.Check("EnableKeyword");
            OwnKeywords();
            if (m_Keywords.Add(keyword))
            {
                RecordProfilerEnableKeyword(keyword);
                MarkDirty();
            }
        }

        public void DisableKeyword(string keyword)
        {
            OwnKeywords();
            if (m_Keywords.Remove(keyword))
            {
                RecordProfilerDisableKeyword(keyword);
                MarkDirty();
            }
        }

        /// <summary>Whether a keyword its shader declares is on: a name a known space does not
        /// declare is not, even when set (canonical mat.IsKeywordEnabled(NOT_DECLARED),
        /// saved.IsKeywordEnabled(STALE_KW)).</summary>
        public bool IsKeywordEnabled(string keyword)
        {
            if (!Inherited().m_Keywords.Contains(keyword)) return false;
            var declarations = KeywordDeclarations;
            return declarations == null || declarations.IndexOf(keyword) >= 0;
        }

        /// <summary>The LightMode tags of passes disabled on this material, compared
        /// case-insensitively (measured: tests/projects/builtinrp passes.*): the renderer skips
        /// them (built-in forward, shadow caster and depth passes, renderer lists).</summary>
        DisabledPassList m_DisabledPasses { get => m_State.m_DisabledPasses; set => m_State.m_DisabledPasses = value; }

        internal bool HasDisabledPasses => m_DisabledPasses != null && m_DisabledPasses.Count > 0;

        /// <summary>Whether passes with this LightMode are disabled on the material.</summary>
        internal bool PassDisabled(string lightMode) => m_DisabledPasses != null && lightMode != null && m_DisabledPasses.Contains(lightMode);

        public void SetShaderPassEnabled(string passName, bool enabled)
        {
            if (passName == null) return;
            bool changed = enabled
                ? m_DisabledPasses != null && m_DisabledPasses.Remove(passName)
                : (m_DisabledPasses ??= new DisabledPassList()).Add(passName);
            // GPU-driven rendering keeps whether the motion vectors pass is enabled.
            if (changed)
            {
                RecordProfilerPassToggle(passName, enabled);
                MarkChanged();
            }
        }

        public bool GetShaderPassEnabled(string passName) => passName == null || m_DisabledPasses == null || !m_DisabledPasses.Contains(passName);

        /// <summary>
        /// The pass names of a shader whose LOD limit leaves no SubShader in reach
        /// (<see cref="Shader.IsLodHidden"/>: the renderer draws none, its pass list is the
        /// error shader's): those of the SubShader <see cref="passCount"/> counts
        /// (<see cref="Shader.ActivePassNames"/>; canonical tests/projects/shaderpasscount
        /// case.global25.*.mat.findPass: the first SubShader's passes are found). Null while the
        /// renderer draws a SubShader: pass indices are then the renderer's, including slots
        /// for generated surface passes whose programs are not supported yet.
        /// </summary>
        List<string> HiddenPassNames(string api) =>
            m_Shader != null && m_Shader.IsLodHidden ? m_Shader.ActivePassNames(api) : null;

        static string FormatPassName(string name, int pass, bool formatUnnamed) =>
            formatUnnamed && name.Length == 0
                ? "<Unnamed Pass " + pass.ToString(System.Globalization.CultureInfo.InvariantCulture) + ">"
                : name;

        static bool MatchesPassName(string name, int pass, bool formatUnnamed, string passName)
        {
            if (name.Length > 0)
                return string.Equals(name, passName, StringComparison.OrdinalIgnoreCase);
            if (!formatUnnamed)
                return false;
            const string prefix = "<Unnamed Pass ";
            if (passName.Length <= prefix.Length + 1
                || !passName.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)
                || passName[passName.Length - 1] != '>')
                return false;
            var digits = passName.AsSpan(prefix.Length, passName.Length - prefix.Length - 1);
            if (digits.Length > 1 && digits[0] == '0')
                return false;
            return int.TryParse(digits, System.Globalization.NumberStyles.None,
                System.Globalization.CultureInfo.InvariantCulture, out int parsed) && parsed == pass;
        }

        /// <summary>A pass's name; empty out of range. On Unity 6000.0 an in-range unnamed pass
        /// formats as <c>&lt;Unnamed Pass N&gt;</c> (tests/projects/shadersubselection
        /// `excluded.ExclNoFall.passName0`), and when the renderer did not select a matching
        /// SubShader (for pipeline, LOD or device exclusion) pass names answer from the declared
        /// active SubShader.</summary>
        public string GetPassName(int pass)
        {
            bool measured = Unbound.Runtime.Compat.ShaderSubShaderSelectionMeasured;
            if (HiddenPassNames("Material.GetPassName") is { } names)
                return pass >= 0 && pass < names.Count ? FormatPassName(names[pass], pass, measured) : "";
            var info = Unbound.Runtime.ShaderPassInfo.Of(m_Shader);
            if (info != null)
            {
                if (measured && !info.Found && m_Shader?.ActivePassNames("Material.GetPassName", allowRenderPipeline: true) is { } activeNames)
                    return pass >= 0 && pass < activeNames.Count ? FormatPassName(activeNames[pass], pass, true) : "";
                return pass >= 0 && pass < info.Passes.Count ? FormatPassName(info.Passes[pass].Name, pass, measured && info.Found) : "";
            }
            if (m_Shader?.ActivePassNames("Material.GetPassName", allowRenderPipeline: true) is { } declared)
                return pass >= 0 && pass < declared.Count ? FormatPassName(declared[pass], pass, measured) : "";
            return "";
        }

        /// <summary>The first pass of that name, compared case-insensitively as Unity does; -1
        /// when there is none. On Unity 6000.0 an unnamed pass matches its formatted
        /// <c>&lt;Unnamed Pass N&gt;</c> name as returned by <see cref="GetPassName"/>.</summary>
        public int FindPass(string passName)
        {
            if (string.IsNullOrEmpty(passName)) return -1;
            bool measured = Unbound.Runtime.Compat.ShaderSubShaderSelectionMeasured;
            if (HiddenPassNames("Material.FindPass") is { } names)
            {
                for (int i = 0; i < names.Count; i++)
                    if (MatchesPassName(names[i], i, measured, passName)) return i;
                return -1;
            }
            var info = Unbound.Runtime.ShaderPassInfo.Of(m_Shader);
            if (info != null)
            {
                if (measured && !info.Found
                    && m_Shader?.ActivePassNames("Material.FindPass", allowRenderPipeline: true) is { } activeNames)
                {
                    for (int i = 0; i < activeNames.Count; i++)
                        if (MatchesPassName(activeNames[i], i, true, passName)) return i;
                    return -1;
                }
                bool formatUnnamed = measured && info.Found;
                for (int i = 0; i < info.Passes.Count; i++)
                    if (MatchesPassName(info.Passes[i].Name, i, formatUnnamed, passName)) return i;
                return -1;
            }
            if (m_Shader?.ActivePassNames("Material.FindPass", allowRenderPipeline: true) is { } declared)
            {
                for (int i = 0; i < declared.Count; i++)
                    if (MatchesPassName(declared[i], i, measured, passName)) return i;
            }
            return -1;
        }

        public void SetOverrideTag(string tag, string val)
        {
            if (string.IsNullOrEmpty(val)) m_Tags.Remove(tag);
            else m_Tags[tag] = val;
        }

        /// <summary>
        /// A tag: the material's override, else its shader's. Without fallbacks, the tag of the
        /// SubShader the shader's queries answer from (<see cref="Shader.ActiveSubShader"/>: also
        /// a Fallback's, the first SubShader when none is in reach). With them, the first
        /// SubShader carrying the tag among the shader's own then its Fallback chain's, in
        /// order and whatever its LOD or RenderPipeline tag (canonical
        /// tests/projects/shaderpasscount case.*.mat.subTag / mat.subTagFallbacks: SubShader 0's
        /// tag under every limit, a pipeline-tagged one included; tests/projects/graphicsgaps
        /// select.*.tag / tagFallbacks under URP and other pipeline tags). The renderer's drawn
        /// SubShader while the declarations or, without fallbacks, the selection are unknown.
        /// </summary>
        public string GetTag(string tag, bool searchFallbacks, string defaultValue)
        {
            if (m_Tags.TryGetValue(tag, out var value)) return value;
            if (m_Shader != null && tag != null)
            {
                if (!searchFallbacks)
                {
                    if (m_Shader.ActiveSubShader("Material.GetTag", "follows the renderer's SubShader") is { } active)
                        return Unbound.Runtime.ShaderDeclarations.Tag(active.Tags, tag) ?? defaultValue;
                }
                else
                {
                    var d = Unbound.Runtime.ShaderDeclarations.Of(m_Shader);
                    if (d.SubShadersKnown && d.SubShaders.Count > 0)
                    {
                        foreach (var sub in d.SubShaders)
                            if (Unbound.Runtime.ShaderDeclarations.Tag(sub.Tags, tag) is { } found) return found;
                        return defaultValue;
                    }
                }
            }
            var info = Unbound.Runtime.ShaderPassInfo.Of(m_Shader);
            if (info != null)
            {
                if ((searchFallbacks || info.DrawnShader == m_Shader.SourceName) && info.Tags.TryGetValue(tag, out var shaderValue)) return shaderValue;
                return defaultValue;
            }
            return tag == "RenderType" ? (renderQueue >= 2500 ? "Transparent" : "Opaque") : defaultValue;
        }

        public string GetTag(string tag, bool searchFallbacks) => GetTag(tag, searchFallbacks, "");

        /// <summary>A tag of the SubShader the renderer draws (an override tag first), null
        /// without it: what renderer lists match their per-tag state blocks by, read without the
        /// public query's bookkeeping.</summary>
        internal string DrawnSubShaderTag(string tag)
        {
            if (m_Tags.TryGetValue(tag, out var value)) return value;
            var info = m_Shader != null ? Unbound.Runtime.ShaderPassInfo.Of(m_Shader) : null;
            return info != null && info.DrawnShader == m_Shader.SourceName && info.Tags.TryGetValue(tag, out var drawn) ? drawn : null;
        }

        /// <summary>Silent render queue lookup checking custom queue, cached active SubShader Queue
        /// tag, resolved pass-info Queue tag, and fallback shader queue without emitting stub
        /// warnings or allocating on steady-state frames.</summary>
        internal int SilentRenderQueue()
        {
            int custom = Inherited().m_CustomRenderQueue;
            if (custom >= 0) return custom;
            if (m_Shader == null) return 2000;
            if (m_Shader.SilentSelectedQueue() is int selected) return selected;
            var info = Unbound.Runtime.ShaderPassInfo.Of(m_Shader);
            if (info != null && info.Tags.TryGetValue("Queue", out var infoTag) && !string.IsNullOrEmpty(infoTag))
                return Unbound.Runtime.ShaderLab.QueueTag(infoTag);
            return m_Shader.m_RenderQueue >= 0 ? m_Shader.m_RenderQueue : 2000;
        }

        /// <summary>Silent SubShader tag lookup checking material tag overrides, declared active
        /// SubShader tags, and resolved pass-info tags without emitting stub warnings.</summary>
        internal string SilentSubShaderTag(string tag)
        {
            if (m_Tags.TryGetValue(tag, out var value)) return value;
            if (m_Shader != null)
            {
                var active = m_Shader.ActiveSubShader(null, null);
                if (active == null)
                {
                    var decl = Unbound.Runtime.ShaderDeclarations.Of(m_Shader);
                    if (decl.SubShadersKnown && decl.SubShaders.Count > 0)
                    {
                        var first = decl.SubShaders[0];
                        if (first.Lod == null
                            && Unbound.Runtime.ShaderDeclarations.RunsUnder(
                                Unbound.Runtime.ShaderDeclarations.Tag(first.Tags, "RenderPipeline"), Shader.globalRenderPipeline))
                            active = first;
                    }
                }
                if (active != null && Unbound.Runtime.ShaderDeclarations.Tag(active.Tags, tag) is { } declValue)
                    return declValue;
                var info = Unbound.Runtime.ShaderPassInfo.Of(m_Shader);
                if (info != null && info.DrawnShader == m_Shader.SourceName && info.Tags.TryGetValue(tag, out var drawn))
                    return drawn;
            }
            return null;
        }

        /// <summary>Activates a pass for GL drawing and Graphics.DrawMeshNow.</summary>
        public bool SetPass(int pass)
        {
            ValidateDeferredEditor();
            ObserveProfilerPass(pass, useActivePipeline: true);
            Unbound.Runtime.Immediate.PassMaterial = this;
            Unbound.Runtime.Immediate.PassIndex = pass;
            return true;
        }
    }
}
