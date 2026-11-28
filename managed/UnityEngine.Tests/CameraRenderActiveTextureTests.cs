using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine.Rendering;
using UnityEngine.UIElements;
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

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly ILogHandler m_Inner;
            internal readonly List<string> Messages = new List<string>();
            internal CapturingLogHandler(ILogHandler inner) => m_Inner = inner;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                Messages.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
                m_Inner.LogFormat(logType, context, format, args);
            }
            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
        }

        sealed class ProbeImmediateElement : ImmediateModeElement
        {
            readonly Action m_Action;
            internal ProbeImmediateElement(Action action)
            {
                m_Action = action;
                style.width = 16;
                style.height = 16;
            }
            protected override void ImmediateRepaint() => m_Action();
        }

        [Fact]
        public void SetupCurrentWithRetiredSecondaryColorBufferNeverBindsScreen()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            var saved = GfxStream.Current;
            var previous = Camera.current;
            var active = RenderTexture.ActiveTarget;
            var projection = Immediate.Projection;
            var view = Immediate.ModelView;
            var originalLogger = Debug.unityLogger.logHandler;
            var capture = new CapturingLogHandler(originalLogger);
            var camera = new GameObject("Retired secondary MRT camera").AddComponent<Camera>();
            var first = new RenderTexture(8, 8, 0);
            var second = new RenderTexture(8, 8, 0);
            var depth = new RenderTexture(8, 8, 24, RenderTextureFormat.Depth);
            try
            {
                camera.SetTargetBuffers(new[] { first.colorBuffer, second.colorBuffer }, depth.depthBuffer);
                Object.DestroyImmediate(second);
                second = null;
                Debug.unityLogger.logHandler = capture;

                Camera.SetupCurrent(camera);
                Assert.Same(first, RenderTexture.active);
                Assert.Null(GfxStream.Current.Colors);
                Assert.Equal(first.EnsureCreated(), GfxStream.Current.Color);
                Assert.Equal(depth.EnsureCreated(), GfxStream.Current.Depth);

                var handles = camera.TargetBufferHandles();
                Assert.True(handles.HasValue);
                Assert.Equal(new[] { first.EnsureCreated() }, handles.Value.Colors);
                Assert.Equal(depth.EnsureCreated(), handles.Value.Depth);
                Assert.Contains(capture.Messages, m => m.Contains("SetTargetBuffers"));
            }
            finally
            {
                Debug.unityLogger.logHandler = originalLogger;
                Camera.Internal_SetCurrent(previous);
                RenderTexture.SetActiveQuietly(active);
                Immediate.Projection = projection;
                Immediate.ModelView = view;
                GfxStream.Restore(saved);
                Object.DestroyImmediate(camera.gameObject);
                Object.DestroyImmediate(first);
                if (second != null) Object.DestroyImmediate(second);
                Object.DestroyImmediate(depth);
            }
        }

        [Fact]
        public void OffscreenPanelGenerateVisualContentSeesCallerStateAndRestoresMrtDepthViewport()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            if (Shader.Find("Hidden/Internal-UIRDefault") == null)
                Shader.Register(Shader.Create("Hidden/Internal-UIRDefault", 2000));
            var saved = GfxStream.Current;
            var previous = Camera.current;
            var active = RenderTexture.ActiveTarget;
            var projection = Immediate.Projection;
            var view = Immediate.ModelView;

            var camera = new GameObject("Panel caller camera").AddComponent<Camera>();
            camera.enabled = false;
            camera.transform.position = new Vector3(1f, 2f, -5f);
            var mrt0 = new RenderTexture(32, 32, 0);
            var mrt1 = new RenderTexture(32, 32, 0);
            var depth = new RenderTexture(32, 32, 24, RenderTextureFormat.Depth);
            var panelTarget = new RenderTexture(64, 64, 16);
            var settings = ScriptableObject.CreateInstance<PanelSettings>();
            settings.targetTexture = panelTarget;
            var document = new GameObject("Offscreen panel doc").AddComponent<UIDocument>();
            document.panelSettings = settings;
            try
            {
                Camera gvcCamera = null;
                RenderTexture gvcActive = null;
                ulong[] gvcColors = null;
                ulong gvcDepth = 0;
                Rect gvcViewport = default;
                bool gvcRan = false;
                bool immRan = false;
                Camera immCamera = camera;
                RenderTexture immActive = null;
                bool destroyOnImmediate = false;

                var gvcElement = new VisualElement();
                gvcElement.style.width = 16;
                gvcElement.style.height = 16;
                gvcElement.generateVisualContent += _ =>
                {
                    gvcRan = true;
                    gvcCamera = Camera.current;
                    gvcActive = RenderTexture.active;
                    gvcColors = GfxStream.Current.Colors;
                    gvcDepth = GfxStream.Current.Depth;
                    gvcViewport = GfxStream.Current.Viewport;
                };
                document.rootVisualElement.Add(gvcElement);
                document.rootVisualElement.Add(new ProbeImmediateElement(() =>
                {
                    immRan = true;
                    immCamera = Camera.current;
                    immActive = RenderTexture.active;
                    if (destroyOnImmediate) Object.DestroyImmediate(camera.gameObject);
                }));

                var panel = Assert.IsAssignableFrom<BaseRuntimePanel>(document.rootVisualElement.panel);
                panel.ValidateLayout();

                var customViewport = new Rect(3f, 5f, 17f, 19f);
                Camera.SetupCurrent(camera);
                Graphics.SetRenderTarget(new[] { mrt0.colorBuffer, mrt1.colorBuffer }, depth.depthBuffer);
                GL.Viewport(customViewport);
                GL.modelview = Matrix4x4.Translate(new Vector3(10f, 20f, 30f));

                panel.Render();

                Assert.True(gvcRan);
                Assert.Same(camera, gvcCamera);
                Assert.Same(mrt0, gvcActive);
                Assert.Equal(new[] { mrt0.EnsureCreated(), mrt1.EnsureCreated() }, gvcColors);
                Assert.Equal(depth.EnsureCreated(), gvcDepth);
                Assert.Equal(customViewport, gvcViewport);

                Assert.True(immRan);
                Assert.Null(immCamera);
                Assert.Same(panelTarget, immActive);

                Assert.Same(camera, Camera.current);
                Assert.Equal(camera.worldToCameraMatrix, GL.modelview);
                Assert.Same(mrt0, RenderTexture.active);
                Assert.Equal(new[] { mrt0.EnsureCreated(), mrt1.EnsureCreated() }, GfxStream.Current.Colors);
                Assert.Equal(depth.EnsureCreated(), GfxStream.Current.Depth);
                Assert.Equal(customViewport, GfxStream.Current.Viewport);

                // Also verify destroyed camera during ImmediateRepaint restores null camera + full MRT/depth/viewport.
                destroyOnImmediate = true;
                immRan = false;
                panel.Render();
                Assert.True(immRan);
                Assert.True(ReferenceEquals(Camera.current, null));
                Assert.Same(mrt0, RenderTexture.active);
                Assert.Equal(new[] { mrt0.EnsureCreated(), mrt1.EnsureCreated() }, GfxStream.Current.Colors);
                Assert.Equal(depth.EnsureCreated(), GfxStream.Current.Depth);
                Assert.Equal(customViewport, GfxStream.Current.Viewport);
            }
            finally
            {
                Camera.Internal_SetCurrent(previous);
                RenderTexture.SetActiveQuietly(active);
                Immediate.Projection = projection;
                Immediate.ModelView = view;
                GfxStream.Restore(saved);
                if (camera != null) Object.DestroyImmediate(camera.gameObject);
                Object.DestroyImmediate(document.gameObject);
                Object.DestroyImmediate(settings);
                Object.DestroyImmediate(panelTarget);
                Object.DestroyImmediate(mrt0);
                Object.DestroyImmediate(mrt1);
                Object.DestroyImmediate(depth);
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
