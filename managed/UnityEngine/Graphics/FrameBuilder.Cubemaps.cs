using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Rendering;

namespace Unbound.Runtime
{
    // Cubemap renders (Camera.RenderToCubemap, realtime reflection probes): the camera renders each
    // face from its position with a 90 degree view along the world's axes, into the face of a cube
    // render texture (the faces laid out as the point lights' shadow cubes are).
    internal static partial class FrameBuilder
    {
        /// <summary>The view of a cube face from a point (the faces' axes and handedness as the
        /// point light shadow cubes have them).</summary>
        internal static Matrix4x4 CubeFaceView(int face, Vector3 p)
        {
            var (f, up) = s_CubeFaces[face];
            var side = Vector3.Cross(f, up).normalized;
            var u = Vector3.Cross(side, f);
            return new Matrix4x4(
                new Vector4(side.x, u.x, -f.x, 0f),
                new Vector4(side.y, u.y, -f.y, 0f),
                new Vector4(side.z, u.z, -f.z, 0f),
                new Vector4(-Vector3.Dot(side, p), -Vector3.Dot(u, p), Vector3.Dot(f, p), 1f));
        }

        static readonly List<Camera> s_CubeCamera = new List<Camera>(1);

        /// <summary>Renders the camera's view of the faces in <paramref name="faceMask"/> into a
        /// cube render texture, from <paramref name="position"/>, with its clearing, culling mask
        /// and clip planes; its own matrices, target and viewport are left as they were.</summary>
        internal static void RenderCubeFaces(Camera camera, Vector3 position, RenderTexture cube, int faceMask)
        {
            int size = Math.Max(1, cube.width);
            var descriptor = new RenderTextureDescriptor(size, size, cube.graphicsFormat, 24);
            var face = RenderTexture.GetTemporary(descriptor);
            var state = camera.SaveRenderState();
            var stream = GfxStream.Current;
            var previousCamera = Camera.current;
            var active = RenderTexture.ActiveTarget;
            bool inverted = GL.invertCulling;
            bool srp = GraphicsSettings.currentRenderPipeline != null;
            List<Camera> single = null;
            bool borrowed = false;
            if (srp)
            {
                if (s_CubeCamera.Count == 0)
                {
                    single = s_CubeCamera;
                    borrowed = true;
                }
                else single = new List<Camera>(1);
                single.Add(camera);
            }
            Halos.CubeFaces++;
            try
            {
                camera.targetTexture = face;
                camera.rect = new Rect(0f, 0f, 1f, 1f);
                camera.ApplyCubeFaceProjection(Matrix4x4.PerspectiveDoublePrecision(90f, 1f, camera.nearClipPlane, camera.farClipPlane));
                // Cube-face winding inversion is applied per cube-face camera command (via
                // Camera.m_CubeFaceCamera) rather than flipping global GL.invertCulling, so
                // shadow-map passes and nested RenderCubeFaces calls keep their own handedness.
                GL.invertCulling = false;
                for (int i = 0; i < 6; i++)
                {
                    if ((faceMask & (1 << i)) == 0) continue;
                    camera.worldToCameraMatrix = CubeFaceView(i, position);
                    if (srp)
                    {
                        if (!RenderPipelineManager.Render(single))
                        {
                            EmitLightingGlobals();
                            RenderCamera(camera);
                        }
                    }
                    else RenderCamera(camera);
                    Graphics.CopyElement(face, 0, 0, cube, i, 0);
                }
            }
            finally
            {
                if (borrowed) s_CubeCamera.Clear();
                Halos.CubeFaces--;
                GL.invertCulling = inverted;
                GfxStream.Restore(stream);
                RenderTexture.SetActiveQuietly(active);
                camera.RestoreRenderState(state);
                Camera.Internal_SetCurrent(previousCamera);
                RenderTexture.ReleaseTemporary(face);
            }
        }
    }
}

namespace UnityEngine
{
    using Unbound.Runtime;

    public sealed partial class Camera
    {
        /// <summary>True while this camera is rendering cubemap faces with <see cref="FrameBuilder.CubeFaceView"/>
        /// (whose mirrored handedness requires inverted face culling on the cube-face camera commands only).</summary>
        internal bool m_CubeFaceCamera;

        internal static uint CubeFaceInvertFlag(Camera camera, in Matrix4x4 view) =>
            camera != null && camera.m_CubeFaceCamera && view == camera.worldToCameraMatrix
                ? GfxStream.CameraInvertCulling
                : 0u;

        internal readonly struct SavedRenderState
        {
            internal readonly RenderTexture Target;
            internal readonly RenderBuffer[] Buffers;
            internal readonly RenderBuffer Depth;
            internal readonly Rect Rect;
            internal readonly bool View;
            internal readonly Matrix4x4 ViewMatrix;
            internal readonly bool Projection;
            internal readonly Matrix4x4 ProjectionMatrix;
            internal readonly Matrix4x4? CullingMatrix;
            internal readonly bool Orthographic;
            internal readonly float FieldOfView;
            internal readonly bool CubeFaceCamera;

            internal SavedRenderState(RenderTexture target, RenderBuffer[] buffers, RenderBuffer depth, Rect rect,
                bool view, Matrix4x4 viewMatrix, bool projection, Matrix4x4 projectionMatrix,
                Matrix4x4? cullingMatrix, bool orthographic, float fieldOfView, bool cubeFaceCamera)
            {
                Target = target;
                Buffers = buffers;
                Depth = depth;
                Rect = rect;
                View = view;
                ViewMatrix = viewMatrix;
                Projection = projection;
                ProjectionMatrix = projectionMatrix;
                CullingMatrix = cullingMatrix;
                Orthographic = orthographic;
                FieldOfView = fieldOfView;
                CubeFaceCamera = cubeFaceCamera;
            }
        }

        internal SavedRenderState SaveRenderState() =>
            new SavedRenderState(m_TargetTexture, m_TargetColorBuffers, m_TargetDepthBuffer, m_NormalizedViewPortRect,
                m_HasCustomWorldToCamera, m_CustomWorldToCamera, m_HasCustomProjection, m_CustomProjection,
                m_CullingMatrix, m_Orthographic, m_FieldOfView, m_CubeFaceCamera);

        internal void ApplyCubeFaceProjection(Matrix4x4 projection)
        {
            m_HasCustomProjection = true;
            m_CustomProjection = projection;
            m_CullingMatrix = null;
            m_Orthographic = false;
            m_FieldOfView = 90f;
            m_CubeFaceCamera = true;
        }

        internal void RestoreRenderState(in SavedRenderState s)
        {
            (m_TargetTexture, m_TargetColorBuffers, m_TargetDepthBuffer, m_NormalizedViewPortRect) = (s.Target, s.Buffers, s.Depth, s.Rect);
            (m_HasCustomWorldToCamera, m_CustomWorldToCamera, m_HasCustomProjection, m_CustomProjection) = (s.View, s.ViewMatrix, s.Projection, s.ProjectionMatrix);
            m_CullingMatrix = s.CullingMatrix;
            m_Orthographic = s.Orthographic;
            m_FieldOfView = s.FieldOfView;
            m_CubeFaceCamera = s.CubeFaceCamera;
        }

        public bool RenderToCubemap(Cubemap cubemap) => RenderToCubemap(cubemap, 63);

        /// <summary>Renders the faces in the mask from the camera's position (its rotation does not
        /// matter) into a cubemap's pixels (measured: tests/projects/builtinfx cubemap_texture_*).</summary>
        public bool RenderToCubemap(Cubemap cubemap, int faceMask)
        {
            if (cubemap == null) return false;
            var cube = RenderTexture.GetTemporary(new RenderTextureDescriptor(cubemap.width, cubemap.width, RenderTextureFormat.ARGB32, 24)
            {
                dimension = TextureDimension.Cube,
                // The faces are stored sRGB-encoded in a linear project, whatever the cubemap's own
                // color space (measured: tests/projects/builtinfx cubemap_texture_*).
                sRGB = QualitySettings.activeColorSpace == ColorSpace.Linear,
            });
            var face = RenderTexture.GetTemporary(cube.descriptor.width, cube.descriptor.height, 0, RenderTextureFormat.ARGB32,
                cube.sRGB ? RenderTextureReadWrite.sRGB : RenderTextureReadWrite.Linear);
            var stream = GfxStream.Current;
            var active = RenderTexture.ActiveTarget;
            try
            {
                if (GraphicsSettings.currentRenderPipeline == null) FrameBuilder.EmitLightingGlobals();
                FrameBuilder.RenderCubeFaces(this, transform.position, cube, faceMask);
                var read = new Texture2D(cubemap.width, cubemap.width, TextureFormat.RGBA32, false, !cube.sRGB);
                for (int i = 0; i < 6; i++)
                {
                    if ((faceMask & (1 << i)) == 0) continue;
                    Graphics.CopyElement(cube, i, 0, face, 0, 0);
                    RenderTexture.active = face;
                    read.ReadPixels(new Rect(0, 0, cubemap.width, cubemap.width), 0, 0);
                    cubemap.SetPixels(read.ColorsOfLevelZero(), (CubemapFace)i);
                }
                Object.DestroyImmediate(read);
                cubemap.Apply();
            }
            finally
            {
                GfxStream.Restore(stream);
                RenderTexture.SetActiveQuietly(active);
                RenderTexture.ReleaseTemporary(face);
                RenderTexture.ReleaseTemporary(cube);
            }
            return true;
        }

        public bool RenderToCubemap(RenderTexture cubemap) => RenderToCubemap(cubemap, 63);

        /// <summary>Renders the faces in the mask into a cube render texture; false for any other
        /// texture (measured: a 2D one).</summary>
        public bool RenderToCubemap(RenderTexture cubemap, int faceMask)
        {
            if (cubemap == null || cubemap.dimension != TextureDimension.Cube) return false;
            cubemap.Create();
            if (GraphicsSettings.currentRenderPipeline == null) FrameBuilder.EmitLightingGlobals();
            FrameBuilder.RenderCubeFaces(this, transform.position, cubemap, faceMask);
            return true;
        }

        /// <summary>A 360 capture's eye: the Editor has no stereo, so both eyes render the mono
        /// view.</summary>
        public bool RenderToCubemap(RenderTexture cubemap, int faceMask, MonoOrStereoscopicEye stereoEye) => RenderToCubemap(cubemap, faceMask);
    }
}
