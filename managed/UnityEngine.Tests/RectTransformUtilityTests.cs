using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression tests for <see cref="RectTransformUtility.RectangleContainsScreenPoint(RectTransform, Vector2, Camera, Vector4)"/>
    /// verifying that positive <c>offset</c> (left, bottom, right, top) insets the rect and negative
    /// <c>offset</c> expands it, matching the Unity 6000.0.71f1 Editor.
    /// </summary>
    public sealed class RectTransformUtilityTests
    {
        static RectTransform CreateCenteredRect(Vector3 position, Vector2 size)
        {
            var go = new GameObject("RT", typeof(RectTransform));
            var rt = go.GetComponent<RectTransform>();
            rt.position = position;
            rt.sizeDelta = size;
            rt.pivot = new Vector2(0.5f, 0.5f);
            return rt;
        }

        [Fact]
        public void RectangleContainsScreenPointPositiveOffsetInsetsAllFourEdges()
        {
            var rt = CreateCenteredRect(new Vector3(200f, 200f, 0f), new Vector2(100f, 100f));
            try
            {
                // Base rect in screen space (cam == null): x in [150, 250], y in [150, 250].
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(149f, 200f), null, Vector4.zero));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(150f, 200f), null, Vector4.zero));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(250f, 200f), null, Vector4.zero));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(251f, 200f), null, Vector4.zero));

                // Positive offset (left=10, bottom=20, right=30, top=40) insets to x in [160, 220], y in [170, 210].
                var inset = new Vector4(10f, 20f, 30f, 40f);
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(159f, 200f), null, inset));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(160f, 200f), null, inset));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(220f, 200f), null, inset));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(221f, 200f), null, inset));

                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 169f), null, inset));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 170f), null, inset));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 210f), null, inset));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 211f), null, inset));
            }
            finally
            {
                Object.DestroyImmediate(rt.gameObject);
            }
        }

        [Fact]
        public void RectangleContainsScreenPointNegativeOffsetExpandsAllFourEdges()
        {
            var rt = CreateCenteredRect(new Vector3(200f, 200f, 0f), new Vector2(100f, 100f));
            try
            {
                // Negative offset (-10, -20, -30, -40) expands to x in [140, 280], y in [130, 290].
                var expand = new Vector4(-10f, -20f, -30f, -40f);
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(139f, 200f), null, expand));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(141f, 200f), null, expand));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(279f, 200f), null, expand));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(281f, 200f), null, expand));

                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 129f), null, expand));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 131f), null, expand));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 289f), null, expand));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 291f), null, expand));
            }
            finally
            {
                Object.DestroyImmediate(rt.gameObject);
            }
        }

        [Fact]
        public void RectangleContainsScreenPointWithCameraAndCrossedInsetMatchesUnity()
        {
            var rt = CreateCenteredRect(new Vector3(200f, 200f, 0f), new Vector2(100f, 100f));
            var camGo = new GameObject("Cam", typeof(Camera));
            try
            {
                var cam = camGo.GetComponent<Camera>();
                cam.orthographic = true;
                cam.orthographicSize = 100f;
                cam.pixelRect = new Rect(0f, 0f, 200f, 200f);
                cam.transform.position = new Vector3(200f, 200f, -10f);
                cam.transform.rotation = Quaternion.identity;

                // World x in [150, 250] maps to screen x in [50, 150]; left=10 inset moves left edge to screen x=60.
                var inset = new Vector4(10f, 20f, 30f, 40f);
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(100f, 100f), cam, inset));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(61f, 100f), cam, inset));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(59f, 100f), cam, inset));

                // Crossed inset (left=60, right=60 on width 100 -> local x corners +10 and -10):
                // matches Unity 6000.0.71f1's quad containment on [-10, +10].
                var crossed = new Vector4(60f, 0f, 60f, 0f);
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(200f, 200f), null, crossed));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(215f, 200f), null, crossed));
                Assert.True(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(100f, 100f), cam, crossed));
                Assert.False(RectTransformUtility.RectangleContainsScreenPoint(rt, new Vector2(115f, 100f), cam, crossed));
            }
            finally
            {
                Object.DestroyImmediate(camGo);
                Object.DestroyImmediate(rt.gameObject);
            }
        }
    }
}
