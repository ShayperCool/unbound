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
