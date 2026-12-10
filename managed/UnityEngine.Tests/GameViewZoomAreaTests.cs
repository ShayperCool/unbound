using System;
using System.Reflection;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class GameViewZoomAreaTests
    {
        const BindingFlags InstanceNonPublic = BindingFlags.Instance | BindingFlags.NonPublic;
        const BindingFlags InstanceAny = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        [Theory]
        [InlineData(TestRelease.Measured)]
        [InlineData(TestRelease.Unmeasured)]
        public void GameViewReflectionProvidesZoomAreaAndUpdatesScaleAcrossReleases(string release)
        {
            using var pin = TestRelease.Pin(release);
            var assembly = typeof(EditorWindow).Assembly;
            var gameViewType = assembly.GetType("UnityEditor.GameView");
            Assert.NotNull(gameViewType);

            var window = EditorWindow.GetWindow(gameViewType);
            try
            {
                var defScaleField = gameViewType.GetField("m_defaultScale", InstanceNonPublic);
                Assert.NotNull(defScaleField);
                Assert.Equal(1f, (float)defScaleField.GetValue(window));

                var areaField = gameViewType.GetField("m_ZoomArea", InstanceNonPublic);
                Assert.NotNull(areaField);
                var areaObj = areaField.GetValue(window);
                Assert.NotNull(areaObj);

                var areaType = areaObj.GetType();
                var scaleField = areaType.GetField("m_Scale", InstanceNonPublic);
                Assert.NotNull(scaleField);
                Assert.Equal(Vector2.one, (Vector2)scaleField.GetValue(areaObj));

                var zoomAreaScaleProp = gameViewType.GetProperty("zoomAreaScale", InstanceAny);
                Assert.NotNull(zoomAreaScaleProp);
                Assert.Equal(Vector2.one, (Vector2)zoomAreaScaleProp.GetValue(window));

                // Mutate m_Scale via reflection (mirrors Editor play-mode zoom utilities) and verify reads stay consistent.
                var targetScale = new Vector2(0.1f, 0.1f);
                scaleField.SetValue(areaObj, targetScale);
                Assert.Equal(targetScale, (Vector2)scaleField.GetValue(areaObj));
                Assert.Equal(targetScale, (Vector2)areaType.GetProperty("scale", InstanceAny).GetValue(areaObj));
                Assert.Equal(targetScale, (Vector2)zoomAreaScaleProp.GetValue(window));
            }
            finally
            {
                window.Close();
            }
        }

        [Fact]
        public void GameViewZoomAreaMatchesUnity6000DefaultsAndTransformControls()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var gameView = ScriptableObject.CreateInstance<GameView>();
            try
            {
                var area = (ZoomableArea)typeof(GameView).GetField("m_ZoomArea", InstanceNonPublic).GetValue(gameView);
                Assert.NotNull(area);
                Assert.True(area.uniformScale);
                Assert.Equal(ZoomableArea.YDirection.Negative, area.upDirection);
                Assert.Equal(new Vector2(1f, 1f), area.scale);
                Assert.Equal(new Vector2(1f, 1f), gameView.zoomAreaScale);
                Assert.Equal(new Vector2(110f, 214.5f), area.translation);
                Assert.Equal(new Rect(0f, 21f, 320f, 529f), area.rect);
                Assert.Equal(new Rect(0f, 21f, 320f, 529f), area.drawRect);
                Assert.Equal(new Rect(-110f, -214.5f, 320f, 529f), area.shownArea);
                Assert.Equal(1f, area.hScaleMin);
                Assert.Equal(5f, area.hScaleMax);
                Assert.Equal(1f, area.vScaleMin);
                Assert.Equal(5f, area.vScaleMax);

                // Control: SetTransform updates scale, translation, and GameView.zoomAreaScale, then rect resize shifts translation.
                area.SetTransform(new Vector2(12f, -8f), new Vector2(2f, 3f));
                Assert.Equal(new Vector2(2f, 3f), area.scale);
                Assert.Equal(new Vector2(12f, -8f), area.translation);
                Assert.Equal(new Vector2(2f, 3f), gameView.zoomAreaScale);

                area.rect = new Rect(10f, 20f, 500f, 400f);
                Assert.Equal(new Rect(10f, 20f, 500f, 400f), area.rect);
                Assert.Equal(new Rect(10f, 20f, 500f, 400f), area.drawRect);
                Assert.Equal(-51f, area.shownArea.x, 3);
                Assert.Equal(72.5f / 3f, area.shownArea.y, 3);
                Assert.Equal(250f, area.shownArea.width, 3);
                Assert.Equal(400f / 3f, area.shownArea.height, 3);

                // Control: SetTransform clamps out-of-range zoom values to [hScaleMin, hScaleMax].
                area.SetTransform(new Vector2(5f, 6f), new Vector2(0.05f, 99f));
                Assert.Equal(new Vector2(1f, 5f), area.scale);

                // Control: SnapZoom clamps and updates zoomAreaScale symmetrically.
                var snapZoom = typeof(GameView).GetMethod("SnapZoom", InstanceNonPublic);
                Assert.NotNull(snapZoom);
                snapZoom.Invoke(gameView, new object[] { 2.5f });
                Assert.Equal(new Vector2(2.5f, 2.5f), gameView.zoomAreaScale);

                // Control: UpdateZoomAreaAndParent syncs rect from resized window position.
                gameView.position = new Rect(0f, 0f, 640f, 421f);
                var updateZoom = typeof(GameView).GetMethod("UpdateZoomAreaAndParent", InstanceNonPublic);
                Assert.NotNull(updateZoom);
                updateZoom.Invoke(gameView, null);
                Assert.Equal(new Rect(0f, 21f, 640f, 400f), area.rect);
            }
            finally
            {
                Object.DestroyImmediate(gameView);
            }
        }

        [Fact]
        public void ZoomableAreaConstructorsUpDirectionAndCloningControl()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            var standard = new ZoomableArea();
            Assert.Equal(new Vector2(1f, -1f), standard.scale);
            Assert.Equal(ZoomableArea.YDirection.Positive, standard.upDirection);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), standard.drawRect);
            Assert.Equal(new Rect(0f, 0f, 113f, 113f), standard.rect);
            Assert.Equal(new Rect(0f, -100f, 100f, 100f), standard.shownArea);

            var minimal = new ZoomableArea(true, false);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), minimal.rect);
            Assert.Equal(0f, minimal.vSliderWidth);
            Assert.Equal(0f, minimal.hSliderHeight);

            // Control: switching upDirection flips m_Scale.y sign and shownArea orientation.
            minimal.upDirection = ZoomableArea.YDirection.Negative;
            Assert.Equal(new Vector2(1f, 1f), minimal.scale);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), minimal.shownArea);

            // Control: cloning GameView yields an independent m_ZoomArea instance.
            var original = ScriptableObject.CreateInstance<GameView>();
            GameView clone = null;
            try
            {
                var field = typeof(GameView).GetField("m_ZoomArea", InstanceNonPublic);
                var origArea = (ZoomableArea)field.GetValue(original);
                origArea.m_Scale = new Vector2(1.75f, 1.75f);

                clone = Object.Instantiate(original);
                var cloneArea = (ZoomableArea)field.GetValue(clone);
                Assert.NotNull(cloneArea);
                Assert.NotSame(origArea, cloneArea);
                Assert.Equal(new Vector2(1.75f, 1.75f), cloneArea.scale);

                cloneArea.m_Scale = new Vector2(0.25f, 0.25f);
                Assert.Equal(new Vector2(1.75f, 1.75f), origArea.scale);
                Assert.Equal(new Vector2(0.25f, 0.25f), cloneArea.scale);
            }
            finally
            {
                if (clone != null) Object.DestroyImmediate(clone);
                Object.DestroyImmediate(original);
            }
        }
    }
}
