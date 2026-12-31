using System;
using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public partial class Material
    {
        /// <summary>Cached shader-variant and render-state key used by state-change sorting and
        /// SRP Batcher SetPass grouping: identical for materials sharing the same shader, local
        /// keywords (ignoring <c>INSTANCING_ON</c>), and ShaderLab render-state properties.
        /// O(1) zero-allocation lookup when <see cref="m_Version"/> has not changed.</summary>
        /// <summary>Cached single-LightMode pass match, queue, and SRP variant key for hot
        /// renderer-list loops (for example shadow-caster lists across many lights). Invalidates
        /// automatically on material edits, LOD changes, shader reloads, or pass-keyword updates.</summary>
        int m_SingleTagEnabledVersion = -1;
        int m_SingleTagEnabledLod = -1;
        int m_SingleTagEnabledPassGen = -1;
        int m_SingleTagEnabledPassStamp = -1;
        Shader m_SingleTagEnabledShader;
        string m_SingleTagEnabledTag;
        bool m_SingleTagEnabledValue;

        internal bool HasEnabledSingleTagPass(string tag)
        {
            var s = m_State;
            var sh = s.m_Shader;
            if (s.m_Parent == null && PendingEditorValidation == PendingValidation.None
                && sh != null && !sh.m_Destroyed
                && ReferenceEquals(m_SingleTagEnabledShader, sh)
                && m_SingleTagEnabledVersion == m_Version
                && m_SingleTagEnabledLod == Shader.s_LodEpoch
                && m_SingleTagEnabledPassGen == ShaderPassInfo.s_Generation
                && m_SingleTagEnabledPassStamp == sh.CurrentPassKeywordsStamp
                && ReferenceEquals(m_SingleTagEnabledTag, tag))
                return m_SingleTagEnabledValue;
            GetSingleTagDrawInfo(tag, out _, out _, out _, out _, out _, out bool hd, out bool hp);
            bool enabled = hp && !hd;
            sh = m_State.m_Shader;
            if (sh != null && !sh.m_Destroyed)
            {
                m_SingleTagEnabledShader = sh;
                m_SingleTagEnabledVersion = m_Version;
                m_SingleTagEnabledLod = Shader.s_LodEpoch;
                m_SingleTagEnabledPassGen = ShaderPassInfo.s_Generation;
                m_SingleTagEnabledPassStamp = sh.CurrentPassKeywordsStamp;
                m_SingleTagEnabledTag = tag;
                m_SingleTagEnabledValue = enabled;
            }
            else
            {
                m_SingleTagEnabledShader = null;
                m_SingleTagEnabledTag = null;
            }
            return enabled;
        }

        internal void GetSingleTagDrawInfo(string tag, out int queue, out int firstPass, out int passCount,
            out ulong variantKey, out int shaderId, out bool hasDisabled, out bool hasPass)
        {
            var s = m_State;
            if (s.m_Parent != null) Inherit();
            if (PendingEditorValidation != PendingValidation.None) ValidateDeferredEditorForDraw();
            var sh = s.m_Shader;
            if (sh != null && !sh.m_Destroyed)
            {
                if (sh.IsLodHidden)
                {
                    queue = renderQueue;
                    firstPass = -1;
                    passCount = 0;
                    variantKey = 0UL;
                    shaderId = sh.GetInstanceID();
                    hasDisabled = false;
                    hasPass = false;
                    return;
                }
                var passInfo = sh.PassInfo;
                int lodEpoch = Shader.s_LodEpoch;
                int passStamp = sh.CurrentPassKeywordsStamp;
                if (s.m_FastTagVersion == s.m_Version
                    && s.m_FastTagLodEpoch == lodEpoch
                    && s.m_FastTagPassStamp == passStamp
                    && ReferenceEquals(s.m_FastTagPassInfo, passInfo)
                    && (ReferenceEquals(s.m_FastTag, tag) || string.Equals(s.m_FastTag, tag, StringComparison.Ordinal)))
                {
                    queue = s.m_FastTagQueue;
                    firstPass = s.m_FastTagFirstPass;
                    passCount = s.m_FastTagPassCount;
                    variantKey = s.m_FastTagVariantKey;
                    shaderId = s.m_FastTagShaderId;
                    hasDisabled = s.m_FastTagHasDisabled;
                    hasPass = s.m_FastTagHasPass;
                    return;
                }
                queue = renderQueue;
                bool matchedAny;
                if (passInfo != null)
                {
                    firstPass = -1;
                    passCount = 0;
                    for (int p = 0; p < passInfo.Passes.Count; p++)
                    {
                        if (!passInfo.CanDraw(p) || passInfo.LightMode(p) != tag) continue;
                        firstPass = p;
                        passCount = 1;
                        break;
                    }
                    matchedAny = passCount > 0;
                }
                else
                {
                    firstPass = -1;
                    passCount = 1;
                    matchedAny = true;
                }
                hasPass = matchedAny;
                hasDisabled = passInfo != null && HasDisabledPasses && PassDisabled(tag);
                int srpPass = passInfo is { Found: true } && matchedAny ? firstPass : -1;
                if (matchedAny)
                {
                    variantKey = SrpVariantKeyForPass(srpPass, out shaderId);
                }
                else
                {
                    variantKey = 0UL;
                    shaderId = sh.GetInstanceID();
                }
                s.m_FastTag = tag;
                s.m_FastTagPassInfo = passInfo;
                s.m_FastTagVersion = s.m_Version;
                s.m_FastTagLodEpoch = lodEpoch;
                s.m_FastTagPassStamp = sh.CurrentPassKeywordsStamp;
                s.m_FastTagQueue = queue;
                s.m_FastTagShaderId = shaderId;
                s.m_FastTagFirstPass = srpPass;
                s.m_FastTagPassCount = passInfo is { Found: true } ? passCount : 1;
                s.m_FastTagVariantKey = variantKey;
                s.m_FastTagHasPass = hasPass;
                s.m_FastTagHasDisabled = hasDisabled;
                firstPass = s.m_FastTagFirstPass;
                passCount = s.m_FastTagPassCount;
                return;
            }
            queue = renderQueue;
            firstPass = -1;
            passCount = 1;
            variantKey = 0UL;
            shaderId = 0;
            hasDisabled = false;
            hasPass = true;
        }

        /// <summary>Multi-tag equivalent of <see cref="GetSingleTagDrawInfo"/> for renderer lists
        /// with one or more LightMode tags (matches <c>FrameBuilder.MatchListPasses</c> and
        /// <c>FrameBuilder.HasDisabledTagPass</c>).</summary>
        internal void GetTagListDrawInfo(List<string> tags, out int queue, out int firstPass, out int passCount,
            out ulong variantKey, out int shaderId, out bool hasDisabled, out bool hasPass)
        {
            if (tags.Count == 1)
            {
                GetSingleTagDrawInfo(tags[0], out queue, out firstPass, out passCount, out variantKey, out shaderId, out hasDisabled, out hasPass);
                return;
            }
            var s = m_State;
            if (s.m_Parent != null) Inherit();
            if (PendingEditorValidation != PendingValidation.None) ValidateDeferredEditorForDraw();
            var sh = s.m_Shader;
            queue = renderQueue;
            if (sh == null || sh.m_Destroyed)
            {
                firstPass = -1;
                passCount = 1;
                variantKey = 0UL;
                shaderId = 0;
                hasDisabled = false;
                hasPass = true;
                return;
            }
            if (sh.IsLodHidden)
            {
                firstPass = -1;
                passCount = 0;
                variantKey = 0UL;
                shaderId = sh.GetInstanceID();
                hasDisabled = false;
                hasPass = false;
                return;
            }
            var passInfo = sh.PassInfo;
            bool matchedAny;
            if (passInfo != null)
            {
                firstPass = -1;
                passCount = 0;
                ulong matchedMask = 0UL;
                List<int> matchedOverflow = null;
                int totalPasses = passInfo.Passes.Count;
                for (int m = 0; m < tags.Count; m++)
                {
                    var mode = tags[m];
                    for (int p = 0; p < totalPasses; p++)
                    {
                        if (!passInfo.CanDraw(p) || passInfo.LightMode(p) != mode) continue;
                        bool seen;
                        if (p < 64)
                        {
                            ulong bit = 1UL << p;
                            seen = (matchedMask & bit) != 0UL;
                            matchedMask |= bit;
                        }
                        else
                        {
                            matchedOverflow ??= new List<int>();
                            seen = matchedOverflow.Contains(p);
                            if (!seen) matchedOverflow.Add(p);
                        }
                        if (!seen)
                        {
                            if (firstPass < 0) firstPass = p;
                            passCount++;
                        }
                        break;
                    }
                }
                matchedAny = passCount > 0;
                bool anyDisabled = false;
                if (HasDisabledPasses)
                {
                    for (int m = 0; m < tags.Count; m++)
                    {
                        if (PassDisabled(tags[m])) { anyDisabled = true; break; }
                    }
                }
                hasDisabled = anyDisabled;
            }
            else
            {
                firstPass = -1;
                passCount = 1;
                matchedAny = true;
                hasDisabled = false;
            }
            hasPass = matchedAny;
            int srpPass = passInfo is { Found: true } && matchedAny ? firstPass : -1;
            if (matchedAny)
            {
                variantKey = SrpVariantKeyForPass(srpPass, out shaderId);
            }
            else
            {
                variantKey = 0UL;
                shaderId = sh.GetInstanceID();
            }
            firstPass = srpPass;
            passCount = passInfo is { Found: true } ? passCount : 1;
        }

        internal ulong SrpVariantKey(out int shaderId) => SrpVariantKeyForPass(-1, out shaderId);

        /// <summary>Computes a zero-allocation cached SRP Batcher pipeline-variant hash for pass
        /// <paramref name="passIndex"/> (or all keywords when <paramref name="passIndex"/> &lt; 0).
        /// When the shader's active SubShader declares pass-specific keywords, only material keywords
        /// declared by that pass are included, matching Unity's per-pass variant compilation.</summary>
        internal ulong SrpVariantKeyForPass(int passIndex, out int shaderId)
        {
            var s = m_State;
            if (s.m_Parent != null) Inherit();
            var sh = s.m_Shader;
            shaderId = sh != null ? sh.GetInstanceID() : 0;
            if (shaderId == 0)
            {
                s.m_VariantKeyVersion = s.m_Version;
                s.m_VariantShaderId = 0;
                s.m_VariantKey = 0;
                return 0;
            }
            if (passIndex < 0)
            {
                if (s.m_VariantKeyVersion == s.m_Version)
                {
                    shaderId = s.m_VariantShaderId;
                    return s.m_VariantKey;
                }
                ulong allKey = ComputeSrpVariantKeyCore(s, shaderId, null);
                s.m_VariantKeyVersion = s.m_Version;
                s.m_VariantShaderId = shaderId;
                s.m_VariantKey = allKey;
                return allKey;
            }
            int stamp = sh.CurrentPassKeywordsStamp;
            if (stamp != 0 && s.m_PassKeyVersion == s.m_Version && s.m_PassKeyStamp == stamp)
            {
                if (s.m_PassKey0 == passIndex) return s.m_PassVal0;
                if (s.m_PassKey1 == passIndex) return s.m_PassVal1;
                if (s.m_PassKey2 == passIndex) return s.m_PassVal2;
            }
            var passKws = sh.PassRelevantKeywords(passIndex, out stamp);
            ulong h = passKws == null ? SrpVariantKey(out shaderId) : ComputeSrpVariantKeyCore(s, shaderId, passKws);
            if (s.m_PassKeyVersion != s.m_Version || s.m_PassKeyStamp != stamp)
            {
                s.m_PassKeyVersion = s.m_Version;
                s.m_PassKeyStamp = stamp;
                s.m_PassKey0 = passIndex;
                s.m_PassVal0 = h;
                s.m_PassKey1 = -1;
                s.m_PassKey2 = -1;
            }
            else
            {
                s.m_PassKey2 = s.m_PassKey1;
                s.m_PassVal2 = s.m_PassVal1;
                s.m_PassKey1 = s.m_PassKey0;
                s.m_PassVal1 = s.m_PassVal0;
                s.m_PassKey0 = passIndex;
                s.m_PassVal0 = h;
            }
            return h;
        }

        static ulong ComputeSrpVariantKeyCore(MaterialState s, int shaderId, HashSet<string> passKeywords)
        {
            ulong h = 14695981039346656037UL;
            h = (h ^ (uint)shaderId) * 1099511628211UL;
            // Order-independent keyword hash (XOR + sum over per-keyword FNV-1a hashes).
            ulong kwXor = 0;
            ulong kwSum = 0;
            int kwCount = 0;
            foreach (var kw in s.m_Keywords)
            {
                if (kw == "INSTANCING_ON") continue;
                if (passKeywords != null && !passKeywords.Contains(kw)) continue;
                ulong kh = 14695981039346656037UL;
                for (int i = 0; i < kw.Length; i++)
                    kh = (kh ^ kw[i]) * 1099511628211UL;
                kwXor ^= kh;
                kwSum += kh;
                kwCount++;
            }
            h = (h ^ kwXor) * 1099511628211UL;
            h = (h ^ kwSum) * 1099511628211UL;
            h = (h ^ (uint)kwCount) * 1099511628211UL;
            // Hash common ShaderLab render-state properties so materials with differing Cull,
            // Blend, ZWrite, ZTest, Stencil, or AlphaClip states stay in distinct variant groups.
            var floats = s.m_Floats;
            var ints = s.m_Ints;
            var propIds = s_RenderStatePropIds;
            for (int i = 0; i < propIds.Length; i++)
            {
                int id = propIds[i];
                uint bits = 0;
                if (floats.TryGetValue(id, out float fv))
                    bits = (uint)BitConverter.SingleToInt32Bits(fv == 0f ? 0f : fv);
                else if (ints.TryGetValue(id, out int iv))
                    bits = (uint)iv;
                else
                    continue;
                h = (h ^ (uint)id) * 1099511628211UL;
                h = (h ^ bits) * 1099511628211UL;
            }
            // Also distinguish materials with disabled passes that could change pass selection.
            if (s.m_DisabledPasses != null && s.m_DisabledPasses.Count > 0)
                h = (h ^ (uint)s.m_DisabledPasses.Count) * 1099511628211UL;
            return h == 0 ? 1UL : h;
        }

        internal Material GetOrUpdateCanvasClipVariant(string clipKeyword, bool clipEnabled)
        {
            var s = m_State;
            var variant = s.m_CanvasClipVariant;
            if (variant == null || variant.m_Destroyed)
            {
                using (ObjectRegistry.AsAssets())
                    variant = new Material(this, measureProfilerAllocation: false) { hideFlags = HideFlags.HideAndDontSave, parent = null };
                variant.SortMaterialInstanceId = SortMaterialInstanceId;
                s.m_CanvasClipVariant = variant;
                s.m_CanvasClipVariantVersion = -1;
                s.m_CanvasClipVariantSynced = false;
            }
            if (s.m_CanvasClipVariantVersion != m_Version)
            {
                variant.ResetToCopyOf(this);
                variant.SortMaterialInstanceId = SortMaterialInstanceId;
                s.m_CanvasClipVariantVersion = m_Version;
                s.m_CanvasClipVariantSynced = false;
            }
            if (!s.m_CanvasClipVariantSynced || s.m_CanvasClipVariantEnabled != clipEnabled)
            {
                if (clipEnabled) variant.EnableKeyword(clipKeyword);
                else variant.DisableKeyword(clipKeyword);
                s.m_CanvasClipVariantEnabled = clipEnabled;
                s.m_CanvasClipVariantSynced = true;
            }
            return variant;
        }
    }
}
