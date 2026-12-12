using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class StartupCompileRestartTests
    {
        [Fact]
        public void PendingStartupCompileAbortsBeforePlayModeWithDisableDomainReload()
        {
            bool prevEnabled = EditorSettings.enterPlayModeOptionsEnabled;
            var prevOptions = EditorSettings.enterPlayModeOptions;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevEditSession = EditorApplication.s_EditModeSession;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            var prevOverride = Native.CallOverride;
            var events = new List<string>();
            string capturedSessionState = null;
            bool pending = false;

            AssemblyReloadEvents.AssemblyReloadCallback onAfter = () =>
            {
                events.Add("afterAssemblyReload");
                SessionState.SetString("StartupCompileKey", "saved-value");
                pending = true;
            };
            AssemblyReloadEvents.AssemblyReloadCallback onBefore = () => events.Add("beforeAssemblyReload");
            Action<PlayModeStateChange> onPlayState = s => events.Add("playState:" + s);

            AssemblyReloadEvents.afterAssemblyReload += onAfter;
            AssemblyReloadEvents.beforeAssemblyReload += onBefore;
            EditorApplication.playModeStateChanged += onPlayState;
            SessionState.ClearAll();
            try
            {
                EditorApplication.s_EditModeSession = false;
                EditorSession.InteractiveEditMode = false;
                EditorSettings.enterPlayModeOptionsEnabled = true;
                EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                EditorSession.IsPlaying = true;

                Native.CallOverride = (method, request) => method switch
                {
                    "has-pending-compile-request" => pending ? "{\"pending\":true,\"canRestart\":true}" : "{\"pending\":false,\"canRestart\":true}",
                    "request-startup-compile-restart" => CaptureRestart(request, out capturedSessionState),
                    _ => null,
                };

                EditorInitialization.BeforePlayMode();

                Assert.False(EditorSession.IsPlaying);
                Assert.Contains("afterAssemblyReload", events);
                Assert.Contains("beforeAssemblyReload", events);
                Assert.DoesNotContain("playState:ExitingEditMode", events);
                Assert.NotNull(capturedSessionState);
                Assert.Contains("StartupCompileKey", capturedSessionState);
                Assert.Contains("saved-value", capturedSessionState);
            }
            finally
            {
                Native.CallOverride = prevOverride;
                AssemblyReloadEvents.afterAssemblyReload -= onAfter;
                AssemblyReloadEvents.beforeAssemblyReload -= onBefore;
                EditorApplication.playModeStateChanged -= onPlayState;
                EditorSession.IsPlaying = prevPlaying;
                EditorApplication.s_EditModeSession = prevEditSession;
                EditorSession.InteractiveEditMode = prevInteractive;
                EditorSettings.enterPlayModeOptionsEnabled = prevEnabled;
                EditorSettings.enterPlayModeOptions = prevOptions;
                SessionState.ClearAll();
            }
        }

        [Fact]
        public void PendingStartupCompileAbortsBeforePlayModeWithDomainReloadEnabled()
        {
            bool prevEnabled = EditorSettings.enterPlayModeOptionsEnabled;
            var prevOptions = EditorSettings.enterPlayModeOptions;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevEditSession = EditorApplication.s_EditModeSession;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            var prevOverride = Native.CallOverride;
            var events = new List<string>();
            int restartCalls = 0;

            AssemblyReloadEvents.AssemblyReloadCallback onBefore = () => events.Add("beforeAssemblyReload");
            Action<PlayModeStateChange> onPlayState = s => events.Add("playState:" + s);

            AssemblyReloadEvents.beforeAssemblyReload += onBefore;
            EditorApplication.playModeStateChanged += onPlayState;
            try
            {
                EditorApplication.s_EditModeSession = false;
                EditorSession.InteractiveEditMode = false;
                EditorSettings.enterPlayModeOptionsEnabled = false;
                EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.None;
                EditorSession.IsPlaying = true;

                Native.CallOverride = (method, _) => method switch
                {
                    "has-pending-compile-request" => "{\"pending\":true,\"canRestart\":true}",
                    "request-startup-compile-restart" => (++restartCalls > 0) ? "{\"restarting\":true}" : "{\"restarting\":false}",
                    _ => null,
                };

                EditorInitialization.BeforePlayMode();

                Assert.Equal(1, restartCalls);
                Assert.False(EditorSession.IsPlaying);
                Assert.Contains("beforeAssemblyReload", events);
                Assert.DoesNotContain("playState:ExitingEditMode", events);
            }
            finally
            {
                Native.CallOverride = prevOverride;
                AssemblyReloadEvents.beforeAssemblyReload -= onBefore;
                EditorApplication.playModeStateChanged -= onPlayState;
                EditorSession.IsPlaying = prevPlaying;
                EditorApplication.s_EditModeSession = prevEditSession;
                EditorSession.InteractiveEditMode = prevInteractive;
                EditorSettings.enterPlayModeOptionsEnabled = prevEnabled;
                EditorSettings.enterPlayModeOptions = prevOptions;
            }
        }

        [Fact]
        public void StartupCompileRestartRespectsCapEditSessionAndReloadLocks()
        {
            bool prevEnabled = EditorSettings.enterPlayModeOptionsEnabled;
            var prevOptions = EditorSettings.enterPlayModeOptions;
            bool prevPlaying = EditorSession.IsPlaying;
            bool prevEditSession = EditorApplication.s_EditModeSession;
            bool prevInteractive = EditorSession.InteractiveEditMode;
            var prevOverride = Native.CallOverride;
            int restartCalls = 0;

            try
            {
                EditorApplication.s_EditModeSession = false;
                EditorSession.InteractiveEditMode = false;
                EditorSettings.enterPlayModeOptionsEnabled = true;
                EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;

                // Control 1: relaunch cap reached (canRestart=false) drains the native compile
                // request without raising beforeAssemblyReload and proceeds into Play mode.
                int beforeReloads = 0;
                bool cappedPending = true;
                AssemblyReloadEvents.AssemblyReloadCallback onBefore = () => beforeReloads++;
                AssemblyReloadEvents.beforeAssemblyReload += onBefore;
                try
                {
                    Native.CallOverride = (method, _) =>
                    {
                        if (method == "has-pending-compile-request")
                            return cappedPending ? "{\"pending\":true,\"canRestart\":false}" : "{\"pending\":false,\"canRestart\":false}";
                        if (method == "request-startup-compile-restart")
                        {
                            restartCalls++;
                            cappedPending = false;
                            return "{\"restarting\":false}";
                        }
                        return null;
                    };
                    EditorSession.IsPlaying = true;
                    EditorInitialization.BeforePlayMode();
                    Assert.False(cappedPending);
                    Assert.Equal(1, restartCalls);
                    Assert.Equal(0, beforeReloads);
                    Assert.True(EditorSession.IsPlaying);
                }
                finally
                {
                    AssemblyReloadEvents.beforeAssemblyReload -= onBefore;
                }
                restartCalls = 0;

                // Control 2: reload lock held prevents startup abort.
                Native.CallOverride = (method, _) => method switch
                {
                    "has-pending-compile-request" => "{\"pending\":true,\"canRestart\":true}",
                    "request-startup-compile-restart" => (++restartCalls > 0) ? "{\"restarting\":true}" : "{\"restarting\":false}",
                    _ => null,
                };
                EditorApplication.LockReloadAssemblies();
                try
                {
                    EditorSession.IsPlaying = true;
                    EditorInitialization.BeforePlayMode();
                    Assert.Equal(0, restartCalls);
                    Assert.True(EditorSession.IsPlaying);
                }
                finally
                {
                    EditorApplication.UnlockReloadAssemblies();
                }

                // Control 3: Edit-mode session never triggers startup compile abort.
                EditorApplication.s_EditModeSession = true;
                EditorSession.IsPlaying = true;
                EditorInitialization.BeforePlayMode();
                Assert.Equal(0, restartCalls);
                Assert.True(EditorSession.IsPlaying);
            }
            finally
            {
                Native.CallOverride = prevOverride;
                EditorSession.IsPlaying = prevPlaying;
                EditorApplication.s_EditModeSession = prevEditSession;
                EditorSession.InteractiveEditMode = prevInteractive;
                EditorSettings.enterPlayModeOptionsEnabled = prevEnabled;
                EditorSettings.enterPlayModeOptions = prevOptions;
            }
        }

        static string CaptureRestart(string request, out string sessionState)
        {
            sessionState = request;
            return "{\"restarting\":true}";
        }
    }
}
