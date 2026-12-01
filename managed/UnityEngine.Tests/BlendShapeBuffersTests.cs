using System;
using System.Collections.Generic;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class BlendShapeBuffersTests
    {
        static readonly FieldInfo MainThreadField =
            typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);

        sealed class Capture : ILogHandler
        {
            public readonly List<string> Lines = new List<string>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Lines.Add(logType + ":" + string.Format(format, args));
            public void LogException(Exception exception, Object context) => Lines.Add(exception.ToString());
        }

        static Exception RunOnWorker(Action act)
        {
            Exception caught = null;
            var t = new Thread(() =>
            {
                try { act(); }
                catch (Exception e) { caught = e; }
            });
            t.Start();
            Assert.True(t.Join(5000));
            return caught;
        }

        static Mesh MakeShapedMesh()
        {
            var m = new Mesh { name = "UnitShaped" };
            m.vertices = new[]
            {
                new Vector3(0f, 0f, 0f),
                new Vector3(1f, 0f, 0f),
                new Vector3(0f, 1f, 0f),
            };
            m.triangles = new[] { 0, 1, 2 };
            m.AddBlendShapeFrame("A", 100f,
                new[] { Vector3.zero, new Vector3(2f, 0f, 0f), Vector3.zero },
                null, null);
            m.AddBlendShapeFrame("Over100", 200f,
                new[] { Vector3.zero, Vector3.zero, new Vector3(0f, 0f, 2f) },
                null, null);
            return m;
        }

        [Fact]
        public void LegacyClampBlendShapeWeightsTogglesBakingAndCachesCleanly()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            bool orig = PlayerSettings.legacyClampBlendShapeWeights;
            var mesh = MakeShapedMesh();
            var go = new GameObject("ClampUnit");
            var smr = go.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = mesh;
            try
            {
                PlayerSettings.legacyClampBlendShapeWeights = false;
                Assert.False(PlayerSettings.legacyClampBlendShapeWeights);

                smr.SetBlendShapeWeight(0, -50f);
                var bNegOff = new Mesh();
                smr.BakeMesh(bNegOff);
                Assert.True(Mathf.Abs(bNegOff.vertices[1].x - 0f) < 1e-4f); // 1 + 2 * (-0.5) = 0

                smr.SetBlendShapeWeight(0, 150f);
                var bHighOff = new Mesh();
                smr.BakeMesh(bHighOff);
                Assert.True(Mathf.Abs(bHighOff.vertices[1].x - 4f) < 1e-4f); // 1 + 2 * 1.5 = 4

                // Control: enabling legacyClampBlendShapeWeights clamps negative weights to 0 and normalized
                // frame scales to [0, 1] (so an Over100 frame at 200 reaches 0.75 at w=150 and clamps to 1.0 at w=250).
                PlayerSettings.legacyClampBlendShapeWeights = true;
                Assert.True(PlayerSettings.legacyClampBlendShapeWeights);

                smr.SetBlendShapeWeight(0, -50f);
                smr.SetBlendShapeWeight(1, 150f);
                Assert.Equal(-50f, smr.GetBlendShapeWeight(0));
                var bNegOn = new Mesh();
                smr.BakeMesh(bNegOn);
                Assert.True(Mathf.Abs(bNegOn.vertices[1].x - 1f) < 1e-4f); // clamped to 0
                Assert.True(Mathf.Abs(bNegOn.vertices[2].z - 1.5f) < 1e-4f); // 150 / 200 = 0.75 -> 1.5

                smr.SetBlendShapeWeight(0, 50f);
                smr.SetBlendShapeWeight(1, 250f);
                var bMidOn = new Mesh();
                smr.BakeMesh(bMidOn);
                Assert.True(Mathf.Abs(bMidOn.vertices[1].x - 2f) < 1e-4f); // unchanged at 50
                Assert.True(Mathf.Abs(bMidOn.vertices[2].z - 2f) < 1e-4f); // min(250/200, 1) = 1.0 -> 2.0

                smr.SetBlendShapeWeight(0, 150f);
                Assert.Equal(150f, smr.GetBlendShapeWeight(0));
                var bHighOn = new Mesh();
                smr.BakeMesh(bHighOn);
                Assert.True(Mathf.Abs(bHighOn.vertices[1].x - 3f) < 1e-4f); // clamped to 1.0 -> 1 + 2 = 3

                Object.DestroyImmediate(bNegOff);
                Object.DestroyImmediate(bHighOff);
                Object.DestroyImmediate(bNegOn);
                Object.DestroyImmediate(bMidOn);
                Object.DestroyImmediate(bHighOn);
            }
            finally
            {
                PlayerSettings.legacyClampBlendShapeWeights = orig;
                Object.DestroyImmediate(go);
                Object.DestroyImmediate(mesh);
            }
        }

        [Fact]
        public void BufferRangeValidationAndWorkerThreadChecks()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            object prevMain = MainThreadField.GetValue(null);
            MainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            var mesh = MakeShapedMesh();
            try
            {
                BlendShapeBufferRange r0 = mesh.GetBlendShapeBufferRange(0);
                Assert.Equal(0u, r0.startIndex);
                Assert.Equal(0u, r0.endIndex);
                Assert.Empty(capture.Lines);

                BlendShapeBufferRange badNeg = mesh.GetBlendShapeBufferRange(-1);
                Assert.Equal(0u, badNeg.startIndex);
                Assert.Equal(0u, badNeg.endIndex);
                Assert.Contains(capture.Lines, l => l.Contains("Incorrect index used to get blend shape buffer range"));

                capture.Lines.Clear();
                BlendShapeBufferRange badHigh = mesh.GetBlendShapeBufferRange(2);
                Assert.Equal(0u, badHigh.startIndex);
                Assert.Equal(0u, badHigh.endIndex);
                Assert.Contains(capture.Lines, l => l.Contains("Incorrect index used to get blend shape buffer range"));

                var wBuf = Assert.IsType<UnityException>(RunOnWorker(() => mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape)));
                Assert.Contains("SupportsComputeShaders can only be called from the main thread.", wBuf.Message);
                var wRange = Assert.IsType<UnityException>(RunOnWorker(() => mesh.GetBlendShapeBufferRange(0)));
                Assert.Contains("get_blendShapeCount can only be called from the main thread.", wRange.Message);
            }
            finally
            {
                Object.DestroyImmediate(mesh);
                Debug.unityLogger.logHandler = prevHandler;
                MainThreadField.SetValue(null, prevMain);
            }
        }

        [Fact]
        public void UnmeasuredFamilyReportsNotImplemented()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            using var engine = MainThreadCheck.Engine();
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new Capture();
            Debug.unityLogger.logHandler = capture;
            string[] keys =
            {
                "UnityEngine.Mesh.GetBlendShapeBuffer",
                "UnityEngine.Mesh.GetBlendShapeBufferRange",
                "UnityEditor.PlayerSettings.legacyClampBlendShapeWeights",
            };
            foreach (var k in keys) Stubs.Forget(k);
            var mesh = MakeShapedMesh();
            try
            {
                Assert.Null(mesh.GetBlendShapeBuffer());
                Assert.Null(mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex));
                Assert.Equal(default(BlendShapeBufferRange), mesh.GetBlendShapeBufferRange(0));
                Assert.False(PlayerSettings.legacyClampBlendShapeWeights);
                PlayerSettings.legacyClampBlendShapeWeights = true;
                foreach (var k in keys)
                    Assert.Contains(capture.Lines, l => l.Contains(k));
            }
            finally
            {
                Object.DestroyImmediate(mesh);
                foreach (var k in keys) Stubs.Forget(k);
                Debug.unityLogger.logHandler = prevHandler;
            }
        }
    }
}
