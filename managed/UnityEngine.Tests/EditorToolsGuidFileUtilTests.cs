using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Compilation;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorToolsGuidFileUtilTests
    {
        [Fact]
        public void GuidParsingOrderingHashingAndFromSInt64MatchUnity6000()
        {
            Assert.True(default(GUID).Empty());
            Assert.True(new GUID("00000000000000000000000000000000").Empty());
            Assert.True(new GUID("not-a-guid").Empty());
            Assert.True(new GUID("1234").Empty());
            Assert.False(GUID.TryParse("00000000000000000000000000000000", out var r0));
            Assert.True(r0.Empty());
            Assert.False(GUID.TryParse("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", out _));
            Assert.False(GUID.TryParse(null, out _));
            Assert.False(GUID.TryParse("0123456789abcdef0123456789abcdef0", out _));
            Assert.True(GUID.TryParse("0123456789ABCDEF0123456789ABCDEF", out var upper));
            Assert.Equal("0123456789abcdef0123456789abcdef", upper.ToString());
            Assert.Equal(2133234880, upper.GetHashCode());

#pragma warning disable 618
            var gp = new GUID("11111111111111111111111111111111");
            Assert.False(gp.ParseExact("bad"));
            Assert.True(gp.Empty());
            Assert.True(gp.ParseExact("abcdef0123456789abcdef0123456789"));
            Assert.Equal("abcdef0123456789abcdef0123456789", gp.ToString());
#pragma warning restore 618

            var gA = new GUID("01000000000000000000000000000000");
            var gB = new GUID("10000000000000000000000000000000");
            var gC = new GUID("00000001000000000000000000000000");
            Assert.Equal(1001132368, gA.GetHashCode());
            Assert.False(gA < gB);
            Assert.True(gA > gB);
            Assert.Equal(1, gA.CompareTo(gB));
            Assert.True(gA < gC);
            Assert.Equal(-1, gA.CompareTo(gC));
            Assert.Equal(1, gA.CompareTo((object)null));
            Assert.Throws<InvalidCastException>(() => gA.CompareTo("not-a-guid"));

            Assert.Equal("00000000000000000800000000000000", GUID.CreateGUIDFromSInt64(0).ToString());
            Assert.Equal("10000000000000000800000000000000", GUID.CreateGUIDFromSInt64(1).ToString());
            Assert.Equal("ffffffffffffffff0800000000000000", GUID.CreateGUIDFromSInt64(-1).ToString());
            Assert.Equal("a2000000000000000800000000000000", GUID.CreateGUIDFromSInt64(42).ToString());
            Assert.Equal("fedcba98765432100800000000000000", GUID.CreateGUIDFromSInt64(0x0123456789ABCDEF).ToString());
            Assert.Equal("00000000000000080800000000000000", GUID.CreateGUIDFromSInt64(long.MinValue).ToString());
            Assert.Equal("fffffffffffffff70800000000000000", GUID.CreateGUIDFromSInt64(long.MaxValue).ToString());

            // Deduplicated GUID helpers in SpriteImports and SpriteAtlasPacking agree with GUID.
            Assert.Equal(GUID.CreateGUIDFromSInt64(-2708432719997058213L).ToString(), SpriteImports.SpriteId(-2708432719997058213L));
            Assert.Equal(1, UnityEngine.U2D.SpriteAtlasPacking.CompareUnityGuid(
                "01000000000000000000000000000000", "10000000000000000000000000000000"));
            Assert.Equal(-1, UnityEngine.U2D.SpriteAtlasPacking.CompareUnityGuid(
                "00000000000000000000000000000000", "10000000000000000000000000000000"));
            Assert.True(UnityEngine.U2D.SpriteAtlasPacking.CompareUnityGuid("not-a-guid", "zzz") < 0);
        }

        [Fact]
        public void CompilationPipelineReferenceHelpersResolveNamesAndGuids()
        {
            Assert.Equal(AssemblyDefinitionReferenceType.Name, CompilationPipeline.GetAssemblyDefinitionReferenceType(null));
            Assert.Equal(AssemblyDefinitionReferenceType.Name, CompilationPipeline.GetAssemblyDefinitionReferenceType(""));
            Assert.Equal(AssemblyDefinitionReferenceType.Name, CompilationPipeline.GetAssemblyDefinitionReferenceType("MyAsm"));
            Assert.Equal(AssemblyDefinitionReferenceType.Guid, CompilationPipeline.GetAssemblyDefinitionReferenceType("GUID:abc"));
            Assert.Equal(AssemblyDefinitionReferenceType.Guid, CompilationPipeline.GetAssemblyDefinitionReferenceType("guid:abc"));
            Assert.Equal(AssemblyDefinitionReferenceType.Guid, CompilationPipeline.GetAssemblyDefinitionReferenceType("Guid:abc"));

            Assert.Equal("GUID:", CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID(null));
            Assert.Equal("GUID:abc", CompilationPipeline.GUIDToAssemblyDefinitionReferenceGUID("abc"));
            Assert.Equal("abc", CompilationPipeline.AssemblyDefinitionReferenceGUIDToGUID("Guid:abc"));
            Assert.Equal("", CompilationPipeline.AssemblyDefinitionReferenceGUIDToGUID("GUID:"));
            var ex = Assert.Throws<ArgumentException>(() => CompilationPipeline.AssemblyDefinitionReferenceGUIDToGUID("MyAsm"));
            Assert.Equal("reference", ex.ParamName);
            Assert.StartsWith("MyAsm is not a GUID reference", ex.Message);

            Assert.Throws<NullReferenceException>(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyReference(null));
            Assert.Throws<NullReferenceException>(() => CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyName(null));
            Assert.Null(CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyReference(""));
            Assert.Null(CompilationPipeline.GetAssemblyDefinitionFilePathFromAssemblyReference("GUID:"));
        }

        [Fact]
        public void FileUtilMakeWritableAndWriteTextFileToDiskHandleReadOnlyAndErrors()
        {
            string tempDir = Path.Combine(Path.GetTempPath(), "unbound-fileutil-test-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tempDir);
            string prevProject = ProjectInfo.ProjectPath;
            try
            {
                ProjectInfo.ProjectPath = tempDir;
                string sub = Path.Combine(tempDir, "Sub");
                Directory.CreateDirectory(sub);
                string file = Path.Combine(sub, "sample.txt");
                File.WriteAllText(file, "first");
                File.SetAttributes(file, File.GetAttributes(file) | FileAttributes.ReadOnly);

                Assert.False(FileUtil.MakeWritable(Path.Combine(tempDir, "missing.txt")));
                Assert.True(FileUtil.MakeWritable(sub));
                Assert.Equal(0, (int)(File.GetAttributes(file) & FileAttributes.ReadOnly));

                File.SetAttributes(file, File.GetAttributes(file) | FileAttributes.ReadOnly);
                Assert.True(FileUtil.WriteTextFileToDisk(file, "second", out string msg));
                Assert.Equal("", msg);
                Assert.Equal("second", File.ReadAllText(file));

                Assert.True(FileUtil.WriteTextFileToDisk(Path.Combine(sub, "new.txt"), "third"));
                Assert.Equal("third", File.ReadAllText(Path.Combine(sub, "new.txt")));

                Assert.False(FileUtil.WriteTextFileToDisk(Path.Combine(tempDir, "MissingDir", "out.txt"), "x", out string err));
                Assert.False(string.IsNullOrEmpty(err));
                Assert.Throws<ArgumentException>(() => FileUtil.WriteTextFileToDisk("", "x", out _));

                Assert.False(FileUtil.IsReadOnly(null));
                Assert.False(FileUtil.HasReadOnly(Array.Empty<Object>()));
                Assert.Throws<NullReferenceException>(() => FileUtil.HasReadOnly(null));
            }
            finally
            {
                ProjectInfo.ProjectPath = prevProject;
                if (Directory.Exists(tempDir))
                {
                    foreach (var f in Directory.GetFiles(tempDir, "*", SearchOption.AllDirectories))
                        new FileInfo(f).IsReadOnly = false;
                    Directory.Delete(tempDir, true);
                }
            }
        }

        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly System.Collections.Generic.List<(LogType type, string msg)> Entries = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception.ToString()));
        }

        [Fact]
        public void ToolsPropertiesHandleRotationPositionAndSelectionResetWork()
        {
            string prevXdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
            string tempCache = Path.Combine(Path.GetTempPath(), "unbound-tools-prefs-" + Guid.NewGuid().ToString("N"));
            Environment.SetEnvironmentVariable("XDG_CACHE_HOME", tempCache);
            var savedHidden = Tools.hidden;
            var savedView = Tools.viewTool;
            var savedBp = Tools.rectBlueprintMode;
            var savedMode = Tools.pivotMode;
            var savedRot = Tools.pivotRotation;
            var savedTool = Tools.current;
            var savedSel = Selection.activeObject;
            int vtEvents = 0;
            Action onVt = () => vtEvents++;
            Tools.viewToolChanged += onVt;
            var go = new GameObject("ToolsUnitTarget");
            try
            {
                Tools.hidden = true;
                Assert.True(Tools.hidden);
                Tools.hidden = false;
                Tools.current = Tool.Move;
                Tools.s_LockedViewTool = ViewTool.None;
                Assert.False(Tools.viewToolActive);
                Tools.current = Tool.View;
                Assert.True(Tools.viewToolActive);
                Tools.current = Tool.Move;
                Tools.s_LockedViewTool = ViewTool.FPS;
                Assert.True(Tools.viewToolActive);
                Tools.s_LockedViewTool = ViewTool.None;
                Assert.False(Tools.viewToolActive);

                Tools.viewTool = ViewTool.Pan;
                vtEvents = 0;
                Tools.viewTool = ViewTool.Orbit;
                Tools.viewTool = ViewTool.Orbit;
                Assert.Equal(ViewTool.Orbit, Tools.viewTool);
                Assert.Equal(1, vtEvents);

                Tools.rectBlueprintMode = true;
                Assert.True(Tools.rectBlueprintMode);
                Assert.True(EditorPrefs.GetBool("RectBlueprintMode", false));
                Tools.rectBlueprintMode = false;

                Selection.activeObject = null;
                Assert.Equal(new Vector3(float.PositiveInfinity, float.PositiveInfinity, float.PositiveInfinity), Tools.handlePosition);

                go.transform.position = new Vector3(1f, 2f, 3f);
                go.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                Selection.activeGameObject = go;
                Tools.pivotMode = PivotMode.Pivot;
                Assert.Equal((int)PivotMode.Pivot, Tools.GetPivotMode());
                Tools.pivotRotation = PivotRotation.Local;
                Tools.InvalidateHandlePosition();
                Assert.Equal(new Vector3(1f, 2f, 3f), Tools.handlePosition);
                Assert.True(Quaternion.Angle(Quaternion.Euler(0f, 90f, 0f), Tools.handleRotation) < 1e-3f);

                // Setting handleRotation in Local mode does not change rotation.
                Tools.handleRotation = Quaternion.Euler(0f, 45f, 0f);
                Assert.True(Quaternion.Angle(Quaternion.Euler(0f, 90f, 0f), Tools.handleRotation) < 1e-3f);

                // Global mode persists and resets.
                Tools.pivotRotation = PivotRotation.Global;
                Tools.ResetGlobalHandleRotation();
                Assert.Equal(Quaternion.identity, Tools.handleRotation);
                Tools.handleRotation = Quaternion.Euler(0f, 45f, 0f);
                Assert.True(Quaternion.Angle(Quaternion.Euler(0f, 45f, 0f), Tools.handleRotation) < 1e-3f);
                Tools.OnSelectionChange();
                Assert.Equal(Quaternion.identity, Tools.handleRotation);

                // Lock / unlock handle position.
                Tools.LockHandlePosition(new Vector3(9f, 8f, 7f));
                Assert.Equal(new Vector3(9f, 8f, 7f), Tools.handlePosition);
                Tools.UnlockHandlePosition();
                Assert.Equal(new Vector3(1f, 2f, 3f), Tools.handlePosition);

                // PivotMode.Center logs Stubs.Ignored loudly and pivotMode setter invalidates cached handlePosition.
                var prevHandler = Debug.unityLogger.logHandler;
                var capture = new CaptureLogHandler();
                Stubs.Forget("UnityEditor.Tools.handlePosition(PivotMode.Center)");
                Debug.unityLogger.logHandler = capture;
                try
                {
                    Tools.pivotMode = PivotMode.Pivot;
                    go.transform.position = new Vector3(1f, 2f, 3f);
                    Tools.InvalidateHandlePosition();
                    Assert.Equal(new Vector3(1f, 2f, 3f), Tools.handlePosition);

                    // Move transform without invalidating -> stays cached; changing pivotMode must invalidate.
                    go.transform.position = new Vector3(7f, 8f, 9f);
                    Assert.Equal(new Vector3(1f, 2f, 3f), Tools.handlePosition);
                    Tools.pivotMode = PivotMode.Center;
                    Assert.Equal(new Vector3(7f, 8f, 9f), Tools.handlePosition);

                    // Tool.Rect under PivotMode.Center still logs Stubs.Ignored because handle-space bounds are unimplemented.
                    var prevTool = Tools.current;
                    Tools.current = Tool.Rect;
                    Tools.InvalidateHandlePosition();
                    Assert.Equal(new Vector3(7f, 8f, 9f), Tools.handlePosition);
                    Tools.current = prevTool;
                    Assert.Contains(capture.Entries, e => e.msg.Contains("UnityEditor.Tools.handlePosition(PivotMode.Center)"));
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevHandler;
                    go.transform.position = new Vector3(1f, 2f, 3f);
                }

                // Static ctor event subscriptions: Selection.selectionChanged and Undo.undoRedoEvent reset
                // global handle rotation, zero localHandleOffset, and invalidate cached handlePosition.
                Tools.pivotMode = PivotMode.Pivot;
                Tools.pivotRotation = PivotRotation.Global;
                Tools.handleRotation = Quaternion.Euler(0f, 35f, 0f);
                Tools.localHandleOffset = new Vector3(2f, 0f, 0f);
                Tools.InvalidateHandlePosition();
                _ = Tools.handlePosition;
                go.transform.position = new Vector3(4f, 5f, 6f);
                Selection.selectionChanged?.Invoke();
                Assert.Equal(Quaternion.identity, Tools.handleRotation);
                Assert.Equal(Vector3.zero, Tools.localHandleOffset);
                Assert.Equal(new Vector3(4f, 5f, 6f), Tools.handlePosition);

                Tools.handleRotation = Quaternion.Euler(0f, 55f, 0f);
                Tools.localHandleOffset = new Vector3(0f, 3f, 0f);
                Tools.InvalidateHandlePosition();
                _ = Tools.handlePosition;
                go.transform.position = new Vector3(11f, 12f, 13f);
                var undoInfo = new UndoRedoInfo();
                Undo.undoRedoEvent?.Invoke(in undoInfo);
                Assert.Equal(Quaternion.identity, Tools.handleRotation);
                Assert.Equal(Vector3.zero, Tools.localHandleOffset);
                Assert.Equal(new Vector3(11f, 12f, 13f), Tools.handlePosition);
                go.transform.position = new Vector3(1f, 2f, 3f);

                // RectTransform under a plain 3D Transform does NOT use rectBlueprintMode parent layout.
                var uiUnderPlain = new GameObject("UiUnderPlain", typeof(RectTransform));
                try
                {
                    uiUnderPlain.transform.SetParent(go.transform, false);
                    uiUnderPlain.transform.localPosition = new Vector3(0f, 0f, 5f);
                    uiUnderPlain.transform.localRotation = Quaternion.Euler(0f, 30f, 0f);
                    Selection.activeGameObject = uiUnderPlain;
                    Tools.current = Tool.Rect;
                    Tools.pivotMode = PivotMode.Pivot;
                    Tools.pivotRotation = PivotRotation.Local;
                    Tools.rectBlueprintMode = true;
                    Tools.InvalidateHandlePosition();
                    Assert.True(Vector3.Distance(uiUnderPlain.transform.position, Tools.handlePosition) < 1e-4f);
                    Assert.True(Quaternion.Angle(uiUnderPlain.transform.rotation, Tools.handleRotation) < 1e-3f);
                }
                finally
                {
                    Object.DestroyImmediate(uiUnderPlain);
                }
            }
            finally
            {
                Tools.viewToolChanged -= onVt;
                Tools.s_LockedViewTool = ViewTool.None;
                Tools.UnlockHandlePosition();
                Tools.ResetGlobalHandleRotation();
                Tools.handleOffset = Vector3.zero;
                Tools.localHandleOffset = Vector3.zero;
                Tools.hidden = savedHidden;
                Tools.viewTool = savedView;
                Tools.rectBlueprintMode = savedBp;
                Tools.pivotMode = savedMode;
                Tools.pivotRotation = savedRot;
                Tools.current = savedTool;
                Selection.activeObject = savedSel;
                Object.DestroyImmediate(go);
                Environment.SetEnvironmentVariable("XDG_CACHE_HOME", prevXdg);
                if (Directory.Exists(tempCache)) Directory.Delete(tempCache, true);
            }
        }
    }
}
