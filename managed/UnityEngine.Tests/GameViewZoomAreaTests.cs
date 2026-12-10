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
        [InlineData(TestRelease.Measured, 1f)]
        [InlineData(TestRelease.Unmeasured, -1f)]
        public void GameViewReflectionProvidesZoomAreaAndUpdatesScaleAcrossReleases(string release, float expectedDefaultScale)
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
                Assert.Equal(expectedDefaultScale, (float)defScaleField.GetValue(window));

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

                // Control: SnapZoom keeps viewport centered and snaps near-integer zoom levels (matches Unity 6000.0.71f1).
                var snapZoom = typeof(GameView).GetMethod("SnapZoom", InstanceNonPublic);
                Assert.NotNull(snapZoom);
                snapZoom.Invoke(gameView, new object[] { 2.5f });
                Assert.Equal(new Vector2(2.5f, 2.5f), gameView.zoomAreaScale);
                Assert.Equal(35f, area.translation.x, 2);
                Assert.Equal(139.5f, area.translation.y, 2);

                snapZoom.Invoke(gameView, new object[] { 2.02f });
                Assert.Equal(new Vector2(2f, 2f), gameView.zoomAreaScale);
                Assert.Equal(60f, area.translation.x, 2);
                Assert.Equal(164.5f, area.translation.y, 2);

                // Control: SnapZoom ignores NaN/Infinity without poisoning m_Scale.
                snapZoom.Invoke(gameView, new object[] { float.NaN });
                snapZoom.Invoke(gameView, new object[] { float.PositiveInfinity });
                Assert.Equal(new Vector2(2f, 2f), gameView.zoomAreaScale);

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

                // Control: SetTransform clamps out-of-range and NaN zoom values to [hScaleMin, hScaleMax].
                area.SetTransform(new Vector2(5f, 6f), new Vector2(0.05f, 99f));
                Assert.Equal(new Vector2(1f, 5f), area.scale);
                area.SetTransform(new Vector2(float.NaN, float.PositiveInfinity), new Vector2(float.NaN, float.NegativeInfinity));
                Assert.Equal(new Vector2(1f, 1f), area.scale);
                Assert.Equal(Vector2.zero, area.translation);

                // Control: OnEnable re-entry after resizing position and toggling toolbar reconfigures m_ZoomArea.
                gameView.position = new Rect(0f, 0f, 640f, 421f);
                gameView.OnEnable();
                Assert.Equal(new Rect(0f, 21f, 640f, 400f), area.rect);

                typeof(GameView).GetProperty("showToolbar", InstanceNonPublic).SetValue(gameView, false);
                gameView.OnEnable();
                Assert.Equal(new Rect(0f, 0f, 640f, 421f), area.rect);

                // Control: tiny window height below toolbar height clamps non-negative rect and non-inverted ranges.
                typeof(GameView).GetProperty("showToolbar", InstanceNonPublic).SetValue(gameView, true);
                gameView.position = Rect.zero;
                var updateZoom = typeof(GameView).GetMethod("UpdateZoomAreaAndParent", InstanceNonPublic);
                Assert.NotNull(updateZoom);
                updateZoom.Invoke(gameView, null);
                Assert.Equal(new Rect(0f, 21f, 0f, 0f), area.rect);
                Assert.True(area.vBaseRangeMin <= area.vBaseRangeMax);
                Assert.True(area.hBaseRangeMin <= area.hBaseRangeMax);

                // Control: zoomAreaScale is side-effect-free when m_ZoomArea is null.
                var areaField = typeof(GameView).GetField("m_ZoomArea", InstanceNonPublic);
                areaField.SetValue(gameView, null);
                Assert.Equal(Vector2.zero, gameView.zoomAreaScale);
                Assert.Null(areaField.GetValue(gameView));
            }
            finally
            {
                Object.DestroyImmediate(gameView);
            }
        }

        [Fact]
        public void ZoomableAreaConstructorsSlidersMarginsRangesAndCloningControls()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);

            // Standard ctor reserves 13px sliders in rect.
            var standard = new ZoomableArea();
            Assert.Equal(new Vector2(1f, -1f), standard.scale);
            Assert.Equal(ZoomableArea.YDirection.Positive, standard.upDirection);
            Assert.Equal(13f, standard.vSliderWidth);
            Assert.Equal(13f, standard.hSliderHeight);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), standard.drawRect);
            Assert.Equal(new Rect(0f, 0f, 113f, 113f), standard.rect);
            Assert.Equal(new Rect(0f, -100f, 100f, 100f), standard.shownArea);

            // Control: toggling hSlider/vSlider adjusts drawRect while keeping outer rect fixed.
            standard.hSlider = false;
            Assert.Equal(0f, standard.hSliderHeight);
            Assert.Equal(new Rect(0f, 0f, 113f, 113f), standard.rect);
            Assert.Equal(new Rect(0f, 0f, 100f, 113f), standard.drawRect);
            standard.vSlider = false;
            Assert.Equal(0f, standard.vSliderWidth);
            Assert.Equal(new Rect(0f, 0f, 113f, 113f), standard.drawRect);

            // Control: 1-arg minimalGUI=true constructor keeps sliderWidth=13 while collapsing visual rect slider padding.
            var minimalOneArg = new ZoomableArea(true);
            Assert.Equal(13f, minimalOneArg.vSliderWidth);
            Assert.Equal(13f, minimalOneArg.hSliderHeight);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), minimalOneArg.rect);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), minimalOneArg.drawRect);

            // Control: margins on YDirection.Positive match Unity 6000.0.71f1 exact values.
            var posMargin = new ZoomableArea(true, false);
            posMargin.rect = new Rect(0f, 0f, 200f, 100f);
            posMargin.leftmargin = 10f;
            posMargin.rightmargin = 20f;
            posMargin.topmargin = 30f;
            posMargin.bottommargin = 40f;
            Assert.Equal(new Rect(-40f, -70f, 170f, 30f), posMargin.shownAreaInsideMargins);
            posMargin.shownAreaInsideMargins = new Rect(1f, 2f, 10f, 20f);
            Assert.Equal(new Vector2(17f, -1.5f), posMargin.scale);
            Assert.Equal(new Vector2(-7f, 73f), posMargin.translation);
            Assert.Equal(1f, posMargin.shownAreaInsideMargins.x, 3);
            Assert.Equal(2f, posMargin.shownAreaInsideMargins.y, 3);
            Assert.Equal(10f, posMargin.shownAreaInsideMargins.width, 3);
            Assert.Equal(20f, posMargin.shownAreaInsideMargins.height, 3);

            // Control: zero/negative sizes clamp to m_MinWidth / DefaultMinHeight (0.05) rather than flipping scale sign.
            var clampTest = new ZoomableArea(true, false);
            clampTest.shownArea = new Rect(0f, 0f, -5f, -2f);
            Assert.Equal(new Vector2(2000f, -2000f), clampTest.scale);
            Assert.Equal(0.05f, clampTest.shownArea.width, 4);
            Assert.Equal(0.05f, clampTest.shownArea.height, 4);
            clampTest.shownAreaInsideMargins = new Rect(0f, 0f, 0f, 0f);
            Assert.Equal(new Vector2(2000f, -2000f), clampTest.scale);

            // Control: NaN on scale limits does not poison bounds.
            clampTest.hScaleMin = float.NaN;
            clampTest.hScaleMax = float.NaN;
            clampTest.vScaleMin = float.NaN;
            clampTest.vScaleMax = float.NaN;
            Assert.False(float.IsNaN(clampTest.hScaleMin));
            Assert.False(float.IsNaN(clampTest.hScaleMax));
            Assert.False(float.IsNaN(clampTest.vScaleMin));
            Assert.False(float.IsNaN(clampTest.vScaleMax));

            // Control: switching upDirection flips m_Scale.y sign and shownArea orientation.
            var minimal = new ZoomableArea(true, false);
            minimal.upDirection = ZoomableArea.YDirection.Negative;
            Assert.Equal(new Vector2(1f, 1f), minimal.scale);
            Assert.Equal(new Rect(0f, 0f, 100f, 100f), minimal.shownArea);

            // Control: scaleWithWindow preserves shownAreaInsideMargins across rect resize.
            minimal.scaleWithWindow = true;
            minimal.shownAreaInsideMargins = new Rect(10f, 20f, 50f, 25f);
            minimal.rect = new Rect(0f, 0f, 200f, 100f);
            Assert.Equal(10f, minimal.shownAreaInsideMargins.x, 3);
            Assert.Equal(20f, minimal.shownAreaInsideMargins.y, 3);
            Assert.Equal(50f, minimal.shownAreaInsideMargins.width, 3);
            Assert.Equal(25f, minimal.shownAreaInsideMargins.height, 3);

            // Control: hRangeMin/Max clamping adjusts horizontal axis without drifting vertical axis,
            // and ±Infinity resets base bounds to 0/1.
            var ranged = new ZoomableArea(true, false);
            ranged.upDirection = ZoomableArea.YDirection.Negative;
            ranged.hRangeMin = 0f;
            ranged.hRangeMax = 50f;
            ranged.SetTransform(new Vector2(100f, -33f), new Vector2(2f, 3f));
            Assert.Equal(-33f, ranged.translation.y, 4);
            Assert.Equal(3f, ranged.scale.y, 4);
            Assert.True(ranged.shownAreaInsideMargins.xMin >= -1e-3f);
            Assert.True(ranged.shownAreaInsideMargins.xMax <= 50f + 1e-3f);
            ranged.hRangeMin = float.NegativeInfinity;
            ranged.hRangeMax = float.PositiveInfinity;
            Assert.Equal(0f, ranged.hBaseRangeMin);
            Assert.Equal(1f, ranged.hBaseRangeMax);

            // Control: cloning GameView produces an independent m_ZoomArea AND restores non-serialized scale limits via OnEnable.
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
                Assert.Equal(1f, cloneArea.hScaleMin);
                Assert.Equal(5f, cloneArea.hScaleMax);
                Assert.Equal(1f, cloneArea.vScaleMin);
                Assert.Equal(5f, cloneArea.vScaleMax);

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
