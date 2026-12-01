using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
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

                // Non-collinear straddling frames (-50 -> -2, +100 -> +6): direct linear interpolation even at w=0 and clamp=true.
                var straddle = new Mesh { name = "StraddleUnit" };
                straddle.vertices = new[] { new Vector3(1f, 0f, 0f), Vector3.up, Vector3.forward };
                straddle.triangles = new[] { 0, 1, 2 };
                straddle.AddBlendShapeFrame("NegPos", -50f, new[] { new Vector3(-2f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
                straddle.AddBlendShapeFrame("NegPos", 100f, new[] { new Vector3(6f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
                smr.sharedMesh = straddle;
                try
                {
                    PlayerSettings.legacyClampBlendShapeWeights = false;
                    smr.SetBlendShapeWeight(0, 0f);
                    var bStraddle0 = new Mesh();
                    smr.BakeMesh(bStraddle0);
                    // u = (0 - (-50)) / 150 = 1/3 -> 1 + (2/3)*(-2) + (1/3)*6 = 1 + 2/3 = 1.6666667
                    Assert.True(Mathf.Abs(bStraddle0.vertices[0].x - (5f / 3f)) < 1e-4f);

                    smr.SetBlendShapeWeight(0, 25f);
                    var bStraddle25 = new Mesh();
                    smr.BakeMesh(bStraddle25);
                    // u = 75/150 = 0.5 -> 1 + 0.5*(-2) + 0.5*6 = 3.0
                    Assert.True(Mathf.Abs(bStraddle25.vertices[0].x - 3f) < 1e-4f);

                    PlayerSettings.legacyClampBlendShapeWeights = true;
                    smr.SetBlendShapeWeight(0, -50f);
                    var bStraddleClamp = new Mesh();
                    smr.BakeMesh(bStraddleClamp);
                    // Clamped to w=0 -> u=1/3 -> 5/3
                    Assert.True(Mathf.Abs(bStraddleClamp.vertices[0].x - (5f / 3f)) < 1e-4f);

                    Object.DestroyImmediate(bStraddle0);
                    Object.DestroyImmediate(bStraddle25);
                    Object.DestroyImmediate(bStraddleClamp);
                }
                finally
                {
                    smr.sharedMesh = mesh;
                    Object.DestroyImmediate(straddle);
                }

                // Multi-frame all-negative shape (-100 -> +1, -50 -> +2): continuous at w=0 without discontinuity.
                var negMulti = new Mesh { name = "NegMultiUnit" };
                negMulti.vertices = new[] { new Vector3(1f, 0f, 0f), Vector3.up, Vector3.forward };
                negMulti.triangles = new[] { 0, 1, 2 };
                negMulti.AddBlendShapeFrame("NegNeg", -100f, new[] { new Vector3(1f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
                negMulti.AddBlendShapeFrame("NegNeg", -50f, new[] { new Vector3(2f, 0f, 0f), Vector3.zero, Vector3.zero }, null, null);
                smr.sharedMesh = negMulti;
                try
                {
                    PlayerSettings.legacyClampBlendShapeWeights = false;
                    smr.SetBlendShapeWeight(0, 0f);
                    var bNegMulti0 = new Mesh();
                    smr.BakeMesh(bNegMulti0);
                    // t = (0 - (-100)) / (-50 - (-100)) = 2 -> 1 + 2*2 = 5.0
                    Assert.True(Mathf.Abs(bNegMulti0.vertices[0].x - 5f) < 1e-4f);

                    PlayerSettings.legacyClampBlendShapeWeights = true;
                    smr.SetBlendShapeWeight(0, 0f);
                    var bNegMultiClamp = new Mesh();
                    smr.BakeMesh(bNegMultiClamp);
                    // clamped t = min(2, 1) = 1 -> 1 + 1*2 = 3.0
                    Assert.True(Mathf.Abs(bNegMultiClamp.vertices[0].x - 3f) < 1e-4f);

                    Object.DestroyImmediate(bNegMulti0);
                    Object.DestroyImmediate(bNegMultiClamp);
                }
                finally
                {
                    smr.sharedMesh = mesh;
                    Object.DestroyImmediate(negMulti);
                }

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
                BlendShapeBufferRange r1 = mesh.GetBlendShapeBufferRange(1);
                Assert.Equal(1u, r1.startIndex);
                Assert.Equal(1u, r1.endIndex);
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

        [Fact]
        public void MeshMutationsAndDestructionInvalidateAndReleaseBuffers()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();

            // 1. Vertex-count resize via mesh.vertices invalidates PerVertex header table.
            var mesh = MakeShapedMesh();
            try
            {
                using var pvBefore = mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex);
                ulong handleBefore = pvBefore.Handle;
                Assert.Equal(3 + 1 + 2 * 10, pvBefore.count);

                mesh.vertices = new[] { Vector3.zero, Vector3.right, Vector3.up, Vector3.forward };
                using var pvAfterResize = mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex);
                Assert.NotEqual(handleBefore, pvAfterResize.Handle);
                Assert.Equal(4 + 1 + 2 * 10, pvAfterResize.count);

                // 2. Vertex-count resize via SetVertexBufferParams invalidates PerVertex header table.
                ulong handleBeforeParams = pvAfterResize.Handle;
                mesh.SetVertexBufferParams(5, new VertexAttributeDescriptor(VertexAttribute.Position, VertexAttributeFormat.Float32, 3));
                using var pvAfterParams = mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerVertex);
                Assert.NotEqual(handleBeforeParams, pvAfterParams.Handle);
                Assert.Equal(5 + 1 + 2 * 10, pvAfterParams.count);

                // 3. Mesh.Clear invalidates blend shape buffers (old view stays valid until disposed).
                var psBeforeClear = mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
                ulong psHandle = psBeforeClear.Handle;
                mesh.Clear();
                Assert.True(psBeforeClear.IsValid());
                Assert.Throws<ArgumentException>(() => mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape));
                psBeforeClear.Dispose();
                Assert.Null(GpuBufferStorage.Find(psHandle));
            }
            finally
            {
                Object.DestroyImmediate(mesh);
            }

            // 4. DestroyImmediate releases storage once no views remain.
            var doomed = MakeShapedMesh();
            var view = doomed.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
            ulong doomedHandle = view.Handle;
            Assert.NotNull(GpuBufferStorage.Find(doomedHandle));
            view.Dispose();
            Assert.NotNull(GpuBufferStorage.Find(doomedHandle)); // Mesh still owns storage
            Object.DestroyImmediate(doomed);
            Assert.Null(GpuBufferStorage.Find(doomedHandle));
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        static GraphicsBuffer BufferWithoutRetainingMesh(out WeakReference<Mesh> owner)
        {
            var mesh = MakeShapedMesh();
            owner = new WeakReference<Mesh>(mesh);
            return mesh.GetBlendShapeBuffer(BlendShapeBufferLayout.PerShape);
        }

        [Theory]
        [InlineData(false)]
        [InlineData(true)]
        public void CollectedMeshReleasesBlendShapeStorageWhenLastViewIsDisposed(bool disposeFirst)
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            using var engine = MainThreadCheck.Engine();
            using var view = BufferWithoutRetainingMesh(out var owner);
            ulong handle = view.Handle;
            if (disposeFirst) view.Dispose();

            GC.Collect();
            GC.WaitForPendingFinalizers();
            MainThreadContext.Instance.RunPending();
            Assert.False(owner.TryGetTarget(out _));

            if (!disposeFirst)
            {
                Assert.True(view.IsValid());
                Assert.NotNull(GpuBufferStorage.Find(handle));
                view.Dispose();
            }
            Assert.Null(GpuBufferStorage.Find(handle));
        }

        static string RepoRoot()
        {
            var dir = Directory.GetCurrentDirectory();
            while (!Directory.Exists(Path.Combine(dir, "tests", "projects"))) dir = Path.GetDirectoryName(dir);
            return dir;
        }

        [Fact]
        public void LegacyClampBlendShapeWeightsPersistenceAndInvalidation()
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-clamp-weights-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            var settings = Path.Combine(project, "ProjectSettings", "ProjectSettings.asset");
            var sourceText = File.ReadAllText(Path.Combine(RepoRoot(), "tests", "projects", "playersettingsvalues", "ProjectSettings", "ProjectSettings.asset"));
            if (sourceText.Contains("  legacyClampBlendShapeWeights:"))
                sourceText = sourceText.Replace("  legacyClampBlendShapeWeights: 0\n", "  legacyClampBlendShapeWeights: 1\n");
            else
                sourceText += "  legacyClampBlendShapeWeights: 1\n";
            File.WriteAllText(settings, sourceText);

            var beforeProject = ProjectInfo.ProjectPath;
            bool playing = EditorSession.IsPlaying;
            ProjectInfo.ProjectPath = project;
            EditorSession.IsPlaying = false;
            SettingsAssets.Reset();
            try
            {
                using var release = TestRelease.Pin(TestRelease.Measured);
                using var engine = MainThreadCheck.Engine();

                // 1. Initial read picks up legacyClampBlendShapeWeights: 1 without creating a PlayerSettings Object.
                int psCountBefore = Object.FindObjectsByType<PlayerSettings>(FindObjectsInactive.Include, FindObjectsSortMode.None).Length;
                Assert.True(PlayerSettings.LegacyClampBlendShapeWeightsFast);
                Assert.Equal(psCountBefore, Object.FindObjectsByType<PlayerSettings>(FindObjectsInactive.Include, FindObjectsSortMode.None).Length);

                // 2. Edit-mode setter persists via SaveAssets.
                PlayerSettings.legacyClampBlendShapeWeights = false;
                Assert.False(PlayerSettings.LegacyClampBlendShapeWeightsFast);
                AssetDatabase.SaveAssets();
                Assert.Contains("legacyClampBlendShapeWeights: 0", File.ReadAllText(settings));

                // 3. Direct SettingsAssets.Edit invalidates cache.
                SettingsAssets.Edit("ProjectSettings", b => b.Set("legacyClampBlendShapeWeights", YText.Scalar("1")));
                Assert.True(PlayerSettings.LegacyClampBlendShapeWeightsFast);

                // 4. SerializedObject.ApplyModifiedProperties invalidates cache (via SettingsAssets.ApplyPlayer).
                var psObj = AssetDatabase.LoadMainAssetAtPath("ProjectSettings/ProjectSettings.asset");
                Assert.NotNull(psObj);
                var so = new SerializedObject(psObj);
                var prop = so.FindProperty("legacyClampBlendShapeWeights");
                Assert.NotNull(prop);
                prop.boolValue = false;
                so.ApplyModifiedProperties();
                Assert.False(PlayerSettings.LegacyClampBlendShapeWeightsFast);
                AssetDatabase.SaveAssets();
                Assert.Contains("legacyClampBlendShapeWeights: 0", File.ReadAllText(settings));

                // 5. Play-mode change does not persist and RevertPlayModeEdits restores the pre-Play value & invalidates cache.
                EditorSession.IsPlaying = true;
                PlayerSettings.legacyClampBlendShapeWeights = true;
                Assert.True(PlayerSettings.LegacyClampBlendShapeWeightsFast);
                AssetDatabase.SaveAssets();
                Assert.Contains("legacyClampBlendShapeWeights: 0", File.ReadAllText(settings));
                SettingsAssets.RevertPlayModeEdits();
                EditorSession.IsPlaying = false;
                Assert.False(PlayerSettings.LegacyClampBlendShapeWeightsFast);

                // 6. SettingsAssets.Reset invalidates cache and reloads from disk.
                File.WriteAllText(settings, File.ReadAllText(settings).Replace("legacyClampBlendShapeWeights: 0", "legacyClampBlendShapeWeights: 1"));
                SettingsAssets.Reset();
                Assert.True(PlayerSettings.LegacyClampBlendShapeWeightsFast);
            }
            finally
            {
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = playing;
                SettingsAssets.Reset();
                Directory.Delete(project, true);
            }
        }
    }
}
