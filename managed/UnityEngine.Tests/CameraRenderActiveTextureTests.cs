using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>Camera.Render leaves the render texture that was active before it active again, as
    /// the Unity 6000.0.71f1 Editor does (tests/projects/camerarender2d *.activeAfter).</summary>
    public sealed class CameraRenderActiveTextureTests
    {
        /// <summary>A pipeline that makes each camera's target the active texture, as a pass that
        /// sets its render target does.</summary>
        sealed class TargetPipelineAsset : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => new TargetPipeline();
        }

        sealed class TargetPipeline : RenderPipeline
        {
            internal static int Renders;

            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }

            protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
            {
                foreach (var camera in cameras) RenderTexture.active = camera.targetTexture;
                Renders++;
            }
        }

        [Fact]
        public void RestoringASelectedCameraDropsItsDestroyedReference()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var previous = Camera.current;
            var selected = new GameObject("Selected during repaint");
            try
            {
                var camera = selected.AddComponent<Camera>();
                camera.enabled = false;
                Camera.Internal_SetCurrent(camera);
                var saved = Camera.current;
                Assert.Same(camera, saved);
                Camera.Internal_SetCurrent(null);
                Object.DestroyImmediate(selected);
                Camera.Internal_SetCurrent(saved);
                Assert.Null(Camera.current);
            }
            finally
            {
                Camera.Internal_SetCurrent(previous);
                if (selected != null) Object.DestroyImmediate(selected);
            }
        }

        [Fact]
        public void SetupCurrentReusesUnchangedColorAttachmentsAndPreservesSavedBindings()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            var saved = GfxStream.Current;
            var previous = Camera.current;
            var active = RenderTexture.ActiveTarget;
            var projection = Immediate.Projection;
            var view = Immediate.ModelView;
            var camera = new GameObject("Buffer selection camera").AddComponent<Camera>();
            var first = new RenderTexture(8, 8, 16);
            var second = new RenderTexture(8, 8, 0);
            var replacement = new RenderTexture(8, 8, 0);
            try
            {
                camera.SetTargetBuffers(new[] { first.colorBuffer, second.colorBuffer }, first.depthBuffer);
                Camera.SetupCurrent(camera);
                var firstBinding = GfxStream.Current.Colors;
                Assert.Equal(second.EnsureCreated(), firstBinding[1]);
                Camera.SetupCurrent(camera);
                Assert.Same(firstBinding, GfxStream.Current.Colors);
                camera.SetTargetBuffers(new[] { first.colorBuffer, replacement.colorBuffer }, first.depthBuffer);
                Camera.SetupCurrent(camera);
                Assert.Equal(replacement.EnsureCreated(), GfxStream.Current.Colors[1]);
                Assert.Equal(second.EnsureCreated(), firstBinding[1]);
            }
            finally
            {
                Camera.Internal_SetCurrent(previous);
                RenderTexture.SetActiveQuietly(active);
                Immediate.Projection = projection;
                Immediate.ModelView = view;
                GfxStream.Restore(saved);
                UnityEngine.Object.DestroyImmediate(camera.gameObject);
                UnityEngine.Object.DestroyImmediate(first);
                UnityEngine.Object.DestroyImmediate(second);
                UnityEngine.Object.DestroyImmediate(replacement);
            }
        }

        [Fact]
        public void APipelineThatSetsTheTargetLeavesTheTextureActiveBefore()
        {
            var camera = new GameObject("Camera").AddComponent<Camera>();
            var target = new RenderTexture(4, 4, 0) { name = "Target" };
            var other = new RenderTexture(4, 4, 0) { name = "Other" };
            var previous = RenderTexture.active;
            var pipeline = GraphicsSettings.defaultRenderPipeline;
            var asset = ScriptableObject.CreateInstance<TargetPipelineAsset>();
            try
            {
                GraphicsSettings.defaultRenderPipeline = asset;
                camera.enabled = false;
                camera.targetTexture = target;
                RenderTexture.active = other;
                int renders = TargetPipeline.Renders;
                camera.Render();
                Assert.Equal(renders + 1, TargetPipeline.Renders);
                Assert.Same(other, RenderTexture.active);
                RenderTexture.active = null;
                camera.Render();
                Assert.Null(RenderTexture.active);
            }
            finally
            {
                GraphicsSettings.defaultRenderPipeline = pipeline;
                RenderTexture.active = previous;
                camera.targetTexture = null;
                Object.DestroyImmediate(camera.gameObject);
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(other);
                Object.DestroyImmediate(asset);
            }
        }

        /// <summary>The built-in path (which restores the texture itself): a regression guard.</summary>
        [Fact]
        public void TheTextureActiveBeforeIsActiveAfter()
        {
            var camera = new GameObject("Camera").AddComponent<Camera>();
            var target = new RenderTexture(4, 4, 0) { name = "Target" };
            var other = new RenderTexture(4, 4, 0) { name = "Other" };
            var previous = RenderTexture.active;
            try
            {
                camera.enabled = false;
                camera.targetTexture = target;
                RenderTexture.active = other;
                camera.Render();
                Assert.Same(other, RenderTexture.active);
                RenderTexture.active = null;
                camera.Render();
                Assert.Null(RenderTexture.active);
            }
            finally
            {
                RenderTexture.active = previous;
                camera.targetTexture = null;
                Object.DestroyImmediate(camera.gameObject);
                Object.DestroyImmediate(target);
                Object.DestroyImmediate(other);
            }
        }
    }
}
