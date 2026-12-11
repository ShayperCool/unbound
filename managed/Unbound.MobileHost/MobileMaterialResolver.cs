using System;
using Unbound.Runtime;
using UnityEngine;

namespace Unbound.MobileHost
{
    /// <summary>Shared zero-allocation mobile material, blend, depth, stencil, culling, and shader
    /// draw-mode resolver used by both Android and iOS backends.</summary>
    public static class MobileMaterialResolver
    {
        public static readonly int PropMetallic = Shader.PropertyToID("_Metallic");
        public static readonly int PropSmoothness = Shader.PropertyToID("_Smoothness");
        public static readonly int PropGlossiness = Shader.PropertyToID("_Glossiness");
        public static readonly int PropShininess = Shader.PropertyToID("_Shininess");
        public static readonly int PropBumpMap = Shader.PropertyToID("_BumpMap");
        public static readonly int PropBumpScale = Shader.PropertyToID("_BumpScale");
        public static readonly int PropEmissionColor = Shader.PropertyToID("_EmissionColor");
        public static readonly int PropCutoff = Shader.PropertyToID("_Cutoff");
        static readonly int PropFaceDilate = Shader.PropertyToID("_FaceDilate");
        static readonly int PropFaceColor = Shader.PropertyToID("_FaceColor");
        static readonly int PropOutlineColor = Shader.PropertyToID("_OutlineColor");
        static readonly int PropScaleRatioA = Shader.PropertyToID("_ScaleRatioA");
        static readonly int PropOutlineWidth = Shader.PropertyToID("_OutlineWidth");
        static readonly int PropOutlineSoftness = Shader.PropertyToID("_OutlineSoftness");
        static readonly int PropParamTex = Shader.PropertyToID("_ParamTex");
        static readonly int PropColor = Shader.PropertyToID("_Color");
        static readonly int PropBaseColor = Shader.PropertyToID("_BaseColor");
        static readonly int PropTintColor = Shader.PropertyToID("_TintColor");
        static readonly int PropLocation = Shader.PropertyToID("_Location");
        static readonly int PropWidth = Shader.PropertyToID("_Width");
        static readonly int PropBrightness = Shader.PropertyToID("_Brightness");
        static readonly int PropStraightAlphaInput = Shader.PropertyToID("_StraightAlphaInput");
        static readonly int PropColorMask = Shader.PropertyToID("_ColorMask");
        static readonly int PropStencilComp = Shader.PropertyToID("_StencilComp");
        static readonly int PropStencilOp = Shader.PropertyToID("_StencilOp");
        static readonly int PropStencil = Shader.PropertyToID("_Stencil");
        static readonly int PropStencilRef = Shader.PropertyToID("_StencilRef");
        static readonly int PropStencilReadMask = Shader.PropertyToID("_StencilReadMask");
        static readonly int PropStencilWriteMask = Shader.PropertyToID("_StencilWriteMask");

        public static bool TryGetMaterialFloat(Material mat, int propId, out float value)
        {
            if (mat.m_Floats.TryGetValue(propId, out value))
                return true;
            if (mat.HasProperty(propId))
            {
                value = mat.GetFloat(propId);
                return true;
            }
            value = 0f;
            return false;
        }

        public static bool TryGetMaterialColor(Material mat, int propId, out Color color)
        {
            if (mat.m_Vectors.TryGetValue(propId, out Vector4 v))
            {
                color = new Color(v.x, v.y, v.z, v.w);
                return true;
            }
            if (mat.HasProperty(propId))
            {
                color = mat.GetColor(propId);
                return true;
            }
            color = default;
            return false;
        }

        public static Texture? TryGetMaterialTexture(Material mat, int propId)
        {
            if (mat.m_Textures.TryGetValue(propId, out var slot))
                return slot.Texture ? slot.Texture : null;
            return null;
        }

        public static bool CanMaterialCastShadows(Material? mat, int queue)
        {
            if (queue > 2500) return false;
            var shader = mat?.shader;
            if (shader == null) return false;
            return ShaderLab.IsLit3DShader(shader.name ?? "", shader.m_PassState, isCanvas: false);
        }

        /// <summary>Resolves 3D PBR metallic/smoothness/normal-map/emission/alpha-cutoff parameters
        /// uniformly across Android and iOS without per-draw allocations.</summary>
        public static void ResolveLit3DPbr(
            Material? mat,
            MobilePackedMaterialMeta? meta,
            int queue,
            out MobileLit3DPbrParams pbr)
        {
            pbr = default;
            string shaderName = mat?.shader != null ? (mat.shader.name ?? "") : (meta?.ShaderName ?? "");
            pbr.IsLegacyBlinn = ShaderLab.IsLegacyBlinnPhongShader(shaderName);
            pbr.Metallic = meta?.Metallic ?? 0f;
            pbr.Smoothness = meta != null ? meta.Smoothness : (pbr.IsLegacyBlinn ? 0.15f : 0.5f);
            pbr.NormalScale = meta?.BumpScale ?? 1f;

            if (mat != null)
            {
                if (TryGetMaterialFloat(mat, PropMetallic, out float mVal))
                    pbr.Metallic = Math.Clamp(mVal, 0f, 1f);
                if (TryGetMaterialFloat(mat, PropSmoothness, out float sVal))
                    pbr.Smoothness = Math.Clamp(sVal, 0f, 1f);
                else if (TryGetMaterialFloat(mat, PropGlossiness, out float gVal))
                    pbr.Smoothness = Math.Clamp(gVal, 0f, 1f);
                else if (TryGetMaterialFloat(mat, PropShininess, out float shVal))
                    pbr.Smoothness = Math.Clamp(shVal, 0.05f, 1f);

                if (TryGetMaterialTexture(mat, PropBumpMap) is Texture2D bumpTex)
                {
                    pbr.BumpMap = bumpTex;
                    if (TryGetMaterialFloat(mat, PropBumpScale, out float bs))
                        pbr.NormalScale = bs;
                }

                // Gate emission strictly on _EMISSION keyword so non-emissive Standard materials do not glow.
                if (mat.IsKeywordEnabled("_EMISSION") && TryGetMaterialColor(mat, PropEmissionColor, out Color em))
                {
                    if (em.r > 0.001f || em.g > 0.001f || em.b > 0.001f)
                    {
                        Color emLin = em.maxColorComponent > 1f ? em : em.linear;
                        pbr.EmissionLinear = new Color(emLin.r, emLin.g, emLin.b, 1f);
                        pbr.EmissionEnabled = true;
                    }
                }

                bool isCutout = (queue >= 2400 && queue < 2600)
                    || mat.IsKeywordEnabled("_ALPHATEST_ON")
                    || (meta != null && meta.AlphaTest);
                if (isCutout)
                {
                    if (TryGetMaterialFloat(mat, PropCutoff, out float cVal))
                        pbr.AlphaCutoff = Math.Clamp(cVal, 0.001f, 0.999f);
                    else if (meta != null && meta.Cutoff > 0f)
                        pbr.AlphaCutoff = Math.Clamp(meta.Cutoff, 0.001f, 0.999f);
                    else
                        pbr.AlphaCutoff = 0.5f;
                }
            }
            else if (meta != null)
            {
                if (meta.EmissionEnabled && (meta.Emission.r > 0.001f || meta.Emission.g > 0.001f || meta.Emission.b > 0.001f))
                {
                    Color emLin = meta.Emission.maxColorComponent > 1f ? meta.Emission : meta.Emission.linear;
                    pbr.EmissionLinear = new Color(emLin.r, emLin.g, emLin.b, 1f);
                    pbr.EmissionEnabled = true;
                }
                if (meta.AlphaTest)
                    pbr.AlphaCutoff = meta.Cutoff > 0f ? Math.Clamp(meta.Cutoff, 0.001f, 0.999f) : 0.5f;
            }
        }

        /// <summary>Resolves albedo texture, draw mode, tint, outline/emission, mode parameters, and
        /// packed 64-bit GPU state flags for a mobile draw call without per-call allocations.</summary>
        public static void Resolve(
            Material? mat,
            Texture? overrideTex,
            Color baseTint,
            bool isOverlay,
            bool isCanvas,
            int defaultQueue,
            bool allowLit3D,
            bool isParticleOrTrail,
            MobilePackedMaterialMeta? meta,
            bool useUberLitPacking,
            out MobileMaterialResolution res)
        {
            res = default;
            res.Tint = baseTint;
            res.OutlineOrEmission = Color.clear;
            res.ModeParams = Vector4.zero;

            var shader = mat?.shader;
            string shaderName = shader != null ? (shader.name ?? "") : (meta?.ShaderName ?? "");
            var ps = shader != null ? shader.m_PassState : default;
            int queue = mat != null ? mat.renderQueue : defaultQueue;

            // 1. Resolve albedo texture without triggering missing `_MainTex` errors.
            Texture? tex = overrideTex;
            if (tex == null && mat != null)
                tex = mat.ResolveMobileAlbedoTexture();
            res.Texture = tex;

            // 2. Resolve blend mode via shared ShaderLab mobile classifier.
            bool metaAlphaFallback = meta != null && (meta.AlphaBlend || meta.ShaderKind == "sprite");
            byte blendByte = ShaderLab.ResolveMobileBlendMode(
                shaderName, ps, mat, queue, isCanvas, isParticleOrTrail, metaAlphaFallback);
            ulong blendMode = blendByte;
            res.BlendMode = blendMode;

            // 3. Resolve shader draw mode and material tint.
            bool isTmp = mat != null
                && !shaderName.Contains("Sprite", StringComparison.OrdinalIgnoreCase)
                && !shaderName.Contains("Bitmap", StringComparison.OrdinalIgnoreCase)
                && (shaderName.Contains("TextMeshPro", StringComparison.OrdinalIgnoreCase)
                    || shaderName.Contains("Distance Field", StringComparison.OrdinalIgnoreCase)
                    || (mat.HasProperty(PropFaceDilate) && (!useUberLitPacking || mat.HasProperty(PropFaceColor))));
            bool isPackedUi = isCanvas && (
                ps.UsesPackedUv
                || shaderName.Contains("UIShiny", StringComparison.OrdinalIgnoreCase)
                || shaderName.Contains("UIEffect", StringComparison.OrdinalIgnoreCase)
                || (mat != null && mat.HasProperty(PropParamTex)));

            uint mode;
            if (isTmp)
            {
                mode = MobileDrawState.DrawModeTmpSdf;
                if (TryGetMaterialColor(mat!, PropFaceColor, out Color fc))
                    res.Tint = new Color(res.Tint.r * fc.r, res.Tint.g * fc.g, res.Tint.b * fc.b, res.Tint.a * fc.a);
                if (TryGetMaterialColor(mat!, PropOutlineColor, out Color oc))
                    res.OutlineOrEmission = oc;
                float dilate = TryGetMaterialFloat(mat!, PropFaceDilate, out float dVal) ? dVal : 0f;
                float ratioA = useUberLitPacking && TryGetMaterialFloat(mat!, PropScaleRatioA, out float raVal) ? raVal : 1f;
                float outlineW = TryGetMaterialFloat(mat!, PropOutlineWidth, out float owVal) ? owVal : 0f;
                float softness = TryGetMaterialFloat(mat!, PropOutlineSoftness, out float osVal) ? osVal : 0f;
                res.ModeParams = new Vector4(dilate * ratioA, outlineW * ratioA, softness, 0f);
            }
            else if (isPackedUi)
            {
                mode = MobileDrawState.DrawModePackedUi;
                if (mat != null && TryGetMaterialColor(mat, PropColor, out Color mc))
                    res.Tint = new Color(res.Tint.r * mc.r, res.Tint.g * mc.g, res.Tint.b * mc.b, res.Tint.a * mc.a);
                if (useUberLitPacking)
                {
                    float loc = mat != null && TryGetMaterialFloat(mat, PropLocation, out float lVal) ? lVal : 0.5f;
                    float width = mat != null && TryGetMaterialFloat(mat, PropWidth, out float wVal) ? wVal : 0.25f;
                    float bright = mat != null && TryGetMaterialFloat(mat, PropBrightness, out float bVal) ? bVal : 0f;
                    res.ModeParams = new Vector4(loc, width, bright, 0f);
                }
                else if (shaderName.Contains("UIShiny", StringComparison.OrdinalIgnoreCase))
                {
                    float cycle = (Time.unscaledTime * 0.35f) % 1.8f;
                    res.ModeParams = new Vector4(cycle - 0.4f, 0.25f, 0.65f, 0f);
                }
            }
            else
            {
                bool isPremulBlend = blendMode == MobileDrawState.BlendPremul
                    || blendMode == MobileDrawState.BlendPremulAdditive;
                if (mat != null)
                {
                    bool isUrp = shaderName.StartsWith("Universal Render Pipeline/", StringComparison.OrdinalIgnoreCase);
                    Color mc;
                    if (isPremulBlend && !useUberLitPacking && TryGetMaterialColor(mat, PropColor, out Color pc))
                    {
                        mc = pc;
                    }
                    else if (isUrp && TryGetMaterialColor(mat, PropBaseColor, out Color ubc))
                    {
                        mc = ubc;
                    }
                    else if (!isUrp && TryGetMaterialColor(mat, PropTintColor, out Color tc))
                    {
                        mc = new Color(MathF.Min(tc.r * 2f, 2f), MathF.Min(tc.g * 2f, 2f), MathF.Min(tc.b * 2f, 2f), MathF.Min(tc.a * 2f, 1f));
                    }
                    else if (TryGetMaterialColor(mat, PropBaseColor, out Color bc))
                    {
                        mc = bc;
                    }
                    else if (TryGetMaterialColor(mat, PropColor, out Color c0))
                    {
                        mc = c0;
                    }
                    else
                    {
                        mc = meta?.Color ?? Color.white;
                    }
                    res.Tint = new Color(res.Tint.r * mc.r, res.Tint.g * mc.g, res.Tint.b * mc.b, res.Tint.a * mc.a);
                }

                if (isPremulBlend)
                {
                    mode = MobileDrawState.DrawModePremul2D;
                    bool explicitStraight = mat != null
                        && ((TryGetMaterialFloat(mat, PropStraightAlphaInput, out float saVal) && saVal > 0.5f)
                            || mat.IsKeywordEnabled("_STRAIGHT_ALPHA_INPUT")
                            || mat.IsKeywordEnabled("_STRAIGHT_ALPHA_TEXTURE"));
                    bool textureAlreadyPremul = !explicitStraight
                        && (shaderName.StartsWith("Spine/", StringComparison.OrdinalIgnoreCase)
                            || shaderName.Contains("Premultiply", StringComparison.OrdinalIgnoreCase))
                        && !shaderName.Contains("Straight", StringComparison.OrdinalIgnoreCase);
                    res.ModeParams = new Vector4(textureAlreadyPremul ? 0f : 1f, 0f, 0f, 0f);
                }
                else
                {
                    bool isOpaqueQueue = queue <= 2500;
                    bool isLit = allowLit3D
                        && !isParticleOrTrail
                        && !isCanvas
                        && (ShaderLab.IsLit3DShader(shaderName, ps, isCanvas)
                            || (!ps.Parsed && !ps.LightingOff && meta != null && meta.ShaderKind == "lit" && !meta.AlphaBlend && isOpaqueQueue));
                    if (isLit)
                    {
                        mode = MobileDrawState.DrawModeLit3D;
                    }
                    else
                    {
                        mode = MobileDrawState.DrawModeUnlit2D;
                        bool unlitCutout = (queue >= 2400 && queue < 2600)
                            || (mat != null && mat.IsKeywordEnabled("_ALPHATEST_ON"))
                            || (meta != null && meta.AlphaTest);
                        float cutoff = (useUberLitPacking && unlitCutout && mat != null && TryGetMaterialFloat(mat, PropCutoff, out float cf))
                            ? cf
                            : 0f;
                        float noAlphaDiscard = blendMode == MobileDrawState.BlendOpaque ? 1f : 0f;
                        res.ModeParams = new Vector4(0f, cutoff, noAlphaDiscard, 0f);
                    }
                }
            }

            // Legacy GUI/Text font textures are Alpha8 / R8 (non-SDF).
            if (mode == MobileDrawState.DrawModeUnlit2D && tex is Texture2D t2d)
            {
                if (!useUberLitPacking && t2d.format == TextureFormat.Alpha8)
                    mode = MobileDrawState.DrawModeAlphaFont;
                else if (useUberLitPacking
                    && (t2d.format == TextureFormat.Alpha8 || t2d.format == TextureFormat.R8)
                    && shaderName.Contains("Font", StringComparison.OrdinalIgnoreCase))
                    mode = MobileDrawState.DrawModeAlphaFont;
            }
            res.Mode = mode;

            // 4. Depth, color mask, stencil, and culling -> unified 64-bit stateFlags.
            var (depthWrite, depthCompByte) = ShaderLab.ResolveMobileDepthState(
                ps, mat, queue, blendByte, isOverlay, isCanvas, isParticleOrTrail);
            ulong depthComp = depthCompByte;

            bool colorWriteOff = ps.Parsed && ps.ColorMaskZero;
            if (!colorWriteOff && mat != null && TryGetMaterialFloat(mat, PropColorMask, out float cmVal) && cmVal == 0f)
                colorWriteOff = true;

            ulong stencilComp = 8UL;
            ulong stencilOp = 0UL;
            ulong stencilRef = 0UL;
            ulong stencilRead = 255UL;
            ulong stencilWrite = 255UL;
            bool hasCustomMasks = false;

            if (mat != null)
            {
                if (TryGetMaterialFloat(mat, PropStencilComp, out float scVal))
                    stencilComp = (ulong)Math.Clamp((int)scVal, 0, 8);
                else if (ps.Parsed && ps.HasStencil && ps.StencilComp != 0)
                    stencilComp = ps.StencilComp;

                if (TryGetMaterialFloat(mat, PropStencilOp, out float soVal))
                    stencilOp = (ulong)Math.Clamp((int)soVal, 0, 7);
                else if (ps.Parsed && ps.HasStencil && ps.StencilOp != 0)
                    stencilOp = ps.StencilOp;

                if (TryGetMaterialFloat(mat, PropStencil, out float stVal))
                    stencilRef = (ulong)Math.Clamp((int)stVal, 0, 255);
                else if (TryGetMaterialFloat(mat, PropStencilRef, out float srVal))
                    stencilRef = (ulong)Math.Clamp((int)srVal, 0, 255);
                else if (ps.Parsed && ps.HasStencil)
                    stencilRef = ps.StencilRef;

                if (TryGetMaterialFloat(mat, PropStencilReadMask, out float srmVal))
                {
                    stencilRead = (ulong)Math.Clamp((int)srmVal, 0, 255);
                    hasCustomMasks = true;
                }
                if (TryGetMaterialFloat(mat, PropStencilWriteMask, out float swmVal))
                {
                    stencilWrite = (ulong)Math.Clamp((int)swmVal, 0, 255);
                    hasCustomMasks = true;
                }
            }
            else if (ps.Parsed && ps.HasStencil)
            {
                stencilComp = ps.StencilComp != 0 ? (ulong)ps.StencilComp : 8UL;
                stencilOp = ps.StencilOp;
                stencilRef = ps.StencilRef;
            }
            if (stencilComp == 0UL) stencilComp = 8UL;
            bool stencilActive = stencilComp != 8UL || stencilOp != 0UL;

            // Default culling: double-sided for UI/2D/transparent, back-face culled for opaque 3D lit.
            ulong cullBits = (useUberLitPacking && !isCanvas && mode == MobileDrawState.DrawModeLit3D && blendMode == MobileDrawState.BlendOpaque)
                ? MobileDrawState.StateCullBack
                : MobileDrawState.StateCullNone;

            ulong stateFlags = (blendMode & MobileDrawState.BlendMask)
                | (depthWrite ? MobileDrawState.StateDepthWrite : 0UL)
                | ((depthComp & 0xFUL) << MobileDrawState.StateDepthCompShift)
                | (colorWriteOff ? MobileDrawState.StateColorWriteOff : 0UL)
                | ((stencilComp & 0xFUL) << MobileDrawState.StateStencilCompShift)
                | ((stencilOp & 0xFUL) << MobileDrawState.StateStencilOpShift)
                | ((stencilRef & 0xFFUL) << MobileDrawState.StateStencilRefShift)
                | cullBits;
            if (hasCustomMasks && stencilActive && (stencilRead != 255UL || stencilWrite != 255UL))
            {
                stateFlags |= MobileDrawState.StateHasStencilMasks
                    | ((stencilRead & 0xFFUL) << MobileDrawState.StateStencilReadShift)
                    | ((stencilWrite & 0xFFUL) << MobileDrawState.StateStencilWriteShift);
            }
            res.StateFlags = stateFlags;
        }
    }
}
