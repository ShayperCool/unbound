using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace Unbound.Runtime
{
    // The built-in pipeline's main light shadows, as the Editor draws them (values measured with
    // tests/projects/lighting's Probe/GlobalsDump): the camera's depth texture (its opaque objects'
    // ShadowCaster passes), the shadow casters into a cascade atlas, then Unity's own collector
    // (Hidden/Internal-ScreenSpaceShadows) into a screen-space shadow mask that the forward base
    // passes read with SHADOWS_SCREEN.
    internal static partial class FrameBuilder
    {
        struct ResolvedCaster
        {
            internal Material Material;
            internal ulong MaterialHandle;
            internal int SourceVersion;
            internal int Pass;
            internal bool TwoSided;
            internal bool TrustsBounds;
            internal Bounds CullBounds;
        }

        sealed class ShadowCameraState
        {
            internal List<DrawItem> Items;
            internal Matrix4x4 CameraView;
            internal ForwardLights.CameraLightState ForwardLightsState;
            internal List<DrawItem> Casters;
            internal List<ResolvedCaster> ResolvedCasters;
            internal List<RenderTexture> ShadowTemporaries;
            internal Dictionary<Light, LightShadow> LightShadows;
            internal RenderTexture CameraDepth;
            internal RenderTexture CameraDepthNormals;
            internal RenderTexture CameraResolvedDepth;
            internal RenderTexture CameraReflections;
            internal RenderTexture CameraMotionVectors;
            internal RenderTexture GBuffer0, GBuffer1, GBuffer2, GBuffer3, GBuffer4;
            internal ulong CameraDepthBuffer;
            internal bool DepthNormalsDrawn;
            internal bool ScreenShadows;
            internal RenderTexture ScreenShadowMask;
            internal uint[] BuiltinCasterSlots;
            internal int BuiltinCasterCount;
            internal int BuiltinCasterLayoutEpoch;
            internal CameraContext BuiltinCasterContext;
            internal bool BuiltinCastersMaterialized;

            internal void ClearReferences()
            {
                Items = null;
                CameraView = Matrix4x4.identity;
                ForwardLightsState = default;
                Casters = null;
                ResolvedCasters = null;
                ShadowTemporaries = null;
                LightShadows = null;
                CameraDepth = null;
                CameraDepthNormals = null;
                CameraResolvedDepth = null;
                CameraReflections = null;
                CameraMotionVectors = null;
                GBuffer0 = GBuffer1 = GBuffer2 = GBuffer3 = GBuffer4 = null;
                CameraDepthBuffer = 0;
                DepthNormalsDrawn = false;
                ScreenShadows = false;
                ScreenShadowMask = null;
                BuiltinCasterSlots = null;
                BuiltinCasterCount = 0;
                BuiltinCasterLayoutEpoch = 0;
                BuiltinCasterContext = null;
                BuiltinCastersMaterialized = true;
            }
        }

        static List<DrawItem> s_Casters = new List<DrawItem>();
        static List<ResolvedCaster> s_ResolvedCasters = new List<ResolvedCaster>();
        static uint[] s_BuiltinCasterSlots;
        static int s_BuiltinCasterCount;
        static int s_BuiltinCasterLayoutEpoch;
        static CameraContext s_BuiltinCasterContext;
        static readonly CameraContext s_FallbackCasterContext = new CameraContext();
        static bool s_BuiltinCastersMaterialized = true;
        static readonly Stack<uint[]> s_BuiltinCasterSlotsPool = new Stack<uint[]>(4);
        static readonly Func<ShaderPassInfo, bool> s_HasShadowCaster = info => info.ShadowCasterPass >= 0;
        static List<RenderTexture> s_ShadowTemporaries = new List<RenderTexture>();
        static readonly Stack<ShadowCameraState> s_ShadowStatePool = new Stack<ShadowCameraState>(4);
        static readonly Stack<List<DrawItem>> s_CasterListPool = new Stack<List<DrawItem>>(4);
        static readonly Stack<List<ResolvedCaster>> s_ResolvedCasterListPool = new Stack<List<ResolvedCaster>>(4);
        static readonly Stack<List<RenderTexture>> s_ShadowTempListPool = new Stack<List<RenderTexture>>(4);
        static readonly Stack<Dictionary<Light, LightShadow>> s_LightShadowDictPool = new Stack<Dictionary<Light, LightShadow>>(4);
        static int s_ShadowScopeDepth;
        static Material s_Collector, s_OwnCollector;
        static Shader s_LastCollectorShader;
        static Unbound.Runtime.ShaderDeclarations s_LastCollectorDecls;
        static int s_LastCollectorPassGen = -1;
        static int s_LastCollectorHardPass;
        static int s_LastCollectorSoftPass;
        static Mesh s_CollectorQuad;
        /// <summary>The camera being drawn has main directional light shadows bound for
        /// <c>SHADOWS_SCREEN</c> (either a screen-space mask or a direct shadow map).</summary>
        static bool s_ScreenShadows;
        /// <summary>The main light's directional shadow texture while <see cref="s_ScreenShadows"/>:
        /// the screen-space mask in deferred or cascaded forward rendering (bound as the deferred
        /// light pass's _ShadowMapTexture), or the single-cascade depth map directly when
        /// <c>UNITY_NO_SCREENSPACE_SHADOWS</c> is active in forward rendering.</summary>
        static RenderTexture s_ScreenShadowMask;
        static readonly DrawPropertyBuffer s_CollectorProperties = new DrawPropertyBuffer(4);
        static readonly float[] s_WorldToShadow = new float[64];
        static readonly float[] s_SplitSpheres = new float[16];
        static readonly float[] s_ShadowOffsets = new float[16];
        static readonly int s_LightShadowBiasId = Shader.PropertyToID("unity_LightShadowBias");
        static readonly int s_CameraDepthTextureId = Shader.PropertyToID("_CameraDepthTexture");
        static readonly int s_CameraDepthNormalsTextureId = Shader.PropertyToID("_CameraDepthNormalsTexture");
        static readonly int s_CameraMotionVectorsTextureId = Shader.PropertyToID("_CameraMotionVectorsTexture");
        static readonly int s_ShadowFadeCenterAndTypeId = Shader.PropertyToID("unity_ShadowFadeCenterAndType");
        static readonly int s_ShadowSplitSpheresId = Shader.PropertyToID("unity_ShadowSplitSpheres");
        static readonly int s_ShadowSplitSqRadiiId = Shader.PropertyToID("unity_ShadowSplitSqRadii");
        static readonly int s_LightSplitsNearId = Shader.PropertyToID("_LightSplitsNear");
        static readonly int s_LightSplitsFarId = Shader.PropertyToID("_LightSplitsFar");

        /// <summary>Isolates per-camera shadow temporaries, casters, light shadows, and camera
        /// texture slots across nested <see cref="Camera.Render"/> calls with zero overhead on the
        /// common non-nested path.</summary>
        static ShadowCameraState PushShadowCameraState()
        {
            if (s_ShadowScopeDepth++ == 0) return null;
            var saved = s_ShadowStatePool.Count > 0 ? s_ShadowStatePool.Pop() : new ShadowCameraState();
            saved.Items = s_Items;
            saved.CameraView = s_CameraView;
            saved.ForwardLightsState = ForwardLights.PushCameraState();
            saved.Casters = s_Casters;
            saved.ResolvedCasters = s_ResolvedCasters;
            saved.ShadowTemporaries = s_ShadowTemporaries;
            saved.LightShadows = s_LightShadows;
            saved.CameraDepth = s_CameraDepth;
            saved.CameraDepthNormals = s_CameraDepthNormals;
            saved.CameraResolvedDepth = s_CameraResolvedDepth;
            saved.CameraReflections = s_CameraReflections;
            saved.CameraMotionVectors = s_CameraMotionVectors;
            saved.GBuffer0 = s_GBuffer0;
            saved.GBuffer1 = s_GBuffer1;
            saved.GBuffer2 = s_GBuffer2;
            saved.GBuffer3 = s_GBuffer3;
            saved.GBuffer4 = s_GBuffer4;
            saved.CameraDepthBuffer = s_CameraDepthBuffer;
            saved.DepthNormalsDrawn = s_DepthNormalsDrawn;
            saved.ScreenShadows = s_ScreenShadows;
            saved.ScreenShadowMask = s_ScreenShadowMask;
            saved.BuiltinCasterSlots = s_BuiltinCasterSlots;
            saved.BuiltinCasterCount = s_BuiltinCasterCount;
            saved.BuiltinCasterLayoutEpoch = s_BuiltinCasterLayoutEpoch;
            saved.BuiltinCasterContext = s_BuiltinCasterContext;
            saved.BuiltinCastersMaterialized = s_BuiltinCastersMaterialized;

            s_Items = s_DrawItemListPool.Count > 0 ? s_DrawItemListPool.Pop() : new List<DrawItem>();
            s_Casters = s_CasterListPool.Count > 0 ? s_CasterListPool.Pop() : new List<DrawItem>();
            s_ResolvedCasters = s_ResolvedCasterListPool.Count > 0 ? s_ResolvedCasterListPool.Pop() : new List<ResolvedCaster>();
            s_ShadowTemporaries = s_ShadowTempListPool.Count > 0 ? s_ShadowTempListPool.Pop() : new List<RenderTexture>();
            s_LightShadows = s_LightShadowDictPool.Count > 0 ? s_LightShadowDictPool.Pop() : new Dictionary<Light, LightShadow>();
            s_CameraDepth = null;
            s_CameraDepthNormals = null;
            s_CameraResolvedDepth = null;
            s_CameraReflections = null;
            s_CameraMotionVectors = null;
            s_GBuffer0 = s_GBuffer1 = s_GBuffer2 = s_GBuffer3 = s_GBuffer4 = null;
            s_CameraDepthBuffer = 0;
            s_DepthNormalsDrawn = false;
            s_ScreenShadows = false;
            s_ScreenShadowMask = null;
            s_BuiltinCasterSlots = s_BuiltinCasterSlotsPool.Count > 0 ? s_BuiltinCasterSlotsPool.Pop() : null;
            s_BuiltinCasterCount = 0;
            s_BuiltinCasterLayoutEpoch = 0;
            s_BuiltinCasterContext = null;
            s_BuiltinCastersMaterialized = true;
            return saved;
        }

        static void PopShadowCameraState(ShadowCameraState saved)
        {
            s_ShadowScopeDepth = Math.Max(0, s_ShadowScopeDepth - 1);
            if (saved == null) return;
            s_Items.Clear();
            if (s_DrawItemListPool.Count < 8) s_DrawItemListPool.Push(s_Items);
            s_Casters.Clear();
            if (s_CasterListPool.Count < 8) s_CasterListPool.Push(s_Casters);
            s_ResolvedCasters.Clear();
            if (s_ResolvedCasterListPool.Count < 8) s_ResolvedCasterListPool.Push(s_ResolvedCasters);
            s_ShadowTemporaries.Clear();
            if (s_ShadowTempListPool.Count < 8) s_ShadowTempListPool.Push(s_ShadowTemporaries);
            ClearLightShadows();
            if (s_LightShadowDictPool.Count < 8) s_LightShadowDictPool.Push(s_LightShadows);
            if (s_BuiltinCasterSlots != null && s_BuiltinCasterSlotsPool.Count < 8)
                s_BuiltinCasterSlotsPool.Push(s_BuiltinCasterSlots);

            s_Items = saved.Items;
            s_CameraView = saved.CameraView;
            ForwardLights.PopCameraState(in saved.ForwardLightsState);
            s_Casters = saved.Casters;
            s_ResolvedCasters = saved.ResolvedCasters;
            s_ShadowTemporaries = saved.ShadowTemporaries;
            s_LightShadows = saved.LightShadows;
            s_CameraDepth = saved.CameraDepth;
            s_CameraDepthNormals = saved.CameraDepthNormals;
            s_CameraResolvedDepth = saved.CameraResolvedDepth;
            s_CameraReflections = saved.CameraReflections;
            s_CameraMotionVectors = saved.CameraMotionVectors;
            s_GBuffer0 = saved.GBuffer0;
            s_GBuffer1 = saved.GBuffer1;
            s_GBuffer2 = saved.GBuffer2;
            s_GBuffer3 = saved.GBuffer3;
            s_GBuffer4 = saved.GBuffer4;
            s_CameraDepthBuffer = saved.CameraDepthBuffer;
            s_DepthNormalsDrawn = saved.DepthNormalsDrawn;
            s_ScreenShadows = saved.ScreenShadows;
            s_ScreenShadowMask = saved.ScreenShadowMask;
            s_BuiltinCasterSlots = saved.BuiltinCasterSlots;
            s_BuiltinCasterCount = saved.BuiltinCasterCount;
            s_BuiltinCasterLayoutEpoch = saved.BuiltinCasterLayoutEpoch;
            s_BuiltinCasterContext = saved.BuiltinCasterContext;
            s_BuiltinCastersMaterialized = saved.BuiltinCastersMaterialized;
            saved.ClearReferences();
            if (s_ShadowStatePool.Count < 8) s_ShadowStatePool.Push(saved);

            // Re-bind outer camera and shadow globals that the nested camera's
            // ReleaseShadowTemporaries() or shadow passes may have unbound or overwritten.
            if (s_CameraDepth != null)
                GfxStream.GlobalTexture(s_CameraDepthTextureId, TextureHandles.Of(s_CameraDepth));
            if (s_CameraDepthNormals != null)
                GfxStream.GlobalTexture(s_CameraDepthNormalsTextureId, TextureHandles.Of(s_CameraDepthNormals));
            if (s_CameraMotionVectors != null)
                GfxStream.GlobalTexture(s_CameraMotionVectorsTextureId, TextureHandles.Of(s_CameraMotionVectors));
            if (s_GBuffer0 != null)
                GfxStream.GlobalTexture(s_CameraGBufferTexture0Id, TextureHandles.Of(s_GBuffer0));
            if (s_GBuffer1 != null)
                GfxStream.GlobalTexture(s_CameraGBufferTexture1Id, TextureHandles.Of(s_GBuffer1));
            if (s_GBuffer2 != null)
                GfxStream.GlobalTexture(s_CameraGBufferTexture2Id, TextureHandles.Of(s_GBuffer2));
            if (s_GBuffer4 != null)
                GfxStream.GlobalTexture(s_CameraGBufferTexture4Id, TextureHandles.Of(s_GBuffer4));
            if (s_CameraReflections != null)
                GfxStream.GlobalTexture(s_CameraReflectionsTextureId, TextureHandles.Of(s_CameraReflections));
            if (s_ScreenShadows && s_ScreenShadowMask != null)
                GfxStream.GlobalTexture(s_ShadowMapTextureId, TextureHandles.Of(s_ScreenShadowMask));
        }

        internal static void ClearShadowCachesForDomainReload()
        {
            s_ResolvedCasters.Clear();
            s_BuiltinCasterCount = 0;
            s_BuiltinCasterLayoutEpoch = 0;
            s_BuiltinCasterContext = null;
            s_BuiltinCastersMaterialized = true;
            s_BuiltinCasterSlots = null;
            s_BuiltinCasterSlotsPool.Clear();
            s_CollectorProperties.Clear();
            s_LastCollectorShader = null;
            s_LastCollectorDecls = null;
            s_LastCollectorPassGen = -1;
            s_ShadowStatePool.Clear();
            s_CasterListPool.Clear();
            s_ResolvedCasterListPool.Clear();
            s_ShadowTempListPool.Clear();
            s_LightShadowDictPool.Clear();
            s_LightBufferListPool.Clear();
            s_ShadowScopeDepth = 0;
        }

        /// <summary>A light's shadow map size, as the built-in pipeline picks it: the light's pixel
        /// size (the larger side of what it reaches on screen) times the quality's multiplier (Very
        /// High 1, High 0.5, Medium 0.25, Low 0.125) and the type's factor (directional 3.8, spot 2,
        /// point 1), as a power of two, at most 4096, 2048 and 1024 (Unity manual, "Configure shadow
        /// resolution in the Built-In Render Pipeline"; measured: 512 for a 200x150 directional
        /// atlas, 256 for a spot covering it, at High).</summary>
        static int ShadowMapSize(Light light, float pixelSize)
        {
            if (light.shadowCustomResolution > 0) return Mathf.NextPowerOfTwo(light.shadowCustomResolution);
            var resolution = light.shadowResolution == LightShadowResolution.FromQualitySettings
                ? (int)QualitySettings.shadowResolution
                : (int)light.shadowResolution;
            float multiplier = resolution switch { 0 => 0.125f, 1 => 0.25f, 2 => 0.5f, _ => 1f };
            (float factor, int max) = light.type switch
            {
                LightType.Directional => (3.8f, 4096),
                LightType.Spot => (2f, 2048),
                _ => (1f, 1024),
            };
            int size = Mathf.NextPowerOfTwo(Mathf.Max(1, Mathf.CeilToInt(pixelSize * multiplier * factor)));
            return Mathf.Clamp(size, 16, max);
        }

        /// <summary>Draws a camera's shadows: the other lights' first, then the main light's
        /// screen-space mask, the global the base passes read. The shadow passes set
        /// <c>_WorldSpaceLightPos0</c> to their own light; the base passes get the main light's
        /// back (measured: tests/projects/rendersettingssun shadows short, an other directional
        /// light casting shadows).</summary>
        static void RenderShadows(Camera camera, CameraContext context, int width, int height, bool deferred = false)
        {
            if (LightingGlobals.UseSceneHeadlight)
            {
                s_ScreenShadows = false;
                s_ScreenShadowMask = null;
                GfxStream.GlobalVector(s_WorldSpaceLightPos0Id, LightingGlobals.SceneHeadlightLightPos);
                return;
            }
            bool collectScreenSpace = deferred || GraphicsSettings.UsesScreenSpaceShadows;
            RenderAdditionalShadows(camera, context, width, height, collectScreenSpace);
            RenderMainLightShadows(camera, context, width, height, collectScreenSpace);
            GfxStream.GlobalVector(s_WorldSpaceLightPos0Id, LightingGlobals.MainLightPosition(LightingGlobals.MainLightOf()));
        }

        /// <summary>Draws the main light's shadows for a camera (either into its screen-space mask
        /// or directly into a single-cascade depth shadow map when <c>UNITY_NO_SCREENSPACE_SHADOWS</c>
        /// is active in forward rendering) and binds it as <c>_ShadowMapTexture</c>; false when the
        /// light casts none.</summary>
        static bool RenderMainLightShadows(Camera camera, CameraContext context, int width, int height, bool collectScreenSpace)
        {
            s_ScreenShadows = false;
            s_ScreenShadowMask = null;
            var light = LightingGlobals.MainLightOf();
            if (light == null || light.shadows == LightShadows.None || QualitySettings.shadows == ShadowQuality.Disable || !(QualitySettings.shadowDistance > 0f)) return false;
            if (GraphicsSettings.ScreenShadowsDisabled()) return false;
            var shadow = RenderDirectionalShadow(light, camera, context, width, height, collectScreenSpace, out _);
            if (shadow == null) return false;
            GfxStream.GlobalTexture(s_ShadowMapTextureId, TextureHandles.Of(shadow));
            s_ScreenShadows = true;
            s_ScreenShadowMask = shadow;
            return true;
        }

        /// <summary>The camera's depth texture (_CameraDepthTexture), drawn once per camera between
        /// its BeforeDepthTexture and AfterDepthTexture events, unbiased: its opaque objects'
        /// ShadowCaster passes.</summary>
        static RenderTexture CameraDepth(CameraContext context, int width, int height, Camera camera = null)
        {
            if (s_CameraDepth != null) return s_CameraDepth;
            s_CameraDepth = Temporary(new RenderTextureDescriptor(width, height, GraphicsFormat.None, GraphicsFormat.D24_UNorm_S8_UInt));
            if (s_CameraDepth.filterMode != FilterMode.Point) s_CameraDepth.filterMode = FilterMode.Point;
            camera ??= context.Camera;
            SetupCamera(TextureHandles.Of(s_CameraDepth), new Rect(0, 0, width, height), CameraClearFlags.Depth, Color.black, context.View, context.Projection, Camera.CubeFaceInvertFlag(camera, context.View), clipContext: context);
            RunEvent(camera, CameraEvent.BeforeDepthTexture, s_CameraDepth);
            GfxStream.Keyword("SHADOWS_DEPTH", true);
            GfxStream.GlobalVector(s_LightShadowBiasId, Vector4.zero);
            if (camera == null || !TryDrawBuiltinCameraDepthNative(camera, context))
            {
                EnsureBuiltinItemsMaterialized();
                var items = CollectionsMarshal.AsSpan(s_Items);
                Material lastSourceMat = null;
                Material lastDrawnMat = null;
                ulong lastDrawnHandle = 0;
                int lastPass = -1;
                bool lastHasPass = false;
                for (int i = 0; i < items.Length; i++)
                {
                    ref readonly var item = ref items[i];
                    if (item.Queue > 2500 || !IsLit(item)) continue;
                    var srcMat = item.Material;
                    Material material;
                    ulong matHandle;
                    int pass;
                    if (ReferenceEquals(srcMat, lastSourceMat))
                    {
                        if (!lastHasPass) continue;
                        material = lastDrawnMat;
                        matHandle = lastDrawnHandle;
                        pass = lastPass;
                    }
                    else
                    {
                        lastSourceMat = srcMat;
                        lastHasPass = ShadowCaster(srcMat, out material, out pass);
                        if (!lastHasPass)
                        {
                            lastDrawnMat = null;
                            lastDrawnHandle = 0;
                            lastPass = -1;
                            continue;
                        }
                        lastDrawnMat = material;
                        lastDrawnHandle = matHandle = material.Sync();
                        lastPass = pass;
                    }
                    if (ReferenceEquals(material, srcMat))
                        EmitDraw(in item, matHandle, pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                    else
                    {
                        var draw = item;
                        draw.Material = material;
                        EmitDraw(in draw, matHandle, pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                    }
                }
            }
            GfxStream.Keyword("SHADOWS_DEPTH", false);
            GfxStream.GlobalTexture(s_CameraDepthTextureId, TextureHandles.Of(s_CameraDepth));
            RunEvent(camera, CameraEvent.AfterDepthTexture, s_CameraDepth);
            return s_CameraDepth;
        }

        /// <summary>The material and pass a draw casts its shadow (and writes the depth texture)
        /// with: its shader's ShadowCaster pass, else its fallbacks' (drawn with the material's
        /// properties: surface and legacy shaders get theirs from there; measured:
        /// tests/projects/builtinrp depth_shadows_color, a Transparent/Cutout/Diffuse quad casts
        /// its cutout shadow). False when none has one. The built-in pipeline draws it even where
        /// the material disables it (measured: disabled_passes, a material asset and one set from
        /// script both still cast their shadows; renderer lists leave it out).</summary>
        internal static bool ShadowCaster(Material material, out Material drawn, out int pass)
        {
            drawn = material;
            var source = ShaderPassInfo.FindPassSource(material.shader, s_HasShadowCaster, out var info);
            pass = source != null ? info.ShadowCasterPass : -1;
            if (source == null) return false;
            if (source != material.shader) drawn = ReplacementMaterial(material, source);
            return true;
        }

        static RenderTexture s_CameraDepth;
        static RenderTexture s_CameraDepthNormals;
        static RenderTexture s_CameraResolvedDepth;
        static RenderTexture s_CameraReflections;
        static RenderTexture s_CameraMotionVectors;
        static RenderTexture s_GBuffer0, s_GBuffer1, s_GBuffer2, s_GBuffer3, s_GBuffer4;
        /// <summary>The depth buffer the motion vectors' moving objects test against when it is
        /// not <see cref="s_CameraDepth"/> (0: that one); a deferred camera's G-buffer depth.</summary>
        static ulong s_CameraDepthBuffer;

        /// <summary>The built-in directional cascade count: 1 when the active tier disables
        /// cascaded/screen-space shadow maps (<c>UNITY_NO_SCREENSPACE_SHADOWS</c>) or on an
        /// orthographic camera in the measured rendering profile; otherwise the quality level's
        /// cascade count.</summary>
        internal static int BuiltinShadowCascades(bool orthographic)
        {
            if (!GraphicsSettings.UsesScreenSpaceShadows) return 1;
            if (Compat.RenderingMeasured && orthographic) return 1;
            int count = QualitySettings.shadowCascades;
            return count >= 4 ? 4 : count >= 2 ? 2 : 1;
        }

        /// <summary>The depth format used for built-in shadow maps (<c>DefaultFormat.Shadow</c>,
        /// <see cref="GraphicsFormat.D16_UNorm"/> on Unity 6000.0 Linux OpenGL Core and Vulkan,
        /// tests/projects/lighting).</summary>
        internal static GraphicsFormat BuiltinShadowDepthFormat =>
            Compat.RenderingMeasured ? GraphicsFormat.D16_UNorm : GraphicsFormat.D24_UNorm_S8_UInt;

        internal static int BuiltinShadowAtlasHeight(int width, int cascades) =>
            Compat.RenderingMeasured && cascades == 2 ? width / 2 : width;

        internal static Matrix4x4 BuiltinShadowTileTransform(int atlas, int height, int tile, int cascade)
        {
            float sx = (float)tile / atlas, sy = (float)tile / height;
            float ox = (cascade % 2) * sx, oy = (cascade / 2) * sy;
            return new Matrix4x4(
                new Vector4(0.5f * sx, 0f, 0f, 0f),
                new Vector4(0f, 0.5f * sy, 0f, 0f),
                new Vector4(0f, 0f, GraphicsDeviceProfile.Current.ShadowDepthScale, 0f),
                new Vector4(0.5f * sx + ox, 0.5f * sy + oy, 0.5f, 1f));
        }

        /// <summary>The collector's pass for hard or soft shadows: the first pass of its SubShader
        /// tagged ShadowmapFilter HardShadow or PCF_SOFT (Unity's collector), else the first
        /// pass (a custom collector without those tags draws with it: measured,
        /// tests/projects/builtinfx settings_screenSpaceShadows_custom, soft shadows).</summary>
        static int CollectorPass(Shader shader, bool soft)
        {
            var declarations = Unbound.Runtime.ShaderDeclarations.Of(shader);
            int passGen = ShaderPassInfo.s_Generation;
            if (ReferenceEquals(s_LastCollectorShader, shader)
                && ReferenceEquals(s_LastCollectorDecls, declarations)
                && s_LastCollectorPassGen == passGen)
            {
                return soft ? s_LastCollectorSoftPass : s_LastCollectorHardPass;
            }
            int hardPass = 0, softPass = 0;
            bool foundHard = false, foundSoft = false;
            if (declarations.SubShadersKnown)
            {
                int pass = 0;
                foreach (var sub in declarations.SubShaders)
                {
                    if (sub.Tags.TryGetValue("ShadowmapFilter", out var tag))
                    {
                        if (!foundHard && tag == "HardShadow") { hardPass = pass; foundHard = true; }
                        else if (!foundSoft && tag == "PCF_SOFT") { softPass = pass; foundSoft = true; }
                        if (foundHard && foundSoft) break;
                    }
                    pass += sub.Passes.Count;
                }
            }
            s_LastCollectorShader = shader;
            s_LastCollectorDecls = declarations;
            s_LastCollectorPassGen = passGen;
            s_LastCollectorHardPass = hardPass;
            s_LastCollectorSoftPass = softPass;
            return soft ? softPass : hardPass;
        }

        /// <summary>A directional light's shadows: either collected into a screen-space mask (when
        /// <paramref name="collectScreenSpace"/> is true: desktop/cascaded forward or deferred) or
        /// returned as the single-cascade depth shadow map directly (when forward shaders compile
        /// with <c>UNITY_NO_SCREENSPACE_SHADOWS</c> and sample <c>_ShadowMapTexture</c> with a
        /// comparison sampler and <c>unity_WorldToShadow[0]</c>); null when it casts none.</summary>
        static RenderTexture RenderDirectionalShadow(Light light, Camera camera, CameraContext context, int width, int height,
            bool collectScreenSpace, out Matrix4x4 firstWorldToShadow)
        {
            firstWorldToShadow = Matrix4x4.identity;
            if (QualitySettings.shadows == ShadowQuality.Disable || !(QualitySettings.shadowDistance > 0f)) return null;
            float distance = Mathf.Min(QualitySettings.shadowDistance, context.FarClip);
            if (distance <= context.NearClip) return null;
            Material collector = null;
            if (collectScreenSpace)
            {
                // The project's collector shader where the target collects shadows in screen space,
                // else Unity's own collector (deferred shading always collects into a 2D mask).
                if (GraphicsSettings.UsesScreenSpaceShadows)
                {
                    collector = GraphicsSettings.RendererMaterial(BuiltinShaderType.ScreenSpaceShadows, ref s_Collector);
                }
                else
                {
                    if (s_OwnCollector == null)
                    {
                        var ownShader = Shader.Find("Hidden/Internal-ScreenSpaceShadows");
                        if (ownShader != null) s_OwnCollector = new Material(ownShader) { hideFlags = HideFlags.HideAndDontSave };
                    }
                    collector = s_OwnCollector;
                }
                if (collector == null) return null;
            }
            float nearPlaneOffset = QualitySettings.shadowNearPlaneOffset;
            int cascades = collectScreenSpace ? BuiltinShadowCascades(context.Orthographic) : 1;
            var ratios = cascades == 4 ? QualitySettings.shadowCascade4Split : new Vector3(QualitySettings.shadowCascade2Split, 0f, 0f);
            int atlas = ShadowMapSize(light, Mathf.Max(width, height));
            int tile = cascades == 1 ? atlas : atlas / 2;
            int atlasHeight = BuiltinShadowAtlasHeight(atlas, cascades);
            bool soft = light.shadows == LightShadows.Soft && QualitySettings.shadows == ShadowQuality.All;
            bool closeFit = Compat.RenderingMeasured && QualitySettings.shadowProjection == ShadowProjection.CloseFit;
            Bounds receiverBounds = default;
            if (closeFit && !TryComputeCloseFitReceiverBounds(context, light, out receiverBounds)) return null;

            // The camera's depth texture is only needed when collecting shadows in screen space.
            var depth = collectScreenSpace ? CameraDepth(context, width, height) : null;
            CollectCasters(light, context);
            GfxStream.Keyword("SHADOWS_DEPTH", true);

            // The cascades, each leaving its bias set (the last one's stays, as in the Editor).
            // Direct hard forward shadows use a dedicated PointShadow temporary bucket so they
            // never share or flip sampler state with bilinear shadow maps.
            var shadowDesc = new RenderTextureDescriptor(atlas, atlasHeight, GraphicsFormat.None, BuiltinShadowDepthFormat)
            {
                shadowSamplingMode = ShadowSamplingMode.CompareDepths,
            };
            bool pointShadow = !collectScreenSpace && !soft;
            var shadowMap = pointShadow ? TemporaryPointShadow(shadowDesc) : Temporary(shadowDesc);
            var shadowFilter = pointShadow ? FilterMode.Point : FilterMode.Bilinear;
            if (shadowMap.filterMode != shadowFilter) shadowMap.filterMode = shadowFilter;
            if (shadowMap.wrapMode != TextureWrapMode.Clamp) shadowMap.wrapMode = TextureWrapMode.Clamp;
            ulong shadowTarget = TextureHandles.Of(shadowMap);
            var lightToWorld = light.LocalToWorldNoScale;
            var forward = light.transform.forward;
            Array.Clear(s_WorldToShadow, 0, s_WorldToShadow.Length);
            Array.Clear(s_SplitSpheres, 0, s_SplitSpheres.Length);
            if (closeFit)
            {
                for (int c = 0; c < 4; c++) s_WorldToShadow[c * 16 + 15] = 1f;
            }
            Vector4 splitsNear = default, splitsFar = default, radii = default;
            float near = context.NearClip;
            var parameters = default(ScriptableCullingParameters);
            if (Compat.RenderingMeasured && !closeFit)
            {
                Span<Plane> planes = stackalloc Plane[6];
                Camera.BuiltinCullingPlanes(in context.Projection, in context.View, context.Position, context.Forward, context.NearClip, context.FarClip, context.HasExactCullingClips, planes);
                parameters.cullingPlaneCount = planes.Length;
                for (int i = 0; i < planes.Length; i++) parameters.SetCullingPlane(i, planes[i]);
                parameters.shadowDistance = distance;
            }
            // The casters draw with a hardware slope-scaled bias besides their shaders' (measured:
            // a slope factor of 1 matches the Editor's screen-space masks; the constant shows no
            // effect at these depths).
            GfxStream.DepthBias(1f, 1f);
            // The whole atlas is cleared, then each cascade draws into its tile.
            SetupCamera(shadowTarget, new Rect(0, 0, atlas, atlasHeight), CameraClearFlags.Depth, Color.black, Matrix4x4.identity, Matrix4x4.identity, 0);
            RunLightEvent(camera, light, LightEvent.BeforeShadowMap, shadowMap);
            float Ratio(int i) => i >= cascades - 1 ? 1f : i switch { 0 => ratios.x, 1 => ratios.y, _ => ratios.z };
            for (int c = 0; c < cascades; c++)
            {
                splitsNear[c] = c == 0 ? near : near + Ratio(c - 1) * (distance - near);
                splitsFar[c] = near + Ratio(c) * (distance - near);
                Matrix4x4 view, projection;
                Vector4 sphere;
                float cullingNear;
                if (closeFit)
                {
                    const float CloseFitSplitRadiusSq = 1e18f;
                    s_SplitSpheres[c * 4 + 3] = CloseFitSplitRadiusSq;
                    radii[c] = CloseFitSplitRadiusSq;
                    if (!CullingResults.DirectionalShadowSliceCloseFit(context, lightToWorld, c, cascades, ratios, tile, distance, in receiverBounds,
                        out view, out projection, out cullingNear, nearPlaneOffset: nearPlaneOffset))
                        continue;
                    sphere = default;
                }
                else
                {
                    if (!CullingResults.DirectionalShadowSlice(context, lightToWorld, c, cascades, ratios, tile, distance,
                        out view, out projection, out sphere, out cullingNear, nearPlaneOffset: nearPlaneOffset))
                        continue;
                }
                var rect = cascades == 1 ? new Rect(0, 0, atlas, atlas) : new Rect((c % 2) * tile, (c / 2) * tile, tile, tile);
                var cascadePass = (ShadowMapPass)((int)ShadowMapPass.DirectionalCascade0 << c);
                SetupCamera(shadowTarget, rect, CameraClearFlags.Nothing, Color.black, view, projection, 0);
                RunLightEvent(camera, light, LightEvent.BeforeShadowMapPass, shadowMap, cascadePass);
                float halfX = 1f / Mathf.Max(projection.m00, 1e-8f);
                float halfY = 1f / Mathf.Max(projection.m11, 1e-8f);
                float range = 2f / Mathf.Max(-projection.m22, 1e-8f);
                float texel = 2f * Mathf.Max(halfX, halfY) / tile;
                // The normal offset is the bias in texels, 3.65 times wider for the screen-space
                // soft PCF filter's kernel; direct shadow map sampling (UNITY_NO_SCREENSPACE_SHADOWS)
                // keeps 1x (measured: tests/projects/lighting's shadow_globals_* and
                // tests/projects/directshadows).
                float normalBias = light.shadowNormalBias * texel * (soft && collectScreenSpace ? 3.65f : 1f);
                // The bias in clip-space depth: twice the bias over the depth range on OpenGL
                // Core, scaled by the device's clip depth (Vulkan: half of it, negated).
                float clipBias = light.shadowBias * 2f / range * Unbound.Runtime.GraphicsDeviceProfile.Current.ClipDepthSlope;
                GfxStream.GlobalVector(s_LightShadowBiasId, new Vector4(clipBias, 1f, normalBias, 0f));
                GfxStream.GlobalVector(s_WorldSpaceLightPos0Id, new Vector4(-forward.x, -forward.y, -forward.z, 0f));
                var split = default(ShadowSplitData);
                if (Compat.RenderingMeasured)
                {
                    if (closeFit)
                        CullingResults.SetCloseFitCasterCullingPlanes(ref split, projection * view, cullingNear);
                    else
                        CullingResults.CasterCullingPlanes(ref parameters, context.Position, context.NearClip, cullingNear, sphere, forward, ref split);
                }
                DrawCasters(split);
                RunLightEvent(camera, light, LightEvent.AfterShadowMapPass, shadowMap, cascadePass);
                // Clip space to the cascade's tile of the atlas, depth as the shadow map stores it.
                var toTexture = BuiltinShadowTileTransform(atlas, atlasHeight, tile, c);
                var m = toTexture * projection * view;
                if (c == 0) firstWorldToShadow = m;
                for (int k = 0; k < 16; k++) s_WorldToShadow[c * 16 + k] = m[k % 4, k / 4];
                if (!closeFit)
                {
                    s_SplitSpheres[c * 4] = sphere.x;
                    s_SplitSpheres[c * 4 + 1] = sphere.y;
                    s_SplitSpheres[c * 4 + 2] = sphere.z;
                    s_SplitSpheres[c * 4 + 3] = sphere.w * sphere.w;
                    radii[c] = sphere.w * sphere.w;
                }
            }
            if (closeFit)
            {
                for (int c = cascades; c < 4; c++)
                {
                    splitsNear[c] = splitsFar[c - 1];
                    splitsFar[c] = splitsNear[c] * 1.01f;
                }
            }

            GfxStream.Keyword("SHADOWS_DEPTH", false);
            GfxStream.DepthBias(0f, 0f);
            RunLightEvent(camera, light, LightEvent.AfterShadowMap, shadowMap);

            GfxStream.GlobalArray(s_WorldToShadowId, 16, s_WorldToShadow);
            // Strength, far over distance, and the fade from half to 0.7 of the distance away from
            // a center 0.3 of the distance along the view (measured).
            GfxStream.GlobalVector(s_LightShadowDataId, LightShadowData(light, context));
            SetShadowFade(context);

            if (!collectScreenSpace)
            {
                float hx = 0.5f / atlas, hy = 0.5f / atlasHeight;
                s_ShadowOffsets[0] = -hx; s_ShadowOffsets[1] = -hy; s_ShadowOffsets[2] = 0f; s_ShadowOffsets[3] = 0f;
                s_ShadowOffsets[4] = hx; s_ShadowOffsets[5] = -hy; s_ShadowOffsets[6] = 0f; s_ShadowOffsets[7] = 0f;
                s_ShadowOffsets[8] = -hx; s_ShadowOffsets[9] = hy; s_ShadowOffsets[10] = 0f; s_ShadowOffsets[11] = 0f;
                s_ShadowOffsets[12] = hx; s_ShadowOffsets[13] = hy; s_ShadowOffsets[14] = 0f; s_ShadowOffsets[15] = 0f;
                GfxStream.GlobalArray(s_ShadowOffsetsId, 4, s_ShadowOffsets);
                return shadowMap;
            }

            // Collect into the screen-space mask.
            var mask = Temporary(new RenderTextureDescriptor(width, height, RenderTextureFormat.ARGB32, 0) { sRGB = false });
            SetupCamera(TextureHandles.Of(mask), new Rect(0, 0, width, height), CameraClearFlags.SolidColor, Color.white, context.View, context.Projection, Camera.CubeFaceInvertFlag(camera, context.View), clipContext: context);
            GfxStream.GlobalTexture(s_CameraDepthTextureId, TextureHandles.Of(depth));
            GfxStream.GlobalTexture(s_ShadowMapTextureId, shadowTarget);
            GfxStream.GlobalArray(s_ShadowSplitSpheresId, 4, s_SplitSpheres);
            GfxStream.GlobalVector(s_ShadowSplitSqRadiiId, radii);
            GfxStream.GlobalVector(s_LightSplitsNearId, splitsNear);
            GfxStream.GlobalVector(s_LightSplitsFarId, splitsFar);
            bool spheresFit = QualitySettings.shadowProjection == ShadowProjection.StableFit;
            GfxStream.Keyword("SHADOWS_SPLIT_SPHERES", spheresFit);
            GfxStream.Keyword("SHADOWS_SINGLE_CASCADE", cascades == 1);
            RunLightEvent(camera, light, LightEvent.BeforeScreenspaceMask, mask);
            var quad = CollectorQuad(context);
            var model = (context.Projection * context.View).inverseDoublePrecision;
            // Its shader declares _ShadowMapTexture, so the map is the draw's, not a global.
            s_CollectorProperties.Clear();
            try
            {
                s_CollectorProperties.SetTexture(s_ShadowMapTextureId, shadowMap);
                Unbound.Runtime.Profiling.RenderStats.NextDrawMesh(quad, 0);
                GfxStream.Draw(quad.Sync(), 0, collector.Sync(), CollectorPass(collector.shader, soft), model, Color.white, rawWinding: true, typedProperties: s_CollectorProperties);
            }
            finally
            {
                s_CollectorProperties.Clear();
            }
            RunLightEvent(camera, light, LightEvent.AfterScreenspaceMask, mask);
            GfxStream.Keyword("SHADOWS_SPLIT_SPHERES", false);
            GfxStream.Keyword("SHADOWS_SINGLE_CASCADE", false);
            return mask;
        }

        static readonly Vector4[] s_CollectorUvs4 = { new Vector4(0f, 0f, 0f, 0f), new Vector4(0f, 1f, 0f, 0f), new Vector4(1f, 1f, 0f, 0f), new Vector4(1f, 0f, 0f, 0f) };
        static readonly Vector3[] s_CollectorRays = new Vector3[4];
        static readonly Vector4[] s_CollectorRays4 = new Vector4[4];
        static bool s_CollectorQuadHasRays;

        /// <summary>A screen-covering quad in clip space whose second uv is the view ray to the far
        /// plane (Unity's camera space, +z forward), as the collector's vertex program reads it;
        /// rebuilt allocation-free only when the snapshotted rays change.</summary>
        static Mesh CollectorQuad(CameraContext context)
        {
            if (s_CollectorQuad != null && s_CollectorQuadHasRays
                && SameRays(s_CollectorRays, context.FarRay0, context.FarRay1, context.FarRay2, context.FarRay3))
                return s_CollectorQuad;
            bool first = s_CollectorQuad == null;
            s_CollectorQuad ??= new Mesh { name = "Shadow collector", hideFlags = HideFlags.HideAndDontSave };
            s_CollectorRays[0] = context.FarRay0;
            s_CollectorRays[1] = context.FarRay1;
            s_CollectorRays[2] = context.FarRay2;
            s_CollectorRays[3] = context.FarRay3;
            for (int i = 0; i < 4; i++)
            {
                var r = s_CollectorRays[i];
                s_CollectorRays4[i] = new Vector4(r.x, r.y, r.z, 0f);
            }
            s_CollectorQuadHasRays = true;
            if (first)
            {
                s_CollectorQuad.AdoptVertices(s_QuadPositions);
                s_CollectorQuad.SetUVsNoCopy(0, s_CollectorUvs4, 2);
            }
            s_CollectorQuad.SetUVsNoCopy(1, s_CollectorRays4, 3);
            if (first) s_CollectorQuad.SetTriangles(s_QuadTriangles, 0);
            return s_CollectorQuad;
        }

        static NativeBuiltinShadowCullParams BuildBuiltinShadowCullParams(Light light, CameraContext context, int frameCount)
        {
            bool isDir = light.type == LightType.Directional;
            var np = new NativeBuiltinShadowCullParams
            {
                CameraCullingMask = (uint)context.CullingMask,
                LightCullingMask = (uint)light.cullingMask,
                Lod = NativeLodParams.From(context.Camera != null, in context.LodParams),
                IsDirectional = isDir ? 1 : 0,
                LightPos = isDir ? default : light.transform.position,
                RangeSq = isDir ? 0f : light.range * light.range,
                LayerCullSpherical = context.LayerCullSpherical ? 1 : 0,
                RenderingMeasured = Compat.RenderingMeasured ? 1 : 0,
                CamPos = context.Position,
                CamForward = context.Forward,
                FrameCount = frameCount,
                TransformMeasured = Compat.TransformLocalPoseMatrixMeasured ? 1 : 0,
                BoundsMeasured = Compat.BoundsTransformMeasured ? 1 : 0,
                SceneCullingMask = context.Camera != null ? context.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects,
            };
            if (isDir)
            {
                var d = light.transform.forward;
                var m = context.Projection * context.View;
                uint pc = 0;
                for (int i = 0; i < 6; i++)
                {
                    int row = i / 2;
                    float sign = (i & 1) == 0 ? 1f : -1f;
                    var n = new Vector3(m.m30 + sign * m[row, 0], m.m31 + sign * m[row, 1], m.m32 + sign * m[row, 2]);
                    if (Vector3.Dot(n, d) > 0f) continue;
                    np.SweptPlanes[(int)pc++] = new NativePlane
                    {
                        Nx = n.x,
                        Ny = n.y,
                        Nz = n.z,
                        Distance = m.m33 + sign * m[row, 3],
                    };
                }
                np.PlaneCount = pc;
            }
            bool anyDist = false;
            var rawDists = context.LayerCullDistanceSpan;
            for (int layer = 0; layer < 32; layer++)
            {
                float dist = Compat.RenderingMeasured
                    ? ShadowCasterCulling.EffectiveLayerDistance(rawDists, light, layer)
                    : (layer < rawDists.Length ? rawDists[layer] : 0f);
                np.EffectiveLayerDistances[layer] = dist;
                if (dist != 0f) anyDist = true;
            }
            np.HasLayerDistances = anyDist ? 1 : 0;
            return np;
        }

        /// <summary>Pure-CPU Built-In RP shadow-caster visibility culling for skipped render frames:
        /// marks shadow casters reachable by active shadow-casting lights as visible without
        /// collecting draws, skinning, or allocating shadow maps.</summary>
        internal static void CullBuiltinShadowVisibilityForSkipRender(CameraContext context)
        {
            if (QualitySettings.shadows == ShadowQuality.Disable || !(QualitySettings.shadowDistance > 0f) || LightingGlobals.UseSceneHeadlight) return;
            if (context.Camera != null && context.Camera.actualRenderingPath == RenderingPath.VertexLit) return;
            float shadowDist = Mathf.Min(QualitySettings.shadowDistance, context.FarClip);
            bool dirEnabled = shadowDist > context.NearClip;
            ulong activeLightSceneMask = context.Camera != null ? context.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
            Span<Plane> camPlanes = stackalloc Plane[6];
            Camera.BuiltinCullingPlanes(in context.Projection, in context.View, context.Position, context.Forward,
                context.NearClip, context.FarClip, context.HasExactCullingClips, camPlanes);

            // Snapshot eligible lights before dispatching OnBecameVisible callbacks so scripts
            // enabling/disabling/spawning Lights cannot mutate Light.s_Enabled mid-enumeration.
            s_SkipRenderLights.Clear();
            foreach (var l in Light.s_Enabled)
            {
                if (!l || !l.isActiveAndEnabled || l.IsFullyBaked) continue;
                if (l.shadows == LightShadows.None || l.renderMode == LightRenderMode.ForceVertex
                    || l.shadowStrength <= 0f || l.intensity < LightImportance.MinimumVisibleIntensity)
                    continue;
                if (l.m_GameObject != null && (l.m_GameObject.EffectiveStageSceneCullingMask & activeLightSceneMask) == 0UL)
                    continue;
                if ((l.cullingMask & context.CullingMask) == 0) continue;

                var type = l.type;
                if (type == LightType.Directional)
                {
                    if (!dirEnabled) continue;
                }
                else if (type == LightType.Spot || type == LightType.Point)
                {
                    if (!ShadowCasterCulling.LightVisible(l, camPlanes)) continue;
                }
                else
                {
                    continue;
                }
                s_SkipRenderLights.Add(l);
            }
            if (s_SkipRenderLights.Count == 0) return;

            bool nativeSynced = RenderRegistry.Renderers.EnsureNativeSynced();
            int frameCount = Time.frameCount;
            try
            {
                for (int li = 0; li < s_SkipRenderLights.Count; li++)
                {
                    var light = s_SkipRenderLights[li];
                    if (!light || !light.isActiveAndEnabled) continue;
                    if (context.Camera != null && (!context.Camera || !context.Camera.isActiveAndEnabled)) break;
                    uint combinedMask = (uint)(light.cullingMask & context.CullingMask);
                    if (combinedMask == 0) continue;

                    if (nativeSynced)
                    {
                        RenderWorldNative.SyncDynamicRenderers(combinedMask, useCullingBounds: true, prepare: true);
                        var np = BuildBuiltinShadowCullParams(light, context, frameCount);
                        var counts = RenderWorldNative.CullBuiltinShadowCasters(in np, out var visBuf, out var newVisBuf);
                        int visCount = (int)counts.VisibleCount;
                        for (int i = 0; i < visCount; i++)
                        {
                            uint entry = visBuf[i];
                            var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                            if (!r) continue;
                            bool seen = (entry & RenderWorldNative.BuiltinInViewBit) != 0;
                            if (!seen) continue;
                            if (BakedLighting.CastsRealtimeShadow(light, r))
                                r.m_RenderedFrame = frameCount;
                            else
                                RenderWorldNative.UpdateRendererVisibility(r);
                        }
                        int newCount = (int)counts.NewlyVisibleCount;
                        if (newCount > 0)
                        {
                            var snapNew = RenderWorldNative.RentRendererList();
                            try
                            {
                                for (int i = 0; i < newCount; i++)
                                {
                                    var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
                                    if (!r) continue;
                                    if (BakedLighting.CastsRealtimeShadow(light, r))
                                        snapNew.Add(r);
                                    else
                                        RenderWorldNative.UpdateRendererVisibility(r);
                                }
                                DeliverNewlyVisibleFromNative(snapNew, frameCount);
                            }
                            finally
                            {
                                RenderWorldNative.ReturnRendererList(snapNew);
                            }
                        }
                    }
                    else
                    {
                        var culling = Culler.ForContext(context);
                        foreach (var renderer in RenderRegistry.Renderers)
                        {
                            if (!renderer || !(IsMeshLike(renderer) || renderer is LineRenderer || renderer is TrailRenderer) || renderer.forceRenderingOff) continue;
                            if (!renderer.enabled || !renderer.m_GameObject.activeInHierarchy || renderer.shadowCastingMode == ShadowCastingMode.Off) continue;
                            if ((renderer.m_GameObject.EffectiveSceneCullingMask & activeLightSceneMask) == 0UL) continue;
                            if (!BakedLighting.CastsRealtimeShadow(light, renderer)) continue;
                            int layer = 1 << renderer.m_GameObject.m_Layer;
                            if ((combinedMask & (uint)layer) == 0) continue;
                            if (!LODGroup.Drawn(renderer, in context.LodParams)) continue;
                            if (culling.SeesCaster(renderer, light)) renderer.MarkRendered();
                        }
                    }
                }
            }
            finally
            {
                s_SkipRenderLights.Clear();
            }
        }

        /// <summary>The shadow casters a light reaches: every enabled shadow-casting mesh renderer
        /// on its culling mask that can shade what the camera sees, into <see cref="s_Casters"/>.
        /// They count as rendered (visible), after the camera's own renderers (measured:
        /// tests/projects/messages, a caster above the view and a ShadowsOnly one are visible).</summary>
        internal static void CollectCasters(Light light, CameraContext context)
        {
            s_Casters.Clear();
            s_ResolvedCasters.Clear();
            s_BuiltinCasterCount = 0;
            s_BuiltinCasterLayoutEpoch = 0;
            s_BuiltinCasterContext = null;
            s_BuiltinCastersMaterialized = true;
            using var stripShadows = new StripShadowScope(context, true, light);
            var camDistances = Compat.RenderingMeasured ? context.LayerCullDistanceSpan : ReadOnlySpan<float>.Empty;
            bool spherical = Compat.RenderingMeasured && context.LayerCullSpherical;
            if (RenderRegistry.Renderers.EnsureNativeSynced())
            {
                uint combinedMask = (uint)(light.cullingMask & context.CullingMask);
                if (combinedMask != 0)
                {
                    RenderWorldNative.SyncDynamicRenderers(combinedMask, useCullingBounds: true, prepare: true);
                    int frameCount = Time.frameCount;
                    var np = BuildBuiltinShadowCullParams(light, context, frameCount);

                    var counts = RenderWorldNative.CullBuiltinShadowCasters(in np, out var visBuf, out var newVisBuf);
                    int visCount = (int)counts.VisibleCount;
                    int newCount = (int)counts.NewlyVisibleCount;
                    if (newCount > 0)
                    {
                        var snapVis = RenderWorldNative.RentShadowVisList();
                        var snapNew = RenderWorldNative.RentRendererList();
                        try
                        {
                            for (int i = 0; i < visCount; i++)
                            {
                                uint entry = visBuf[i];
                                var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                                if (!r) continue;
                                bool seen = (entry & RenderWorldNative.BuiltinInViewBit) != 0;
                                if (BakedLighting.CastsRealtimeShadow(light, r))
                                    snapVis.Add((r, seen));
                                else if (seen)
                                    RenderWorldNative.UpdateRendererVisibility(r);
                            }
                            for (int i = 0; i < newCount; i++)
                            {
                                var r = RenderRegistry.Renderers.SlotAt((int)newVisBuf[i]);
                                if (!r) continue;
                                if (BakedLighting.CastsRealtimeShadow(light, r))
                                    snapNew.Add(r);
                                else
                                    RenderWorldNative.UpdateRendererVisibility(r);
                            }
                            DeliverNewlyVisibleFromNative(snapNew, frameCount);
                            if (SkinningNative.HasBatch && snapVis.Count >= 2)
                            {
                                s_BuiltinSkinBatch.Clear();
                                for (int i = 0; i < snapVis.Count; i++)
                                {
                                    var r = snapVis[i].Item1;
                                    if (r is SkinnedMeshRenderer smr && !smr.m_Destroyed && smr.NeedsSkinForCurrentPass)
                                        s_BuiltinSkinBatch.Add(smr);
                                }
                                FlushBuiltinSkinBatch();
                            }
                            for (int i = 0; i < snapVis.Count; i++)
                            {
                                var (r, seen) = snapVis[i];
                                if (!r) continue;
                                if (seen) r.m_RenderedFrame = frameCount;
                                try { r.CollectDraws(context, s_Casters); }
                                catch (Exception e) { Debug.LogException(e, r); }
                            }
                        }
                        finally
                        {
                            RenderWorldNative.ReturnRendererList(snapNew);
                            RenderWorldNative.ReturnShadowVisList(snapVis);
                        }
                    }
                    else if (RenderWorldNative.HasDrawTable && !Trace.RenderDetailOn)
                    {
                        if (visCount > 0)
                        {
                            if (s_BuiltinCasterSlots == null || s_BuiltinCasterSlots.Length < visCount)
                                s_BuiltinCasterSlots = new uint[Math.Max(visCount, 64)];
                            int slotOut = 0;
                            for (int i = 0; i < visCount; i++)
                            {
                                uint entry = visBuf[i];
                                var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                                if (!r) continue;
                                bool seen = (entry & RenderWorldNative.BuiltinInViewBit) != 0;
                                if (!BakedLighting.CastsRealtimeShadow(light, r))
                                {
                                    if (seen) RenderWorldNative.UpdateRendererVisibility(r);
                                    continue;
                                }
                                if (seen) r.m_RenderedFrame = frameCount;
                                if (r is MeshRenderer || r is SkinnedMeshRenderer)
                                {
                                    s_BuiltinCasterSlots[slotOut++] = entry;
                                }
                                else
                                {
                                    try { r.CollectDraws(context, s_Casters); }
                                    catch (Exception e) { Debug.LogException(e, r); }
                                }
                            }
                            if (slotOut > 0)
                            {
                                s_BuiltinCasterCount = slotOut;
                                s_BuiltinCasterLayoutEpoch = RenderRegistry.Renderers.SlotLayoutEpoch;
                                s_BuiltinCasterContext = context;
                                s_BuiltinCastersMaterialized = false;
                            }
                        }
                    }
                    else
                    {
                        if (SkinningNative.HasBatch && visCount >= 2)
                        {
                            s_BuiltinSkinBatch.Clear();
                            for (int i = 0; i < visCount; i++)
                            {
                                var r = RenderRegistry.Renderers.SlotAt((int)(visBuf[i] & RenderWorldNative.SlotMask));
                                if (r is SkinnedMeshRenderer smr && !smr.m_Destroyed && smr.NeedsSkinForCurrentPass
                                    && BakedLighting.CastsRealtimeShadow(light, smr))
                                    s_BuiltinSkinBatch.Add(smr);
                            }
                            FlushBuiltinSkinBatch();
                        }
                        for (int i = 0; i < visCount; i++)
                        {
                            uint entry = visBuf[i];
                            var r = RenderRegistry.Renderers.SlotAt((int)(entry & RenderWorldNative.SlotMask));
                            if (!r) continue;
                            bool seen = (entry & RenderWorldNative.BuiltinInViewBit) != 0;
                            if (!BakedLighting.CastsRealtimeShadow(light, r))
                            {
                                if (seen) RenderWorldNative.UpdateRendererVisibility(r);
                                continue;
                            }
                            if (seen) r.m_RenderedFrame = frameCount;
                            try { r.CollectDraws(context, s_Casters); }
                            catch (Exception e) { Debug.LogException(e, r); }
                        }
                    }
                }
            }
            else
            {
                var culling = Culler.ForContext(context);
                ulong camSceneMask = context.Camera != null ? context.Camera.EffectiveSceneCullingMask : SceneConstants.GameViewObjects;
                foreach (var renderer in RenderRegistry.Renderers)
                {
                    if (!renderer || !(IsMeshLike(renderer) || renderer is LineRenderer || renderer is TrailRenderer) || renderer.forceRenderingOff) continue;
                    if (!renderer.enabled || !renderer.m_GameObject.activeInHierarchy || renderer.shadowCastingMode == ShadowCastingMode.Off) continue;
                    if ((renderer.m_GameObject.EffectiveSceneCullingMask & camSceneMask) == 0UL) continue;
                    if (!BakedLighting.CastsRealtimeShadow(light, renderer)) continue;
                    // Only what the camera's layers show casts shadows (measured:
                    // tests/projects/messages, a caster outside the culling mask is not visible).
                    int layer = 1 << renderer.m_GameObject.m_Layer;
                    if ((light.cullingMask & layer) == 0 || (context.CullingMask & layer) == 0) continue;
                    // A LOD group casts the shadows of the level the camera draws.
                    if (!LODGroup.Drawn(renderer, in context.LodParams)) continue;
                    bool seen = culling.SeesCaster(renderer, light);
                    if (seen) renderer.MarkRendered();
                    else if (Culler.TrustsBounds(renderer)) continue;
                    try { renderer.CollectDraws(context, s_Casters); }
                    catch (Exception e) { Debug.LogException(e, renderer); }
                }
            }
            // Graphics.DrawMesh draws that cast shadows.
            foreach (var item in s_Queued)
            {
                if (item.Lighting.Cast == ShadowCastingMode.Off || (light.cullingMask & (1 << item.Layer)) == 0) continue;
                if (Compat.RenderingMeasured && !ShadowCasterCulling.WithinLayerDistance(camDistances, spherical, light, item.Layer, item.CullBounds, context.Position, context.Forward))
                    continue;
                s_Casters.Add(item);
            }
            // Pre-resolve ShadowCaster material/pass/handle and culling bounds once per light so
            // multi-cascade directional (up to 4x) and point-cube (6x) passes avoid redundant
            // ShaderPassInfo scans, Material.Sync calls, and CullingBounds recomputations.
            ResolveCollectedCasters();
        }

        static void EnsureBuiltinCastersMaterialized()
        {
            if (s_BuiltinCastersMaterialized) return;
            s_BuiltinCastersMaterialized = true;
            int count = s_BuiltinCasterCount;
            var slots = s_BuiltinCasterSlots;
            if (count <= 0 || slots == null) return;
            var context = s_BuiltinCasterContext ?? s_FallbackCasterContext;
            BatchSkinSlotArray(slots, count);
            for (int i = 0; i < count; i++)
            {
                var r = RenderRegistry.Renderers.SlotAt((int)(slots[i] & RenderWorldNative.SlotMask));
                if (!r) continue;
                try { r.CollectDraws(context, s_Casters); }
                catch (Exception e) { Debug.LogException(e, r); }
            }
            ResolveCollectedCasters();
        }

        static void ResolveCollectedCasters()
        {
            int casterCount = s_Casters.Count;
            int startIdx = s_ResolvedCasters.Count;
            if (casterCount > startIdx)
            {
                if (s_ResolvedCasters.Capacity < casterCount) s_ResolvedCasters.Capacity = casterCount;
                var casterSpan = CollectionsMarshal.AsSpan(s_Casters);
                Material lastSrcMat = null;
                Material lastDrawnMat = null;
                ulong lastMatHandle = 0;
                int lastPass = -1;
                bool lastHasPass = false;
                for (int i = startIdx; i < casterCount; i++)
                {
                    ref readonly var source = ref casterSpan[i];
                    var srcMat = source.Material;
                    Material drawnMat;
                    ulong matHandle;
                    int pass;
                    if (ReferenceEquals(srcMat, lastSrcMat))
                    {
                        drawnMat = lastDrawnMat;
                        matHandle = lastMatHandle;
                        pass = lastPass;
                    }
                    else
                    {
                        lastSrcMat = srcMat;
                        // Preserve Sync of the original material even if it lacks a ShadowCaster pass.
                        ulong srcHandle = srcMat.Sync(profileDraw: false);
                        lastHasPass = ShadowCaster(srcMat, out drawnMat, out pass);
                        if (lastHasPass)
                        {
                            matHandle = ReferenceEquals(drawnMat, srcMat) ? srcHandle : drawnMat.Sync(profileDraw: false);
                            lastDrawnMat = drawnMat;
                            lastMatHandle = matHandle;
                            lastPass = pass;
                        }
                        else
                        {
                            drawnMat = null;
                            matHandle = 0;
                            pass = -1;
                            lastDrawnMat = null;
                            lastMatHandle = 0;
                            lastPass = -1;
                        }
                    }
                    bool trustsBounds;
                    Bounds cullBounds;
                    if (source.Renderer != null)
                    {
                        trustsBounds = Culler.TrustsBounds(source.Renderer);
                        cullBounds = trustsBounds ? source.Renderer.CullingBounds : default;
                    }
                    else
                    {
                        trustsBounds = true;
                        cullBounds = source.CullBounds;
                    }
                    s_ResolvedCasters.Add(new ResolvedCaster
                    {
                        Material = drawnMat,
                        MaterialHandle = matHandle,
                        SourceVersion = srcMat.m_Version,
                        Pass = pass,
                        TwoSided = CastingOf(in source) == ShadowCastingMode.TwoSided,
                        TrustsBounds = trustsBounds,
                        CullBounds = cullBounds,
                    });
                }
            }
        }

        internal static List<DrawItem> CollectedCastersForTests
        {
            get
            {
                EnsureBuiltinCastersMaterialized();
                return s_Casters;
            }
        }
        internal static RenderTexture CameraDepthForTests => s_CameraDepth;
        internal static RenderTexture ScreenShadowMaskForTests => s_ScreenShadowMask;
        internal static bool HasScreenShadowsForTests => s_ScreenShadows;
        internal static void RenderShadowsForTests(Camera camera, CameraContext context, int width, int height, bool deferred = false) =>
            RenderShadows(camera, context, width, height, deferred);

        internal static void RenderCloseFitDeferredForTests(
            Camera camera, CameraContext context, int width, int height,
            uint[] visibleSlots, int visibleCount, bool staleEpoch, out bool materialized)
        {
            bool prevPending = s_DeferredBuiltinItemsPending;
            var prevCam = s_DeferredBuiltinItemsCamera;
            var prevCtx = s_DeferredBuiltinItemsContext;
            var prevSlots = context.BuiltinVisibleSlots;
            int prevCount = context.BuiltinVisibleCount;
            int prevEpoch = context.BuiltinVisibleLayoutEpoch;
            try
            {
                s_Items.Clear();
                context.BuiltinVisibleSlots = visibleSlots;
                context.BuiltinVisibleCount = visibleCount;
                context.BuiltinVisibleLayoutEpoch = staleEpoch
                    ? RenderRegistry.Renderers.SlotLayoutEpoch - 1
                    : RenderRegistry.Renderers.SlotLayoutEpoch;
                s_DeferredBuiltinItemsPending = true;
                s_DeferredBuiltinItemsCamera = camera;
                s_DeferredBuiltinItemsContext = context;
                RenderShadows(camera, context, width, height, deferred: false);
                materialized = !s_DeferredBuiltinItemsPending;
            }
            finally
            {
                s_DeferredBuiltinItemsPending = prevPending;
                s_DeferredBuiltinItemsCamera = prevCam;
                s_DeferredBuiltinItemsContext = prevCtx;
                context.BuiltinVisibleSlots = prevSlots;
                context.BuiltinVisibleCount = prevCount;
                context.BuiltinVisibleLayoutEpoch = prevEpoch;
                s_Queued.Clear();
            }
        }
        static readonly DrawPropertyBuffer s_AddPassShadowTestScratch = new DrawPropertyBuffer(8);
        static readonly Vector4[] s_ShadowOffsetsScratch = new Vector4[4];

        internal static void AddPassShadowForTests(Light light, bool receives, Dictionary<int, object> properties, out string keyword, out string softKeyword)
        {
            s_AddPassShadowTestScratch.Clear();
            AddPassShadow(light, receives, s_AddPassShadowTestScratch, out keyword, out softKeyword);
            s_AddPassShadowTestScratch.CopyTo(properties);
            if (properties.TryGetValue(s_ShadowOffsetsId, out var offsets) && ReferenceEquals(offsets, s_ShadowOffsetsScratch))
                properties[s_ShadowOffsetsId] = (Vector4[])s_ShadowOffsetsScratch.Clone();
            s_AddPassShadowTestScratch.Clear();
        }
        internal static void ReleaseShadowTemporariesForTests() => ReleaseShadowTemporaries();

        internal static bool BuiltinSeesShadowSplit(in DrawItem source, in ShadowSplitData split)
        {
            if (source.Renderer != null)
            {
                // Retain renderers whose coarse bounds need not contain their drawn geometry.
                if (!Culler.TrustsBounds(source.Renderer)) return true;
                return ShadowCasterCulling.InsidePlanes(source.Renderer.CullingBounds, split);
            }
            return ShadowCasterCulling.InsidePlanes(source.CullBounds, split);
        }

        /// <summary>The casters' ShadowCaster passes; a TwoSided caster draws both faces (its
        /// pass's culling off).</summary>
        static void DrawCasters(ShadowSplitData split = default)
        {
            if (!s_BuiltinCastersMaterialized && s_BuiltinCasterCount > 0)
            {
                if (TryDrawBuiltinCastersNative(s_BuiltinCasterContext, s_BuiltinCasterSlots, s_BuiltinCasterCount, s_BuiltinCasterLayoutEpoch, in split))
                {
                    if (s_Casters.Count == 0) return;
                }
                else
                {
                    EnsureBuiltinCastersMaterialized();
                }
            }
            bool twoSided = false;
            var casters = CollectionsMarshal.AsSpan(s_Casters);
            bool hasPlanes = split.cullingPlaneCount > 0;
            if (s_ResolvedCasters.Count == casters.Length)
            {
                var resolved = CollectionsMarshal.AsSpan(s_ResolvedCasters);
                for (int i = 0; i < casters.Length; i++)
                {
                    ref var rc = ref resolved[i];
                    if (rc.Pass < 0) continue;
                    if (hasPlanes && rc.TrustsBounds && !ShadowCasterCulling.InsidePlanes(rc.CullBounds, split)) continue;
                    ref readonly var source = ref casters[i];
                    if (rc.TwoSided != twoSided)
                    {
                        twoSided = rc.TwoSided;
                        GfxStream.CullOverride(twoSided ? CullMode.Off : (CullMode?)null);
                    }
                    if (ReferenceEquals(rc.Material, source.Material))
                    {
                        ulong matHandle = rc.Material.m_Dirty ? (rc.MaterialHandle = rc.Material.Sync(profileDraw: false)) : rc.MaterialHandle;
                        EmitDraw(in source, matHandle, rc.Pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                    }
                    else
                    {
                        if (source.Material.m_Dirty || source.Material.m_Version != rc.SourceVersion)
                        {
                            source.Material.Sync(profileDraw: false);
                            if (!ShadowCaster(source.Material, out var refreshed, out int refreshedPass))
                            {
                                rc.Material = null;
                                rc.MaterialHandle = 0;
                                rc.Pass = -1;
                                rc.SourceVersion = source.Material.m_Version;
                                continue;
                            }
                            rc.Material = refreshed;
                            rc.Pass = refreshedPass;
                            rc.MaterialHandle = refreshed.Sync(profileDraw: false);
                            rc.SourceVersion = source.Material.m_Version;
                        }
                        else if (rc.Material.m_Dirty)
                        {
                            rc.MaterialHandle = rc.Material.Sync(profileDraw: false);
                        }
                        var item = source;
                        item.Material = rc.Material;
                        EmitDraw(in item, rc.MaterialHandle, rc.Pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                    }
                }
                if (twoSided) GfxStream.CullOverride(null);
                return;
            }
            for (int i = 0; i < casters.Length; i++)
            {
                ref readonly var source = ref casters[i];
                if (hasPlanes && !BuiltinSeesShadowSplit(in source, split)) continue;
                if (!ShadowCaster(source.Material, out var material, out int pass)) continue;
                bool both = CastingOf(in source) == ShadowCastingMode.TwoSided;
                if (both != twoSided)
                {
                    twoSided = both;
                    GfxStream.CullOverride(both ? CullMode.Off : (CullMode?)null);
                }
                if (ReferenceEquals(material, source.Material))
                    EmitDraw(in source, material.Sync(), pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                else
                {
                    var item = source;
                    item.Material = material;
                    EmitDraw(in item, material.Sync(), pass, false, false, dispatch: RenderDispatchContext.NoSpriteMasking, reflectionProbes: false);
                }
            }
            if (twoSided) GfxStream.CullOverride(null);
        }

        /// <summary>Computes the aggregated world-space AABB of all camera-visible opaque
        /// (<c>renderQueue &lt;= 2500</c>) shadow-receiving geometry for
        /// <see cref="ShadowProjection.CloseFit"/> without allocating. Returns false when no
        /// visible opaque receiver exists.</summary>
        static bool TryComputeCloseFitReceiverBounds(CameraContext context, Light light, out Bounds receiverBounds)
        {
            receiverBounds = default;
            int lightMask = light.cullingMask;
            bool any = false;
            Vector3 min = default, max = default;
            if (s_DeferredBuiltinItemsPending)
            {
                bool canUseDeferredSlots = s_Queued.Count == 0
                    && Immediate.Queued.Count == 0
                    && context.BuiltinVisibleCount >= 0
                    && context.BuiltinVisibleLayoutEpoch == RenderRegistry.Renderers.SlotLayoutEpoch
                    && RenderRegistry.Renderers.EnsureNativeSynced();
                if (canUseDeferredSlots)
                {
                    for (int si = 0; si < Sources.Count; si++)
                    {
                        if (Sources[si] is not CanvasSystem)
                        {
                            canUseDeferredSlots = false;
                            break;
                        }
                    }
                }
                if (!canUseDeferredSlots)
                    EnsureBuiltinItemsMaterialized();
            }
            if (s_DeferredBuiltinItemsPending)
            {
                int visCount = context.BuiltinVisibleCount;
                var visSlots = context.BuiltinVisibleSlots;
                if (visSlots != null && visCount > 0)
                {
                    for (int i = 0; i < visCount; i++)
                    {
                        var r = RenderRegistry.Renderers.SlotAt((int)(visSlots[i] & RenderWorldNative.SlotMask));
                        if (!r || !r.enabled || r.forceRenderingOff
                            || r.m_GameObject == null || !r.m_GameObject.activeInHierarchy
                            || !r.receiveShadows || r.shadowCastingMode == ShadowCastingMode.ShadowsOnly)
                            continue;
                        if ((lightMask & (1 << r.m_GameObject.m_Layer)) == 0) continue;
                        if (!HasOpaqueMaterialAndGeometry(r)) continue;
                        var b = r.bounds;
                        if (!IsFiniteBounds(in b)) continue;
                        EncapsulateBounds(in b, ref any, ref min, ref max);
                    }
                }
            }
            else
            {
                var items = CollectionsMarshal.AsSpan(s_Items);
                for (int i = 0; i < items.Length; i++)
                {
                    ref readonly var item = ref items[i];
                    if (item.Queue > (int)RenderQueue.GeometryLast) continue;
                    if (!ReceivesShadows(in item)) continue;
                    if ((lightMask & (1 << LayerOf(in item))) == 0) continue;
                    var b = BoundsOf(in item);
                    if (!IsFiniteBounds(in b)) continue;
                    EncapsulateBounds(in b, ref any, ref min, ref max);
                }
            }
            if (!any) return false;
            receiverBounds.SetMinMax(min, max);
            return true;
        }

        static bool HasOpaqueMaterialAndGeometry(Renderer r)
        {
            int maxMats = int.MaxValue;
            if (r is MeshRenderer mr)
            {
                var filterMesh = mr.CachedFilterMesh();
                if (filterMesh != null)
                {
                    if (filterMesh.subMeshCount <= 0) return false;
                    maxMats = filterMesh.subMeshCount;
                }
                else if (mr.UsesCombinedStaticMesh(out var combined))
                {
                    if (combined == null || combined.subMeshCount <= 0) return false;
                }
                else if (!(TextMesh.HasAnyLive && TextMesh.Of(r.m_GameObject) != null))
                {
                    return false;
                }
            }
            else if (r is SkinnedMeshRenderer smr)
            {
                var sm = smr.sharedMesh;
                if (sm == null || sm.subMeshCount <= 0) return false;
                maxMats = sm.subMeshCount;
            }
            var mats = r.m_Materials;
            if (mats == null || mats.Length == 0) return false;
            int count = Math.Min(mats.Length, maxMats);
            for (int i = 0; i < count; i++)
            {
                var m = mats[i];
                if (m != null && m.renderQueue <= (int)RenderQueue.GeometryLast) return true;
            }
            return false;
        }

        static bool IsFiniteBounds(in Bounds b) =>
            float.IsFinite(b.center.x) && float.IsFinite(b.center.y) && float.IsFinite(b.center.z)
            && float.IsFinite(b.extents.x) && float.IsFinite(b.extents.y) && float.IsFinite(b.extents.z);

        static void EncapsulateBounds(in Bounds b, ref bool any, ref Vector3 min, ref Vector3 max)
        {
            var bmin = b.min;
            var bmax = b.max;
            if (!any)
            {
                any = true;
                min = bmin;
                max = bmax;
                return;
            }
            if (bmin.x < min.x) min.x = bmin.x;
            if (bmin.y < min.y) min.y = bmin.y;
            if (bmin.z < min.z) min.z = bmin.z;
            if (bmax.x > max.x) max.x = bmax.x;
            if (bmax.y > max.y) max.y = bmax.y;
            if (bmax.z > max.z) max.z = bmax.z;
        }

        /// <summary>_LightShadowData: the light's shadow darkness (1 - strength), the far plane over
        /// the shadow distance, and the fade scale/offset (StableFit: sphere fade from 0.5 to 0.7
        /// of distance, offset -2.5; CloseFit: linear Z fade from 0.8 to 1.0 of distance, offset
        /// -4.0; measured on Unity 6000.0.71f1).</summary>
        static Vector4 LightShadowData(Light light, CameraContext context)
        {
            float distance = Mathf.Max(Mathf.Min(QualitySettings.shadowDistance, context.FarClip), 1e-4f);
            float fadeOffset = Compat.RenderingMeasured && QualitySettings.shadowProjection == ShadowProjection.CloseFit ? -4f : -2.5f;
            return new Vector4(1f - light.shadowStrength, context.FarClip / distance, 1f / (0.2f * distance), fadeOffset);
        }

        /// <summary>The fade's center and type: StableFit fades radially from 0.3 of the shadow
        /// distance along the view (w = 1); CloseFit fades linearly in view Z (0, 0, 0, 0; measured
        /// on Unity 6000.0.71f1).</summary>
        static void SetShadowFade(CameraContext context)
        {
            if (Compat.RenderingMeasured && QualitySettings.shadowProjection == ShadowProjection.CloseFit)
            {
                GfxStream.GlobalVector(s_ShadowFadeCenterAndTypeId, Vector4.zero);
                return;
            }
            float distance = Mathf.Min(QualitySettings.shadowDistance, context.FarClip);
            var fadeCenter = context.Position + context.Forward * (0.3f * distance);
            GfxStream.GlobalVector(s_ShadowFadeCenterAndTypeId, new Vector4(fadeCenter.x, fadeCenter.y, fadeCenter.z, 1f));
        }

        /// <summary>A spot, point, or additional directional light's shadow, for its ForwardAdd draws.</summary>
        sealed class LightShadow
        {
            internal RenderTexture Map;
            internal readonly Matrix4x4[] WorldToShadow = { Matrix4x4.identity, Matrix4x4.identity, Matrix4x4.identity, Matrix4x4.identity };
            internal bool HasWorldToShadow;
            internal Vector4 Data;
            internal bool Soft;
            /// <summary>A point light's: its cube map's projection (_LightPositionRange,
            /// _LightProjectionParams).</summary>
            internal Vector4 PositionRange, ProjectionParams;
            internal bool Cube;
            /// <summary>A directional light's: a screen-space mask or direct shadow map (SHADOWS_SCREEN).</summary>
            internal bool Screen;

            internal void Reset()
            {
                Map = null;
                HasWorldToShadow = false;
                Data = default;
                Soft = false;
                PositionRange = default;
                ProjectionParams = default;
                Cube = false;
                Screen = false;
            }
        }

        static Dictionary<Light, LightShadow> s_LightShadows = new Dictionary<Light, LightShadow>();
        static readonly Stack<LightShadow> s_LightShadowPool = new Stack<LightShadow>();

        static LightShadow RentLightShadow() => s_LightShadowPool.Count > 0 ? s_LightShadowPool.Pop() : new LightShadow();

        static void ClearLightShadows()
        {
            foreach (var entry in s_LightShadows.Values)
            {
                entry.Reset();
                s_LightShadowPool.Push(entry);
            }
            s_LightShadows.Clear();
        }
        static readonly HashSet<string> s_ShadowWarnings = new HashSet<string>();
        static readonly int s_ShadowMapTextureId = Shader.PropertyToID("_ShadowMapTexture");
        static readonly int s_WorldToShadowId = Shader.PropertyToID("unity_WorldToShadow");
        static readonly int s_LightShadowDataId = Shader.PropertyToID("_LightShadowData");
        static readonly int s_ShadowOffsetsId = Shader.PropertyToID("_ShadowOffsets");
        static readonly int s_LightPositionRangeId = Shader.PropertyToID("_LightPositionRange");
        static readonly int s_LightProjectionParamsId = Shader.PropertyToID("_LightProjectionParams");

        /// <summary>The shadows of the camera's other shadowed lights (directional, spot and
        /// point), drawn before the main light's and the scene.</summary>
        static void RenderAdditionalShadows(Camera camera, CameraContext context, int width, int height, bool collectScreenSpace)
        {
            ClearLightShadows();
            if (QualitySettings.shadows == ShadowQuality.Disable || !(QualitySettings.shadowDistance > 0f)) return;
            bool any = false;
            foreach (var light in ForwardLights.Lights)
            {
                if (light.shadows == LightShadows.None || light.renderMode == LightRenderMode.ForceVertex || light.shadowStrength <= 0f) continue;
                switch (light.type)
                {
                    case LightType.Spot:
                        RenderSpotShadow(light, camera, context, width, height);
                        any = true;
                        break;
                    case LightType.Point:
                        RenderPointShadow(light, camera, context, width, height);
                        any = true;
                        break;
                    case LightType.Directional:
                        var shadow = RenderDirectionalShadow(light, camera, context, width, height, collectScreenSpace, out var firstMatrix);
                        if (shadow != null)
                        {
                            var entry = RentLightShadow();
                            entry.Map = shadow;
                            entry.Data = LightShadowData(light, context);
                            entry.Screen = true;
                            if (!collectScreenSpace)
                            {
                                entry.WorldToShadow[0] = firstMatrix;
                                entry.WorldToShadow[1] = Matrix4x4.identity;
                                entry.WorldToShadow[2] = Matrix4x4.identity;
                                entry.WorldToShadow[3] = Matrix4x4.identity;
                                entry.HasWorldToShadow = true;
                            }
                            s_LightShadows[light] = entry;
                            any = true;
                        }
                        break;
                    default:
                        if (s_ShadowWarnings.Add(light.type.ToString()))
                            Debug.LogWarning($"Unbound: shadows of {light.type} lights are not drawn by the built-in renderer ('{light.name}' casts none).");
                        break;
                }
            }
            if (any) SetShadowFade(context);
        }

        static void RenderSpotShadow(Light light, Camera camera, CameraContext context, int width, int height)
        {
            var t = light.transform;
            float range = Mathf.Max(light.range, 1e-3f);
            float near = Mathf.Clamp(light.shadowNearPlane, 1e-3f, range * 0.5f);
            // The light's pixel size: its cone's outline on screen.
            float tan = Mathf.Tan(light.spotAngle * 0.5f * Mathf.Deg2Rad);
            Span<Vector3> points = stackalloc Vector3[17];
            var origin = t.position;
            var rot = t.rotation;
            points[0] = origin;
            for (int i = 0; i < 16; i++)
            {
                float a = i * Mathf.PI / 8f;
                points[i + 1] = origin + rot * new Vector3(Mathf.Cos(a) * tan * range, Mathf.Sin(a) * tan * range, range);
            }
            int size = ShadowMapSize(light, PixelSize(context, width, height, points));
            var map = Temporary(new RenderTextureDescriptor(size, size, GraphicsFormat.None, BuiltinShadowDepthFormat) { shadowSamplingMode = ShadowSamplingMode.CompareDepths });
            if (map.filterMode != FilterMode.Bilinear) map.filterMode = FilterMode.Bilinear;
            if (map.wrapMode != TextureWrapMode.Clamp) map.wrapMode = TextureWrapMode.Clamp;
            var view = Matrix4x4.Scale(new Vector3(1f, 1f, -1f)) * light.WorldToLocalNoScale;
            var projection = Matrix4x4.PerspectiveDoublePrecision(light.spotAngle, 1f, near, range);

            CollectCasters(light, context);
            GfxStream.DepthBias(1f, 1f);
            GfxStream.Keyword("SHADOWS_DEPTH", true);
            SetupCamera(TextureHandles.Of(map), new Rect(0, 0, size, size), CameraClearFlags.Depth, Color.black, view, projection, 0);
            RunLightEvent(camera, light, LightEvent.BeforeShadowMap, map);
            RunLightEvent(camera, light, LightEvent.BeforeShadowMapPass, map, ShadowMapPass.Spotlight);
            // Twice the bias in clip-space depth, scaled by the device's clip depth as a
            // directional light's, no normal offset (measured, shadow_globals_spot_*).
            float spotBias = 2f * light.shadowBias * Unbound.Runtime.GraphicsDeviceProfile.Current.ClipDepthSlope;
            GfxStream.GlobalVector(s_LightShadowBiasId, new Vector4(spotBias, 0f, 0f, 0f));
            GfxStream.GlobalVector(s_WorldSpaceLightPos0Id, new Vector4(origin.x, origin.y, origin.z, 1f));
            DrawCasters();
            RunLightEvent(camera, light, LightEvent.AfterShadowMapPass, map, ShadowMapPass.Spotlight);
            GfxStream.Keyword("SHADOWS_DEPTH", false);
            GfxStream.DepthBias(0f, 0f);
            RunLightEvent(camera, light, LightEvent.AfterShadowMap, map);

            // Depth as the shadow map stores it (reversed where the device's depth is).
            var toTexture = Matrix4x4.TRS(new Vector3(0.5f, 0.5f, 0.5f), Quaternion.identity,
                new Vector3(0.5f, 0.5f, Unbound.Runtime.GraphicsDeviceProfile.Current.ShadowDepthScale));
            var spotEntry = RentLightShadow();
            spotEntry.Map = map;
            spotEntry.WorldToShadow[0] = toTexture * projection * view;
            spotEntry.WorldToShadow[1] = Matrix4x4.identity;
            spotEntry.WorldToShadow[2] = Matrix4x4.identity;
            spotEntry.WorldToShadow[3] = Matrix4x4.identity;
            spotEntry.HasWorldToShadow = true;
            spotEntry.Data = LightShadowData(light, context);
            spotEntry.Soft = light.shadows == LightShadows.Soft && QualitySettings.shadows == ShadowQuality.All;
            s_LightShadows[light] = spotEntry;
        }

        // The cube faces as OpenGL addresses them: +X, -X, +Y, -Y, +Z, -Z, each looked at with
        // its up vector (the view of a face keeps the world's handedness, so its draws cull the
        // other faces).
        static readonly (Vector3 Forward, Vector3 Up)[] s_CubeFaces =
        {
            (Vector3.right, Vector3.down), (Vector3.left, Vector3.down),
            (Vector3.up, Vector3.forward), (Vector3.down, Vector3.back),
            (Vector3.forward, Vector3.down), (Vector3.back, Vector3.down),
        };

        static void RenderPointShadow(Light light, Camera camera, CameraContext context, int width, int height)
        {
            var p = light.transform.position;
            float range = Mathf.Max(light.range, 1e-3f);
            // The light's pixel size: its sphere's bounds on screen.
            Span<Vector3> points = stackalloc Vector3[8];
            for (int i = 0; i < 8; i++)
                points[i] = p + new Vector3((i & 1) != 0 ? range : -range, (i & 2) != 0 ? range : -range, (i & 4) != 0 ? range : -range);
            int size = ShadowMapSize(light, PixelSize(context, width, height, points));
            var map = Temporary(new RenderTextureDescriptor(size, size, GraphicsFormat.None, BuiltinShadowDepthFormat)
            {
                dimension = TextureDimension.Cube,
                shadowSamplingMode = ShadowSamplingMode.CompareDepths,
            });
            // Near at the light's shadow near plane, far just past its range (measured,
            // shadow_globals_point_*: _LightProjectionParams).
            float near = Mathf.Clamp(light.shadowNearPlane, 1e-3f, range * 0.5f), far = range * 1.01f;
            var projection = Matrix4x4.PerspectiveDoublePrecision(90f, 1f, near, far);
            ulong handle = TextureHandles.Of(map);

            CollectCasters(light, context);
            GfxStream.DepthBias(1f, 1f);
            GfxStream.Keyword("SHADOWS_CUBE", true);
            // Twice the bias, a world distance the built-in shaders do not read for depth cube
            // maps; half of it on Vulkan, unsigned (measured: shadow_globals_point_*).
            float pointBias = 2f * light.shadowBias * Mathf.Abs(Unbound.Runtime.GraphicsDeviceProfile.Current.ClipDepthSlope);
            GfxStream.GlobalVector(s_LightShadowBiasId, new Vector4(pointBias, 0f, 0f, 0f));
            GfxStream.GlobalVector(s_WorldSpaceLightPos0Id, new Vector4(p.x, p.y, p.z, 1f));
            GfxStream.GlobalVector(s_LightPositionRangeId, new Vector4(p.x, p.y, p.z, 1f / range));
            for (int face = 0; face < 6; face++)
            {
                var (f, up) = s_CubeFaces[face];
                var side = Vector3.Cross(f, up).normalized;
                var u = Vector3.Cross(side, f);
                var view = new Matrix4x4(
                    new Vector4(side.x, u.x, -f.x, 0f),
                    new Vector4(side.y, u.y, -f.y, 0f),
                    new Vector4(side.z, u.z, -f.z, 0f),
                    new Vector4(-Vector3.Dot(side, p), -Vector3.Dot(u, p), Vector3.Dot(f, p), 1f));
                SetupCamera(handle, new Rect(0, 0, size, size), CameraClearFlags.Depth, Color.black, view, projection, GfxStream.CameraInvertCulling, face);
                if (face == 0) RunLightEvent(camera, light, LightEvent.BeforeShadowMap, map);
                var facePass = (ShadowMapPass)((int)ShadowMapPass.PointlightPositiveX << face);
                RunLightEvent(camera, light, LightEvent.BeforeShadowMapPass, map, facePass);
                DrawCasters();
                RunLightEvent(camera, light, LightEvent.AfterShadowMapPass, map, facePass);
            }
            GfxStream.Keyword("SHADOWS_CUBE", false);
            GfxStream.DepthBias(0f, 0f);
            RunLightEvent(camera, light, LightEvent.AfterShadowMap, map);

            var pointEntry = RentLightShadow();
            pointEntry.Map = map;
            pointEntry.Data = LightShadowData(light, context);
            pointEntry.Soft = light.shadows == LightShadows.Soft && QualitySettings.shadows == ShadowQuality.All;
            pointEntry.Cube = true;
            pointEntry.PositionRange = new Vector4(p.x, p.y, p.z, 1f / range);
            // The receiver's depth: far/(near-far) and near*far/(near-far), its bias and the
            // 0.97 scale (measured).
            pointEntry.ProjectionParams = new Vector4(far / (near - far), near * far / (near - far), light.shadowBias, 0.97f);
            s_LightShadows[light] = pointEntry;
        }

        /// <summary>The larger side, in pixels, of the screen rectangle a light's outline covers
        /// (the whole screen when it reaches behind the camera).</summary>
        static float PixelSize(CameraContext context, int width, int height, ReadOnlySpan<Vector3> points)
        {
            var vp = context.Projection * context.View;
            float minX = 1f, minY = 1f, maxX = -1f, maxY = -1f;
            for (int i = 0; i < points.Length; i++)
            {
                var point = points[i];
                var c = vp * new Vector4(point.x, point.y, point.z, 1f);
                if (c.w <= 1e-4f) return Mathf.Max(width, height);
                float invW = 1f / c.w;
                float x = c.x * invW, y = c.y * invW;
                if (x < minX) minX = x;
                if (x > maxX) maxX = x;
                if (y < minY) minY = y;
                if (y > maxY) maxY = y;
            }
            float w = (Mathf.Clamp(maxX, -1f, 1f) - Mathf.Clamp(minX, -1f, 1f)) * 0.5f * width;
            float h = (Mathf.Clamp(maxY, -1f, 1f) - Mathf.Clamp(minY, -1f, 1f)) * 0.5f * height;
            return Mathf.Max(0f, Mathf.Max(w, h));
        }

        /// <summary>A ForwardAdd draw's shadow of its light: the light's shadow map and variables,
        /// and the keywords that sample it.</summary>
        static void AddPassShadow(Light light, bool receives, DrawPropertyBuffer properties, out string keyword, out string softKeyword)
        {
            keyword = softKeyword = null;
            if (!receives || !s_LightShadows.TryGetValue(light, out var shadow)) return;
            properties.SetTexture(s_ShadowMapTextureId, shadow.Map);
            properties.SetVector(s_LightShadowDataId, shadow.Data);
            if (shadow.Screen)
            {
                if (shadow.HasWorldToShadow)
                    properties.SetMatrixArray(s_WorldToShadowId, shadow.WorldToShadow);
                keyword = "SHADOWS_SCREEN";
                return;
            }
            if (shadow.Cube)
            {
                properties.SetVector(s_LightPositionRangeId, shadow.PositionRange);
                properties.SetVector(s_LightProjectionParamsId, shadow.ProjectionParams);
                keyword = "SHADOWS_CUBE";
                if (shadow.Soft) softKeyword = "SHADOWS_SOFT";
                return;
            }
            properties.SetMatrixArray(s_WorldToShadowId, shadow.WorldToShadow);
            keyword = "SHADOWS_DEPTH";
            if (!shadow.Soft) return;
            float h = 0.5f / shadow.Map.width;
            var offsets = s_ShadowOffsetsScratch;
            offsets[0] = new Vector4(-h, -h, 0f, 0f);
            offsets[1] = new Vector4(h, -h, 0f, 0f);
            offsets[2] = new Vector4(-h, h, 0f, 0f);
            offsets[3] = new Vector4(h, h, 0f, 0f);
            properties.SetVectorArray(s_ShadowOffsetsId, offsets);
            softKeyword = "SHADOWS_SOFT";
        }

        static readonly Stack<List<CommandBuffer>> s_LightBufferListPool = new Stack<List<CommandBuffer>>(4);

        /// <summary>Runs a light's command buffers for an event (and shadow map pass), with
        /// <paramref name="active"/> the current target (BuiltinRenderTextureType.CurrentActive).</summary>
        static void RunLightEvent(Camera camera, Light light, LightEvent evt, RenderTexture active, ShadowMapPass pass = ShadowMapPass.All)
        {
            if (light.commandBufferCount == 0) return;
            var buffers = s_LightBufferListPool.Count > 0 ? s_LightBufferListPool.Pop() : new List<CommandBuffer>(4);
            try
            {
                light.CommandBuffersAt(evt, pass, buffers);
                if (buffers.Count == 0) return;
                var saved = GfxStream.Current;
                var previous = RenderTexture.SaveActive();
                RenderTexture.SetActiveQuietly(active);
                try
                {
                    for (int i = 0; i < buffers.Count; i++)
                    {
                        var context = CommandBuffer.Context.Rent(camera, camera.targetTexture);
                        try { buffers[i].ExecuteIn(context); }
                        catch (Exception e) { Debug.LogException(e); }
                        finally { CommandBuffer.Context.Return(context); }
                    }
                }
                finally
                {
                    GfxStream.Restore(saved);
                    RenderTexture.RestoreActive(previous);
                }
            }
            finally
            {
                buffers.Clear();
                if (s_LightBufferListPool.Count < 8) s_LightBufferListPool.Push(buffers);
            }
        }

        static RenderTexture Temporary(RenderTextureDescriptor descriptor)
        {
            var rt = RenderTexture.GetTemporary(descriptor);
            s_ShadowTemporaries.Add(rt);
            return rt;
        }

        static RenderTexture TemporaryPointShadow(RenderTextureDescriptor descriptor)
        {
            var rt = RenderTexture.GetTemporaryPointShadow(descriptor);
            s_ShadowTemporaries.Add(rt);
            return rt;
        }

        static void ReleaseShadowTemporaries()
        {
            if (s_CameraDepth != null || s_DepthNormalsDrawn) UnbindCameraTextures();
            s_DepthNormalsDrawn = false;
            for (int i = 0; i < s_ShadowTemporaries.Count; i++) RenderTexture.ReleaseTemporary(s_ShadowTemporaries[i]);
            s_ShadowTemporaries.Clear();
            ClearLightShadows();
            s_ResolvedCasters.Clear();
            s_BuiltinCasterContext = null;
            s_CameraDepth = null;
            s_CameraDepthNormals = null;
            s_CameraResolvedDepth = null;
            s_CameraReflections = null;
            s_CameraMotionVectors = null;
            s_GBuffer0 = s_GBuffer1 = s_GBuffer2 = s_GBuffer3 = s_GBuffer4 = null;
            s_CameraDepthBuffer = 0;
            s_ScreenShadows = false;
            s_ScreenShadowMask = null;
        }
    }
}
