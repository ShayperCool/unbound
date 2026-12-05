using System;
using System.Collections.Generic;
using UnityEditor;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    /// <summary>EditorApplication.LockReloadAssemblies: a reload asked for while locked (a requested
    /// compilation, new scripting defines, an edit that cannot be patched) waits for the last unlock;
    /// without one asked for, unlocking reloads nothing; an Edit-mode session (unbound test) does
    /// not reload at all.</summary>
    [Collection("EditorState")]
    public sealed class ReloadLockTests
    {
        sealed class Logs : ILogHandler
        {
            internal readonly List<(LogType, string)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType type, Object context, string format, params object[] args) =>
                Entries.Add((type, string.Format(format, args)));
            public void LogException(Exception exception, Object context) => Entries.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void ADeferredReloadWaitsForTheLastUnlockAndHappensOnce()
        {
            var saved = EditorApplication.s_DeferredReload;
            var reloads = new List<bool>();
            EditorApplication.s_DeferredReload = optimized => reloads.Add(optimized);
            int before = 0;
            AssemblyReloadEvents.AssemblyReloadCallback raised = () => before++;
            AssemblyReloadEvents.beforeAssemblyReload += raised;
            try
            {
                // Unlocked, the caller reloads at once.
                Assert.False(EditorApplication.TryDeferReload(false));
                EditorApplication.LockReloadAssemblies();
                EditorApplication.LockReloadAssemblies();
                Assert.True(EditorApplication.TryDeferReload(false));
                Assert.True(EditorApplication.TryDeferReload(true));
                // Deferring raises no beforeAssemblyReload: the reload has not happened yet.
                Assert.Equal(0, before);
                EditorApplication.UnlockReloadAssemblies();
                Assert.Empty(reloads);
                EditorApplication.UnlockReloadAssemblies();
                // One reload, keeping that one of the deferred edits needed Debug code.
                Assert.Equal(new[] { true }, reloads);
                // An extra unlock, and a lock released without a reload asked for, reload nothing.
                EditorApplication.UnlockReloadAssemblies();
                EditorApplication.LockReloadAssemblies();
                EditorApplication.UnlockReloadAssemblies();
                Assert.Single(reloads);
                Assert.False(EditorApplication.TryDeferReload(false));
            }
            finally
            {
                AssemblyReloadEvents.beforeAssemblyReload -= raised;
                EditorApplication.s_DeferredReload = saved;
            }
        }

        [Fact]
        public void AnEditModeSessionDoesNotReloadWhenTheLockIsReleased()
        {
            var handler = Debug.unityLogger.logHandler;
            var logs = new Logs();
            bool session = EditorApplication.s_EditModeSession;
            int before = 0;
            AssemblyReloadEvents.AssemblyReloadCallback raised = () => before++;
            AssemblyReloadEvents.beforeAssemblyReload += raised;
            Debug.unityLogger.logHandler = logs;
            EditorApplication.s_EditModeSession = true;
            try
            {
                EditorApplication.LockReloadAssemblies();
                Assert.True(EditorApplication.TryDeferReload(false));
                // The real deferred reload: in an Edit-mode session a warning, no reload (no
                // beforeAssemblyReload and no native restart request, which a test has no host for).
                EditorApplication.UnlockReloadAssemblies();
                Assert.Equal(0, before);
                var entry = Assert.Single(logs.Entries);
                Assert.Equal(LogType.Warning, entry.Item1);
                Assert.Contains("Edit-mode session", entry.Item2);
            }
            finally
            {
                EditorApplication.s_EditModeSession = session;
                Debug.unityLogger.logHandler = handler;
                AssemblyReloadEvents.beforeAssemblyReload -= raised;
            }
        }

        [Fact]
        public void RequestScriptReloadHonorsLocksAssetEditingAndUnmeasuredFallback()
        {
            var handler = Debug.unityLogger.logHandler;
            var logs = new Logs();
            bool session = EditorApplication.s_EditModeSession;
            int before = 0;
            AssemblyReloadEvents.AssemblyReloadCallback raised = () => before++;
            AssemblyReloadEvents.beforeAssemblyReload += raised;
            Debug.unityLogger.logHandler = logs;
            EditorApplication.s_EditModeSession = false;
            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    EditorApplication.ClearScriptReloadRequest();
                    Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal("none", EditorApplication.ProcessScriptReload());

                    // Main-thread enforcement.
                    var mainThreadField = typeof(Unbound.Runtime.PlayerLoopDriver).GetField("s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                    int prevMainThread = (int)mainThreadField.GetValue(null);
                    mainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
                    try
                    {
                        Exception workerEx = null;
                        Exception queryEx = null;
                        var worker = new System.Threading.Thread(() =>
                        {
                            try { EditorUtility.RequestScriptReload(); }
                            catch (Exception ex) { workerEx = ex; }
                            try { UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested(); }
                            catch (Exception ex) { queryEx = ex; }
                        });
                        worker.Start();
                        worker.Join();
                        Assert.IsType<UnityException>(workerEx);
                        Assert.Contains("RequestScriptReload can only be called from the main thread.", workerEx.Message);
                        Assert.IsType<UnityException>(queryEx);
                        Assert.Contains("IsScriptReloadRequested can only be called from the main thread.", queryEx.Message);
                        Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    }
                    finally
                    {
                        mainThreadField.SetValue(null, prevMainThread);
                    }

                    // Nested locks keep IsScriptReloadRequested true until unlocked; unlocking does not
                    // synchronously fire beforeAssemblyReload.
                    EditorApplication.LockReloadAssemblies();
                    EditorApplication.LockReloadAssemblies();
                    EditorUtility.RequestScriptReload();
                    Assert.True(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal("locked", EditorApplication.ProcessScriptReload());
                    Assert.True(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal(0, before);

                    EditorApplication.UnlockReloadAssemblies();
                    Assert.Equal("locked", EditorApplication.ProcessScriptReload());
                    EditorApplication.UnlockReloadAssemblies();
                    Assert.Equal(0, before);
                    Assert.True(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());

                    // Next tick processes the reload and raises beforeAssemblyReload once.
                    Assert.Equal("restart-required", EditorApplication.ProcessScriptReload());
                    Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal(1, before);

                    // StartAssetEditing blocks and clears the request with Unity's exact error message.
                    AssetDatabase.StartAssetEditing();
                    try
                    {
                        EditorUtility.RequestScriptReload();
                        Assert.True(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                        Assert.Equal("blocked-by-editing", EditorApplication.ProcessScriptReload());
                        Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                        Assert.Equal(1, before);
                        var entry = Assert.Single(logs.Entries);
                        Assert.Equal(LogType.Error, entry.Item1);
                        Assert.Contains("asset database editing is started", entry.Item2);
                    }
                    finally
                    {
                        AssetDatabase.StopAssetEditing();
                    }

                    // Edit-mode sessions warn and do not reload.
                    logs.Entries.Clear();
                    EditorApplication.s_EditModeSession = true;
                    EditorUtility.RequestScriptReload();
                    Assert.Equal("edit-mode-ignored", EditorApplication.ProcessScriptReload());
                    Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal(1, before);
                    Assert.Single(logs.Entries);
                    Assert.Equal(LogType.Warning, logs.Entries[0].Item1);
                    EditorApplication.s_EditModeSession = false;

                    // A quitting session clears the flag without firing beforeAssemblyReload or restarting.
                    var quitField = typeof(Unbound.Runtime.PlayerLoopDriver).GetField("s_QuitRequested", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                    bool prevQuit = (bool)quitField.GetValue(null);
                    quitField.SetValue(null, true);
                    try
                    {
                        EditorUtility.RequestScriptReload();
                        Assert.Equal("quitting", EditorApplication.ProcessScriptReload());
                        Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                        Assert.Equal(1, before);
                    }
                    finally
                    {
                        quitField.SetValue(null, prevQuit);
                    }

                    // EditStartupDomainReload.ClearDomainState clears any startup reload request so
                    // it cannot leak into the reloaded Play domain.
                    EditorUtility.RequestScriptReload();
                    Assert.True(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    EditStartupDomainReload.ClearDomainState(null);
                    Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Equal("none", EditorApplication.ProcessScriptReload());
                }

                // Unmeasured release families keep the ignored stub and return false (even off main thread).
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    Unbound.Runtime.Stubs.Forget("EditorUtility.RequestScriptReload");
                    EditorUtility.RequestScriptReload();
                    Assert.False(UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested());
                    Assert.Contains(Unbound.Runtime.Stubs.HitReport(), h => h.Key == "EditorUtility.RequestScriptReload" && h.Value > 0);

                    var mainThreadField = typeof(Unbound.Runtime.PlayerLoopDriver).GetField("s_MainThreadId", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic);
                    int prevMainThread = (int)mainThreadField.GetValue(null);
                    mainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
                    try
                    {
                        Exception workerEx = null;
                        bool workerQuery = true;
                        var worker = new System.Threading.Thread(() =>
                        {
                            try
                            {
                                EditorUtility.RequestScriptReload();
                                workerQuery = UnityEditorInternal.InternalEditorUtility.IsScriptReloadRequested();
                            }
                            catch (Exception ex) { workerEx = ex; }
                        });
                        worker.Start();
                        worker.Join();
                        Assert.Null(workerEx);
                        Assert.False(workerQuery);
                    }
                    finally
                    {
                        mainThreadField.SetValue(null, prevMainThread);
                        Unbound.Runtime.Stubs.Forget("EditorUtility.RequestScriptReload");
                    }
                }
            }
            finally
            {
                EditorApplication.ClearScriptReloadRequest();
                EditorApplication.s_EditModeSession = session;
                Debug.unityLogger.logHandler = handler;
                AssemblyReloadEvents.beforeAssemblyReload -= raised;
            }
        }
    }
}
