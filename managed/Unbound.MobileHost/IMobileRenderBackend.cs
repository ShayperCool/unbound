using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.MobileHost
{
    /// <summary>Thin zero-allocation platform render backend adapter implemented once by
    /// `Unbound.AndroidHost` (Vulkan/GLES) and once by `Unbound.IosHost` (Metal).</summary>
    internal unsafe interface IMobileRenderBackend
    {
        /// <summary>True on iOS uber-shader path, false on Android dedicated Lit3D PBR path.</summary>
        bool UseUberLitPacking { get; }

        /// <summary>True when this backend consumes per-camera directional shadow caster bounds and
        /// calls <see cref="SubmitPassLighting"/>.</summary>
        bool SupportsPassLightingAndShadows { get; }

        /// <summary>Begins a new frame (and on iOS collects/submits frame-wide lights).</summary>
        void BeginFrame(int width, int height);

        /// <summary>Ensures an offscreen <see cref="RenderTexture"/> exists and returns its non-zero native handle.</summary>
        ulong EnsureRenderTarget(RenderTexture rt);

        /// <summary>Begins either an offscreen (`targetTexId != 0`) or display/overlay (`targetTexId == 0`) render pass.</summary>
        void BeginPass(
            ulong targetTexId,
            uint targetWidth,
            uint targetHeight,
            bool isOverlay,
            uint clearFlags,
            Color clearColor,
            float* viewProj16,
            Vector3 cameraPos);

        /// <summary>Flushes buffered draws for the active pass (no-op on immediate-submit Android backend).</summary>
        void EndPass();

        /// <summary>Finalizes and commits the frame (and clears dirty mesh flags on iOS).</summary>
        void FinishFrame(int displayCameraCount, int activeRendererCount, int opaqueCount, int transparentCount, int worldDraws, int overlayDraws);

        /// <summary>Calls native `unbound_mobile_runtime::batching::sort_draw_keys_ffi` for zero-alloc Rust sorting.</summary>
        void SortDrawKeys(
            MobileDrawSortKey* keys,
            int count,
            uint* outOpaque,
            out int opaqueCount,
            uint* outTransparent,
            out int transparentCount);

        /// <summary>Submits per-camera lighting + directional shadow frustum natively in Rust.</summary>
        void SubmitPassLighting(in MobileSceneLightingInput input, MobileRawSceneLight* lights, int lightCount);

        /// <summary>Ensures a deferred packed mesh is hydrated on CPU when needed (e.g. skinning on iOS).</summary>
        void PrepareMeshForCpu(Mesh mesh);

        /// <summary>Returns true when <paramref name="mesh"/> is a pre-packed native mesh (iOS `.umesh`).</summary>
        bool IsPackedMesh(Mesh mesh);

        /// <summary>Returns optional pre-packed fallback material metadata (iOS); null on Android.</summary>
        MobilePackedMaterialMeta? GetPackedMaterialMeta(Material? mat);

        /// <summary>Emits a mesh submesh draw call; returns number of draw items emitted.</summary>
        int EmitMeshSubmesh(
            Mesh mesh,
            int subMeshIndex,
            Material? mat,
            Texture? overrideTexture,
            Color color,
            in Matrix4x4 model,
            int queue,
            bool isDynamic,
            bool castShadows,
            bool receiveShadows,
            in MobileMaterialResolution resolved);

        /// <summary>Emits a 2D sprite draw call; returns number of draw items emitted.</summary>
        int EmitSprite(SpriteRenderer sr, Material? mat, in MobileMaterialResolution resolved);

        /// <summary>Emits a particle/trail geometry draw call; returns number of draw items emitted.</summary>
        int EmitParticleGeometry(ParticleSystemRenderer.Geometry geom, Material? mat, in MobileMaterialResolution resolved);

        /// <summary>Emits a LineRenderer/TrailRenderer strip draw call; returns number of draw items emitted.</summary>
        int EmitLineStrip(LineStrip strip, Material? mat, in MobileMaterialResolution resolved);

        /// <summary>Emits a skybox draw (procedural / 6-sided / panoramic); returns number of draw items emitted.</summary>
        int EmitSkybox(in ShaderLab.MobileSkyboxParams sky);

        /// <summary>Emits a single CanvasRenderer submesh draw; returns number of draw items emitted.</summary>
        int EmitCanvasSubmesh(
            CanvasRenderer cr,
            Mesh mesh,
            int subMeshIndex,
            int[] indices,
            in Matrix4x4 model,
            in MobileMaterialResolution resolved,
            bool hasClip,
            float clipMinX,
            float clipMinY,
            float clipMaxX,
            float clipMaxY);
    }
}
