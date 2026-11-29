using System;
using Unbound.Runtime;
using UnityEditorInternal;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("EditorState")]
    public sealed class EditorTransformBoundsTests
    {
        [Fact]
        public void UnsupportedReleaseRetainsBoundsDiagnostic()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            const string reason = "UnityEditorInternal.InternalEditorUtility.TransformBounds: unmeasured Unity release family";
            Stubs.Forget(reason);
            using var logs = new RecordedLogs();

            Assert.Equal(default, InternalEditorUtility.TransformBounds(default, null));
            Assert.Contains(logs.Logged, message => message.Contains(reason));
        }

        [Theory]
        [InlineData(TestRelease.Measured, float.MaxValue)]
        [InlineData(TestRelease.Unmeasured, float.PositiveInfinity)]
        public void RendererExtentFollowsTheReleaseFamily(string releaseName, float expected)
        {
            using var release = TestRelease.Pin(releaseName);
            var bounds = new Bounds { extents = new Vector3(float.MaxValue, 1, 2) };

            var transformed = Renderer.TransformBoundsToWorld(bounds, Matrix4x4.identity);

            Assert.Equal(new Vector3(expected, 1, 2), transformed.extents);
        }

        [Theory]
        [InlineData(TestRelease.Measured, float.PositiveInfinity)]
        [InlineData(TestRelease.Unmeasured, float.NaN)]
        public void RendererMatrixOverflowFollowsTheReleaseFamily(string releaseName, float expectedX)
        {
            using var release = TestRelease.Pin(releaseName);
            var bounds = new Bounds { extents = new Vector3(2, 3, 5) };
            var matrix = Matrix4x4.identity;
            matrix.m00 = float.PositiveInfinity;

            var transformed = Renderer.TransformBoundsToWorld(bounds, matrix);

            Assert.Equal(expectedX, transformed.extents.x);
            Assert.Equal(3, transformed.extents.y);
            Assert.Equal(5, transformed.extents.z);
        }

        [Fact]
        public void WorldSpaceLinesAndEmptyTrailsRetainTheirLocalBoundsPath()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var root = new GameObject();
            try
            {
                var target = root.transform;
                target.localScale = new Vector3(1e-8f, 1, 1);
                for (int depth = 1; depth < 5; depth++)
                {
                    var child = new GameObject().transform;
                    child.SetParent(target, false);
                    child.localScale = new Vector3(1e-8f, 1, 1);
                    target = child;
                }

                var line = target.gameObject.AddComponent<LineRenderer>();
                line.useWorldSpace = true;
                line.widthMultiplier = 1;
                line.positionCount = 2;
                line.SetPositions(new[] { new Vector3(2, 1, 1), new Vector3(4, 3, 3) });
                var trail = target.gameObject.AddComponent<TrailRenderer>();
                trail.widthMultiplier = 1;
                trail.emitting = false;

                Assert.Equal(float.PositiveInfinity, target.worldToLocalMatrix.m00);
                Assert.True(float.IsNaN(line.localBounds.extents.x));
                Assert.True(float.IsNaN(trail.localBounds.extents.x));
            }
            finally { Object.DestroyImmediate(root); }
        }

        [Fact]
        public void SkinnedCullingRefreshTransformsAuthoredExtentsDirectly()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var root = new GameObject();
            var child = new GameObject();
            child.transform.SetParent(root.transform, false);
            try
            {
                var skin = child.AddComponent<SkinnedMeshRenderer>();
                skin.localBounds = new Bounds(new Vector3(2, -3, 5), new Vector3(4, 6, 10));
                Assert.Equal(new Vector3(2, 3, 5), skin.bounds.extents);

                root.transform.localScale = new Vector3(float.MaxValue, 1, 1);
                child.transform.localScale = new Vector3(2, 1, 1);
                Assert.Equal(new Vector3(2, 3, 5), skin.bounds.extents);

                skin.PrepareCullingBounds();
                Assert.Equal(new Vector3(float.PositiveInfinity, 3, 5), skin.bounds.extents);
            }
            finally { Object.DestroyImmediate(root); }
        }

        [Fact]
        public void InvalidTransformsFailInManagedCode()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Assert.Equal("t", Assert.Throws<ArgumentNullException>(() =>
                InternalEditorUtility.TransformBounds(default, null)).ParamName);

            var owner = new GameObject();
            var transform = owner.transform;
            Object.DestroyImmediate(owner);
            Assert.Throws<MissingReferenceException>(() => InternalEditorUtility.TransformBounds(default, transform));
        }
    }
}
