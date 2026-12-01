using System;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class SceneViewAndSpriteAssetDefaultsTests
    {
        [Fact]
        public void SceneViewCreationDefaultsCameraModeAndControlsMatchUnity()
        {
            var view = ScriptableObject.CreateInstance<SceneView>();
            try
            {
#pragma warning disable CS0618
                Assert.Equal(true, typeof(SceneView).GetField("m_SceneLighting").GetValue(view));
                Assert.Equal(DrawCameraMode.Textured, view.renderMode);
#pragma warning restore CS0618
                Assert.True(view.sceneLighting);
                Assert.True(view.drawGizmos);
                Assert.True(view.showGrid);
                Assert.Equal(10f, view.size);
                Assert.Equal(20f, view.cameraDistance, 4);
                Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), view.rotation);

                var mode = view.cameraMode;
                Assert.Equal(DrawCameraMode.Textured, mode.drawMode);
                Assert.Equal("Shaded", mode.name);
                Assert.Equal("Shading Mode", mode.section);

                Assert.NotNull(view.sceneViewState);
                Assert.True(view.sceneViewState.fxEnabled);
                Assert.True(view.sceneViewState.showFog);
                Assert.True(view.sceneViewState.showSkybox);
                Assert.False(view.sceneViewState.alwaysRefresh);

                var viewport = view.cameraViewport;
                Assert.Equal(0f, viewport.x);
                Assert.Equal(0f, viewport.y);
                Assert.True(float.IsNaN(viewport.width));
                Assert.True(float.IsNaN(viewport.height));

                // Divergent controls: 2D mode forces identity rotation (and ignores rotation writes);
                // size 0/NaN clamps to float.Epsilon; orthographic doubles size; custom cameraMode validation.
                view.in2DMode = true;
                Assert.Equal(Quaternion.identity, view.rotation);
                view.rotation = Quaternion.Euler(10f, 20f, 30f);
                view.in2DMode = false;
                Assert.Equal(Quaternion.LookRotation(new Vector3(-1f, -0.7f, -1f)), view.rotation);

                view.size = 0f;
                Assert.Equal(float.Epsilon, view.size);
                view.size = float.NaN;
                Assert.Equal(float.Epsilon, view.size);

                view.orthographic = true;
                view.size = 7f;
                Assert.Equal(14f, view.cameraDistance);

                bool lightingEvent = false;
                bool gizmoEvent = false;
                bool gridEvent = false;
                view.sceneLightingChanged += v => lightingEvent = !v;
                view.drawGizmosChanged += v => gizmoEvent = !v;
                view.gridVisibilityChanged += v => gridEvent = !v;
                view.sceneLighting = false;
                view.drawGizmos = false;
                view.showGrid = false;
                Assert.True(lightingEvent);
                Assert.True(gizmoEvent);
                Assert.True(gridEvent);

                var custom = SceneView.AddCameraMode("TestCustomMode", "TestSection");
                try
                {
                    SceneView.CameraMode observed = default;
                    view.onCameraModeChanged += m => observed = m;
                    view.cameraMode = custom;
                    Assert.Equal(custom, view.cameraMode);
                    Assert.Equal(custom, observed);
                    Assert.Throws<ArgumentException>(() => view.cameraMode = new SceneView.CameraMode(DrawCameraMode.UserDefined, "Unregistered", "None"));
                }
                finally
                {
                    SceneView.ClearUserDefinedCameraModes();
                }
            }
            finally
            {
                Object.DestroyImmediate(view);
            }
        }

        [Fact]
        public void GameViewLowResolutionDefaultsAndMutationMatchUnity()
        {
            var game = ScriptableObject.CreateInstance<GameView>();
            try
            {
                Assert.True(game.forceLowResolutionAspectRatios);
                Assert.True(game.lowResolutionForAspectRatios);
                game.lowResolutionForAspectRatios = false;
                Assert.False(game.lowResolutionForAspectRatios);
                Assert.True(game.forceLowResolutionAspectRatios);
            }
            finally
            {
                Object.DestroyImmediate(game);
            }
        }
    }
}
