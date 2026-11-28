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

            var transformed = Renderer.TransformBounds(bounds, Matrix4x4.identity);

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

            var transformed = Renderer.TransformBounds(bounds, matrix);

            Assert.Equal(expectedX, transformed.extents.x);
            Assert.Equal(3, transformed.extents.y);
            Assert.Equal(5, transformed.extents.z);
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
