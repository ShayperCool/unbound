using System.Collections.Generic;
using Unbound.Runtime;

namespace UnityEngine
{
    public sealed partial class CanvasRenderer
    {
        const string ClipKeyword = "UNITY_UI_CLIP_RECT";
        static readonly int s_GammaProperty = Shader.PropertyToID("_UIVertexColorAlwaysGammaSpace");
        static readonly int s_ClipRectProperty = Shader.PropertyToID("_ClipRect");
        static readonly int s_SoftnessXProperty = Shader.PropertyToID("_UIMaskSoftnessX");
        static readonly int s_SoftnessYProperty = Shader.PropertyToID("_UIMaskSoftnessY");
        static readonly int s_TextureSampleAddProp = Shader.PropertyToID("_TextureSampleAdd");
        static readonly int s_AlphaTexProperty = Shader.PropertyToID("_AlphaTex");

        static readonly object s_BoxedZero = 0;
        static readonly object s_BoxedOne = 1;
        static readonly object s_BoxedFloatZero = 0f;
        static readonly Vector4 s_NoClipRect = new Vector4(float.NegativeInfinity, float.NegativeInfinity, float.PositiveInfinity, float.PositiveInfinity);
        static readonly object s_BoxedNoClipRect = s_NoClipRect;
        internal static readonly object s_AlphaSampleAddBoxed = new Vector4(1f, 1f, 1f, 0f);

        // Shared immutable property dictionaries for the common unclipped, non-AlphaTex case.
        // Never mutate these dictionaries: sharing them eliminates per-CanvasRenderer dictionary
        // and boxed-value allocations, turns FrameBuilder.SameDrawProperties into an O(1)
        // ReferenceEquals hit, and allows GfxStream.Draw to reuse the same property set across
        // consecutive UI draws.
        static readonly Dictionary<int, object> s_UnclippedGamma0 = CreateSharedUnclipped(false, false);
        static readonly Dictionary<int, object> s_UnclippedGamma1 = CreateSharedUnclipped(true, false);
        static readonly Dictionary<int, object> s_UnclippedGamma0Alpha8 = CreateSharedUnclipped(false, true);
        static readonly Dictionary<int, object> s_UnclippedGamma1Alpha8 = CreateSharedUnclipped(true, true);

        // Small cache of recently boxed clip rects so sibling renderers under the same moving
        // RectMask2D share one boxed Vector4 per frame instead of boxing once per child.
        // Sized to 16 (power of two) so multi-panel HUDs with several active RectMask2D clip
        // rects do not thrash and re-box every frame.
        const int ClipBoxCacheSize = 16;
        static readonly Vector4[] s_ClipBoxKeys = new Vector4[ClipBoxCacheSize];
        static readonly object[] s_ClipBoxValues = new object[ClipBoxCacheSize];
        static int s_ClipBoxNext;

        static Dictionary<int, object> CreateSharedUnclipped(bool alwaysGamma, bool alpha8)
        {
            var d = new Dictionary<int, object>(alpha8 ? 5 : 4)
            {
                [s_GammaProperty] = alwaysGamma ? s_BoxedOne : s_BoxedZero,
                [s_ClipRectProperty] = s_BoxedNoClipRect,
                [s_SoftnessXProperty] = s_BoxedFloatZero,
                [s_SoftnessYProperty] = s_BoxedFloatZero,
            };
            if (alpha8) d[s_TextureSampleAddProp] = s_AlphaSampleAddBoxed;
            return d;
        }

        internal static Dictionary<int, object> SharedUnclippedProperties(bool alwaysGamma, bool alpha8) =>
            alpha8
                ? (alwaysGamma ? s_UnclippedGamma1Alpha8 : s_UnclippedGamma0Alpha8)
                : (alwaysGamma ? s_UnclippedGamma1 : s_UnclippedGamma0);

        static object BoxClipRect(Vector4 clip)
        {
            for (int i = 0; i < ClipBoxCacheSize; i++)
            {
                if (s_ClipBoxValues[i] != null && FloatBits.Same(s_ClipBoxKeys[i], clip))
                    return s_ClipBoxValues[i];
            }
            object boxed = clip;
            int slot = s_ClipBoxNext;
            s_ClipBoxNext = (slot + 1) & (ClipBoxCacheSize - 1);
            s_ClipBoxKeys[slot] = clip;
            s_ClipBoxValues[slot] = boxed;
            return boxed;
        }

        internal static void ClearClippingDomainState()
        {
            for (int i = 0; i < ClipBoxCacheSize; i++)
            {
                s_ClipBoxKeys[i] = default;
                s_ClipBoxValues[i] = null;
            }
            s_ClipBoxNext = 0;
        }

        internal Dictionary<int, object> m_CanvasProperties;
        List<Dictionary<int, object>> m_ExtraCanvasProperties;

        internal void ClearSlot0AlphaTexture(int alphaTexProperty)
        {
            m_Slot0HasAlphaTex = false;
            if (m_CanvasProperties != null && m_CanvasProperties.Remove(alphaTexProperty))
                GfxStream.InvalidateDrawPropertyReuse();
        }

        internal void ClearCachedAlphaTextures()
        {
            bool removed = false;
            m_Slot0HasAlphaTex = false;
            if (m_CanvasProperties != null && m_CanvasProperties.Remove(s_AlphaTexProperty))
                removed = true;
            if (m_ExtraCanvasProperties != null)
            {
                for (int i = 0; i < m_ExtraCanvasProperties.Count; i++)
                {
                    if (m_ExtraCanvasProperties[i].Remove(s_AlphaTexProperty))
                        removed = true;
                }
            }
            if (removed) GfxStream.InvalidateDrawPropertyReuse();
        }

        // Renderer data wins over material properties, including when clipping is disabled.
        // For unclipped slot-0 reads without per-draw overrides, returns a shared immutable
        // dictionary with zero per-renderer allocation.
        internal Dictionary<int, object> CanvasProperties(bool alwaysGamma, int drawSlot = 0)
        {
            if (!m_HasRectClipping && drawSlot <= 0)
                return alwaysGamma ? s_UnclippedGamma1 : s_UnclippedGamma0;
            return CanvasPropertiesMutable(alwaysGamma, drawSlot);
        }

        // Mutable per-renderer property dictionary used when clipping, _AlphaTex, or extra draw
        // slots (multi-material or Mask pop draws) require per-draw keys.
        internal Dictionary<int, object> CanvasPropertiesMutable(bool alwaysGamma, int drawSlot = 0)
        {
            if (drawSlot <= 0 && m_CanvasProperties != null && m_CanvasPropertiesSet && !m_CanvasClipDirty && m_CanvasGamma == alwaysGamma)
                return m_CanvasProperties;
            var rect = m_ClipRect;
            var clip = m_HasRectClipping
                ? new Vector4(rect.xMin, rect.yMin, rect.xMax, rect.yMax)
                : s_NoClipRect;
            var softness = m_HasRectClipping ? m_ClippingSoftness : Vector2.zero;
            bool needInit = m_CanvasProperties == null || !m_CanvasPropertiesSet;
            bool gammaChanged = needInit || m_CanvasGamma != alwaysGamma;
            bool clipChanged = needInit || m_CanvasHasClip != m_HasRectClipping || !FloatBits.Same(m_CanvasClip, clip);
            bool softXChanged = needInit || !FloatBits.Same(m_CanvasSoftness.x, softness.x);
            bool softYChanged = needInit || !FloatBits.Same(m_CanvasSoftness.y, softness.y);
            if (gammaChanged || clipChanged || softXChanged || softYChanged)
            {
                bool mutatedExisting = m_CanvasProperties != null && m_CanvasPropertiesSet;
                m_CanvasProperties ??= new Dictionary<int, object>(6);
                m_CanvasPropertiesSet = true;
                m_CanvasHasClip = m_HasRectClipping;
                m_CanvasGamma = alwaysGamma;
                m_CanvasClip = clip;
                m_CanvasSoftness = softness;
                if (gammaChanged) m_BoxedGamma = alwaysGamma ? s_BoxedOne : s_BoxedZero;
                if (clipChanged) m_BoxedClip = m_HasRectClipping ? BoxClipRect(clip) : s_BoxedNoClipRect;
                if (softXChanged) m_BoxedSoftnessX = softness.x == 0f ? s_BoxedFloatZero : (object)softness.x;
                if (softYChanged) m_BoxedSoftnessY = softness.y == 0f ? s_BoxedFloatZero : (object)softness.y;
                WriteBaseCanvasProperties(m_CanvasProperties);
                if (m_ExtraCanvasProperties != null)
                {
                    for (int i = 0; i < m_ExtraCanvasProperties.Count; i++)
                        WriteBaseCanvasProperties(m_ExtraCanvasProperties[i]);
                }
                if (mutatedExisting) GfxStream.InvalidateDrawPropertyReuse();
            }
            m_CanvasClipDirty = false;
            if (drawSlot <= 0) return m_CanvasProperties;
            m_ExtraCanvasProperties ??= new List<Dictionary<int, object>>(2);
            int extra = drawSlot - 1;
            while (m_ExtraCanvasProperties.Count <= extra)
            {
                var dict = new Dictionary<int, object>(6);
                WriteBaseCanvasProperties(dict);
                m_ExtraCanvasProperties.Add(dict);
            }
            return m_ExtraCanvasProperties[extra];
        }

        void WriteBaseCanvasProperties(Dictionary<int, object> properties)
        {
            properties[s_GammaProperty] = m_BoxedGamma;
            properties[s_ClipRectProperty] = m_BoxedClip;
            properties[s_SoftnessXProperty] = m_BoxedSoftnessX;
            properties[s_SoftnessYProperty] = m_BoxedSoftnessY;
        }

        // The values m_CanvasProperties hold (cached boxed values reused across extra draw slots).
        bool m_CanvasPropertiesSet, m_CanvasGamma, m_CanvasHasClip, m_CanvasClipDirty;
        internal bool m_Slot0HasAlphaTex, m_Slot0HasSampleAdd;
        Vector4 m_CanvasClip;
        Vector2 m_CanvasSoftness;
        object m_BoxedGamma, m_BoxedClip, m_BoxedSoftnessX, m_BoxedSoftnessY;

        Material m_CachedCanvasMatSource, m_CachedCanvasMatResult;
        int m_CachedCanvasMatVersion, m_CachedCanvasMatAnyVersion;
        bool m_CachedCanvasMatClip;

        // A shared per-source draw material overrides the local clip keyword without changing
        // the assigned material, its users outside Canvas, or Material.Get*/shaderKeywords readback.
        // Sharing the clip variant across CanvasRenderers referencing the same source material
        // avoids duplicate GPU material handles and allows adjacent clipped UI items to batch.
        // When the assigned material already has the required clip-keyword state, draw it directly.
        internal Material CanvasMaterial(Material source)
        {
            if (ReferenceEquals(m_CachedCanvasMatSource, source)
                && m_CachedCanvasMatClip == m_HasRectClipping
                && m_CachedCanvasMatVersion == source.m_Version
                && (!source.HasParent || m_CachedCanvasMatAnyVersion == Material.s_AnyVersion)
                && m_CachedCanvasMatResult != null
                && !m_CachedCanvasMatResult.m_Destroyed)
                return m_CachedCanvasMatResult;
            source.Inherit();
            bool sourceHasClip = source.m_Keywords.Count > 0 && source.m_Keywords.Contains(ClipKeyword);
            var result = sourceHasClip == m_HasRectClipping
                ? source
                : source.GetOrUpdateCanvasClipVariant(ClipKeyword, m_HasRectClipping);
            m_CachedCanvasMatSource = source;
            m_CachedCanvasMatResult = result;
            m_CachedCanvasMatVersion = source.m_Version;
            m_CachedCanvasMatAnyVersion = Material.s_AnyVersion;
            m_CachedCanvasMatClip = m_HasRectClipping;
            return result;
        }
    }
}
