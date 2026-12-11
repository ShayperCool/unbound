using System;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using UnityEngine;

[assembly: InternalsVisibleTo("Unbound.AndroidHost")]
[assembly: InternalsVisibleTo("Unbound.IosHost")]
[assembly: InternalsVisibleTo("UnityEngine.Tests")]

namespace Unbound.MobileHost
{
    /// <summary>Unified mobile draw mode, clear flag, and packed 64-bit GPU state constants matching
    /// `crates/unbound-mobile-runtime/src/render_state.rs`.</summary>
    public static class MobileDrawState
    {
        public const int VertexFloats = 12;

        public const uint DrawModeLit3D = 0;
        public const uint DrawModeUnlit2D = 1;
        public const uint DrawModeTmpSdf = 2;
        public const uint DrawModeAlphaFont = 3;
        public const uint DrawModePremul2D = 4;
        public const uint DrawModePackedUi = 5;
        public const uint DrawModeSkyboxProcedural = 6;
        public const uint DrawModeSkyboxSixSided = 7;
        public const uint DrawModeSkyboxPanoramic = 8;

        public const uint ClearNone = 0;
        public const uint ClearColorAndDepth = 1;
        public const uint ClearDepthOnly = 2;

        // Packed 64-bit GPU render state bit layout (bits 0..47).
        public const ulong BlendMask = 0x7UL;
        public const ulong BlendAlpha = 0UL;
        public const ulong BlendOpaque = 1UL;
        public const ulong BlendPremul = 2UL;
        public const ulong BlendAdditive = 3UL;
        public const ulong BlendPremulAdditive = 4UL;
        public const ulong BlendMultiply = 5UL;
        public const ulong BlendScreen = 6UL;

        public const ulong StateDepthWrite = 1UL << 3;
        public const int StateDepthCompShift = 4;
        public const ulong StateColorWriteOff = 1UL << 8;
        public const int StateStencilCompShift = 9;
        public const int StateStencilOpShift = 13;
        public const int StateStencilRefShift = 17;
        public const int StateStencilReadShift = 25;
        public const int StateStencilWriteShift = 33;
        public const ulong StateHasStencilMasks = 1UL << 41;
        public const ulong StateLit3DPipeline = 1UL << 42;
        public const ulong StateCastShadows = 1UL << 43;
        public const ulong StateReceiveShadows = 1UL << 44;
        public const int StateCullModeShift = 45;
        public const ulong StateCullNone = 0UL << 45;
        public const ulong StateCullBack = 1UL << 45;
        public const ulong StateCullFront = 2UL << 45;
        public const ulong StateFrontFaceCcw = 1UL << 47;

        /// <summary>Depth LessEqual, depth write off, opaque blend, double-sided (cull none).</summary>
        public const ulong SkyboxStateFlags = BlendOpaque | (4UL << StateDepthCompShift) | StateCullNone;
    }

    /// <summary>Matches `unbound_mobile_runtime::batching::SortGroupLevel` (16 bytes).</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct MobileSortGroupLevel
    {
        public int Id;
        public int SortingLayer;
        public int SortingOrder;
        public float Distance;
    }

    /// <summary>Matches `unbound_mobile_runtime::batching::DrawSortKey` (64 bytes).</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct MobileDrawSortKey
    {
        public uint EntryIndex;
        public int Queue;
        public int SortingLayer;
        public int SortingOrder;
        public float Distance;
        public int Sequence;
        public int GroupDepth;
        public int Pad;
        public MobileSortGroupLevel Group0;
        public MobileSortGroupLevel Group1;
    }

    /// <summary>Matches `unbound_mobile_runtime::lighting::RawSceneLight` (64 bytes).</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct MobileRawSceneLight
    {
        public int LightType; // 0 = Directional, 1 = Point, 2 = Spot
        public int IsSun;
        public int CastsShadows;
        public int Pad;
        public float PosX, PosY, PosZ, Range;
        public float FwdX, FwdY, FwdZ, Intensity;
        public float ColR, ColG, ColB, SpotAngleDeg;
        public float InnerSpotAngleDeg, ShadowStrength, ShadowBias, ShadowNormalBias;
    }

    /// <summary>Matches `unbound_mobile_runtime::lighting::SceneLightingInput` (112 bytes).</summary>
    [StructLayout(LayoutKind.Sequential)]
    public struct MobileSceneLightingInput
    {
        public float CamX, CamY, CamZ;
        public int HasShadowBounds;
        public float CamFwdX, CamFwdY, CamFwdZ;
        public int AmbientMode;
        public float AmbSkyR, AmbSkyG, AmbSkyB, AmbientIntensity;
        public float AmbEqR, AmbEqG, AmbEqB;
        public int FogMode;
        public float AmbGndR, AmbGndG, AmbGndB, FogStart;
        public float FogR, FogG, FogB, FogEnd;
        public float ShadowMinX, ShadowMinY, ShadowMinZ, FogDensity;
        public float ShadowMaxX, ShadowMaxY, ShadowMaxZ, Pad;
    }

    /// <summary>Optional pre-packed material fallback metadata (populated by iOS asset packer; null on Android).</summary>
    public class MobilePackedMaterialMeta
    {
        public string ShaderName = "";
        public string ShaderKind = "lit";
        public Color Color = Color.white;
        public Color Emission = Color.black;
        public bool EmissionEnabled;
        public float Metallic;
        public float Smoothness = 0.5f;
        public string BumpTexGuid = "";
        public float BumpScale = 1f;
        public float Cutoff;
        public bool AlphaTest;
        public bool AlphaBlend;
    }

    /// <summary>Resolved 3D PBR + Blinn-Phong + cutout + normal-map parameters shared across Android and iOS.</summary>
    public struct MobileLit3DPbrParams
    {
        public float Metallic;
        public float Smoothness;
        public float NormalScale;
        public float AlphaCutoff;
        public bool IsLegacyBlinn;
        public Texture2D? BumpMap;
        public Color EmissionLinear;
        public bool EmissionEnabled;
    }

    /// <summary>Result of resolving material properties, draw mode, tint, and packed GPU state flags.</summary>
    public struct MobileMaterialResolution
    {
        public Texture? Texture;
        public uint Mode;
        public ulong BlendMode;
        public ulong StateFlags;
        public Color Tint;
        public Color OutlineOrEmission;
        public Vector4 ModeParams;
    }

    /// <summary>Shared mobile projection, clip-rect, and sorting math helpers (zero allocation).</summary>
    public static unsafe class MobileMath
    {
        public static Matrix4x4 BuildWgpuPerspective(float fovYRad, float aspect, float near, float far)
        {
            float clampedFov = Math.Clamp(fovYRad, 0.01f, MathF.PI - 0.01f);
            float f = 1f / MathF.Tan(clampedFov * 0.5f);
            float n = Math.Max(near, 0.001f);
            float fa = Math.Max(far, n + 0.1f);
            float invRange = 1f / (n - fa);
            var m = new Matrix4x4();
            m.m00 = f / Math.Max(aspect, 0.001f);
            m.m11 = f;
            m.m22 = fa * invRange;
            m.m23 = (fa * n) * invRange;
            m.m32 = -1f;
            return m;
        }

        public static Matrix4x4 BuildWgpuProjection(Camera cam, float aspect)
        {
            if (cam.orthographic)
            {
                float h = Math.Max(cam.orthographicSize, 0.001f);
                float w = h * Math.Max(aspect, 0.001f);
                float n = cam.nearClipPlane;
                float f = Math.Max(cam.farClipPlane, n + 0.01f);
                var m = new Matrix4x4();
                m.m00 = 1f / w;
                m.m11 = 1f / h;
                m.m22 = 1f / (n - f);
                m.m23 = n / (n - f);
                m.m33 = 1f;
                return m;
            }
            return BuildWgpuPerspective(cam.fieldOfView * Mathf.Deg2Rad, aspect, cam.nearClipPlane, cam.farClipPlane);
        }

        public static Matrix4x4 BuildViewProj(Camera cam, float aspect, bool flipY = false)
        {
            Matrix4x4 proj = BuildWgpuProjection(cam, aspect);
            if (flipY)
            {
                proj.m11 = -proj.m11;
                proj.m13 = -proj.m13;
            }
            return proj * cam.worldToCameraMatrix;
        }

        public static void WriteMatrixColumnMajor(in Matrix4x4 m, float* dst)
        {
            dst[0] = m.m00; dst[1] = m.m10; dst[2] = m.m20; dst[3] = m.m30;
            dst[4] = m.m01; dst[5] = m.m11; dst[6] = m.m21; dst[7] = m.m31;
            dst[8] = m.m02; dst[9] = m.m12; dst[10] = m.m22; dst[11] = m.m32;
            dst[12] = m.m03; dst[13] = m.m13; dst[14] = m.m23; dst[15] = m.m33;
        }

        public static void ProjectClipCorner(in Matrix4x4 mvp, float x, float y, int w, int h, out float sx, out float sy)
        {
            float cx = mvp.m00 * x + mvp.m01 * y + mvp.m03;
            float cy = mvp.m10 * x + mvp.m11 * y + mvp.m13;
            float cw = mvp.m30 * x + mvp.m31 * y + mvp.m33;
            float invW = MathF.Abs(cw) > 1e-6f ? 1f / cw : 1f;
            sx = (cx * invW * 0.5f + 0.5f) * w;
            sy = (cy * invW * 0.5f + 0.5f) * h;
        }

        public static float ComputeCameraDistance(
            Camera cam,
            Vector3 camPos,
            Vector3 camForward,
            TransparencySortMode sortMode,
            Vector3 sortAxis,
            Vector3 worldPos)
        {
            var delta = worldPos - camPos;
            return sortMode switch
            {
                TransparencySortMode.Orthographic => Vector3.Dot(delta, camForward),
                TransparencySortMode.CustomAxis => Vector3.Dot(worldPos, sortAxis),
                TransparencySortMode.Perspective => delta.sqrMagnitude,
                _ => cam.orthographic ? Vector3.Dot(delta, camForward) : delta.sqrMagnitude,
            };
        }

        public static void AccumulateShadowCasterBounds(
            Bounds b,
            Vector3 camPos,
            float maxDist,
            ref bool hasBounds,
            ref Vector3 min,
            ref Vector3 max)
        {
            Vector3 bMin = b.min;
            Vector3 bMax = b.max;
            if (!float.IsFinite(bMin.x) || !float.IsFinite(bMax.x)) return;
            float halfSpan = Math.Clamp(maxDist, 10f, 80f);
            bMin.x = Math.Clamp(bMin.x, camPos.x - halfSpan, camPos.x + halfSpan);
            bMin.y = Math.Clamp(bMin.y, camPos.y - halfSpan, camPos.y + halfSpan);
            bMin.z = Math.Clamp(bMin.z, camPos.z - halfSpan, camPos.z + halfSpan);
            bMax.x = Math.Clamp(bMax.x, camPos.x - halfSpan, camPos.x + halfSpan);
            bMax.y = Math.Clamp(bMax.y, camPos.y - halfSpan, camPos.y + halfSpan);
            bMax.z = Math.Clamp(bMax.z, camPos.z - halfSpan, camPos.z + halfSpan);
            if (!hasBounds)
            {
                min = bMin;
                max = bMax;
                hasBounds = true;
            }
            else
            {
                if (bMin.x < min.x) min.x = bMin.x;
                if (bMin.y < min.y) min.y = bMin.y;
                if (bMin.z < min.z) min.z = bMin.z;
                if (bMax.x > max.x) max.x = bMax.x;
                if (bMax.y > max.y) max.y = bMax.y;
                if (bMax.z > max.z) max.z = bMax.z;
            }
        }
    }
}
