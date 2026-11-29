using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using Unbound.Runtime;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public class EditorHelpUnsupportedTests
    {
        [HelpURL("https://example.com/unit-test-help")]
        sealed class CustomUrlBehaviour : MonoBehaviour { }

        [HelpURL("ManualTopicUnitTest")]
        sealed class CustomTopicBehaviour : MonoBehaviour { }

        [HelpURL("https://example.com/dispatched-target")]
        sealed class DispatchedPayload { }

        [HelpURL("https://example.com/default-dispatch", nameof(m_Payload))]
        sealed class DispatchedBehaviour : MonoBehaviour
        {
#pragma warning disable CS0414
            DispatchedPayload m_Payload = new DispatchedPayload();
#pragma warning restore CS0414
        }

        sealed class PlainScriptBehaviour : MonoBehaviour { }
        sealed class PlainScriptAsset : ScriptableObject { }
        sealed class DerivedImage : UnityEngine.UI.Image { }
        sealed class DerivedSignal : UnityEngine.Timeline.SignalAsset { }
        sealed class DerivedStyleSheet : UnityEngine.UIElements.StyleSheet { }
        sealed class DerivedRenderPipelineAsset : UnityEngine.Rendering.RenderPipelineAsset
        {
            protected override UnityEngine.Rendering.RenderPipeline CreatePipeline() => null;
        }

        sealed class DestroyCallbackAsset : ScriptableObject
        {
            public bool InOnDisable;
            public bool InOnDestroy;
            void OnDisable() => InOnDisable = Unsupported.IsDestroyScriptableObject(this);
            void OnDestroy() => InOnDestroy = Unsupported.IsDestroyScriptableObject(this);
        }

        public class NestedOuter
        {
            public class NestedInner
            {
                public class NestedDeep { }
            }
        }

        static int StubHits(string member) =>
            Stubs.HitReport().FirstOrDefault(h => h.Key == member).Value;

        [Fact]
        public void HelpURLAttributeStoresFieldsAndDispatchingCtor()
        {
            var plain = new HelpURLAttribute("https://example.com/a");
            Assert.Equal("https://example.com/a", plain.URL);
            Assert.Equal("https://example.com/a", plain.m_Url);
            Assert.False(plain.m_Dispatcher);
            Assert.Equal("", plain.m_DispatchingFieldName);

            var dispatched = new HelpURLAttribute("https://example.com/default", "m_Target");
            Assert.Equal("https://example.com/default", dispatched.URL);
            Assert.Equal("https://example.com/default", dispatched.m_Url);
            Assert.True(dispatched.m_Dispatcher);
            Assert.Equal("m_Target", dispatched.m_DispatchingFieldName);

            var emptyField = new HelpURLAttribute("https://example.com/default", "");
            Assert.False(emptyField.m_Dispatcher);
        }

        [Fact]
        public void InternalEditorUtilityGetUnityVersionMatchesReleaseDigitsAndRevision()
        {
            var v = InternalEditorUtility.GetUnityVersion();
            var digits = new Version(InternalEditorUtility.GetUnityVersionDigits());
            Assert.Equal(digits.Major, v.Major);
            Assert.Equal(digits.Minor, v.Minor);
            Assert.Equal(digits.Build, v.Build);
            Assert.Equal(InternalEditorUtility.GetUnityRevision(), v.Revision);
        }

        [Fact]
        public void HelpUrlLookupRedirectionAndReleaseNotesWork()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var savedXdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
            var tmpCache = Path.Combine(Path.GetTempPath(), "unbound-help-test-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmpCache);
            var savedServer = Help.docRedirectionServer;
            var savedBase = Help.baseDocumentationUrl;
            var go = new GameObject("HelpUnit");
            var so = ScriptableObject.CreateInstance<PlainScriptAsset>();
            try
            {
                Environment.SetEnvironmentVariable("XDG_CACHE_HOME", tmpCache);
                Help.docRedirectionServer = Help.DocRedirectionServer.PublicRedirect;

                var cam = go.AddComponent<Camera>();
                var customUrl = go.AddComponent<CustomUrlBehaviour>();
                var customTopic = go.AddComponent<CustomTopicBehaviour>();
                var dispatched = go.AddComponent<DispatchedBehaviour>();
                var plain = go.AddComponent<PlainScriptBehaviour>();

                var v = InternalEditorUtility.GetUnityVersion();
                var majMin = $"{v.Major}.{v.Minor}";

                Assert.Equal("https://docs-redirects.unity.com", Help.baseDocumentationUrl);
                Assert.Equal("#third-party-notices", Help.k_ThirdPartyBookMark);
                Assert.Equal("", Help.GetHelpURLForObject(null));
                Assert.Equal("https://example.com/unit-test-help", Help.GetHelpURLForObject(customUrl));
                Assert.Equal($"https://docs-redirects.unity.com/ManualTopicUnitTest?version={majMin}", Help.GetHelpURLForObject(customTopic));
                Assert.Equal("https://example.com/dispatched-target", Help.GetHelpURLForObject(dispatched));
                Assert.Equal($"https://docs-redirects.unity.com/class-Camera?version={majMin}", Help.GetHelpURLForObject(cam));
                Assert.Equal($"https://docs-redirects.unity.com/script-PlainScriptBehaviour?version={majMin}", Help.GetHelpURLForObject(plain));
                Assert.Equal($"https://docs-redirects.unity.com/class-PlainScriptAsset?version={majMin}", Help.GetHelpURLForObject(so));

                Assert.Equal("class-Camera", Help.HelpFileNameForObject(cam));
                Assert.Equal("script-PlainScriptBehaviour", Help.HelpFileNameForObject(plain));
                Assert.Equal("Camera", Help.GetNiceHelpNameForObject(cam));
                Assert.Equal("PlainScriptBehaviour", Help.GetNiceHelpNameForObject(plain));

                Assert.Equal($"https://docs-redirects.unity.com/?section=manual&version={majMin}",
                    Help.FindHelpNamed("file:///unity/Manual/index.html"));
                Assert.Equal($"https://docs-redirects.unity.com/?section=api&version={majMin}",
                    Help.FindHelpNamed("file:///unity/ScriptReference/index.html"));
                Assert.Equal("https://example.com/raw", Help.FindHelpNamed("https://example.com/raw"));

                Assert.Equal("https://unity3d.com/unity/whats-new/6000.0.71", Help.GetReleaseNotesUrl("6000.0.71", "6000.0.71f1"));
                Assert.Equal("https://unity3d.com/unity/alpha/6000.1.0a5", Help.GetReleaseNotesUrl("6000.1.0", "6000.1.0a5.1234"));
                Assert.Equal("https://unity3d.com/unity/beta/6000.1.0b2", Help.GetReleaseNotesUrl("6000.1.0", "6000.1.0b2.99"));
                Assert.Equal("https://unity3d.com/unity/beta/6000.1.0b2", Help.GetReleaseNotesUrl("6000.1.0", "6000.1.0b2"));

                // Local redirect manifest round-trip and defaultToMonoBehaviour divergent control
                var docsDir = Path.Combine(tmpCache, "local-docs");
                Directory.CreateDirectory(Path.Combine(docsDir, "Manual"));
                Directory.CreateDirectory(Path.Combine(docsDir, "ScriptReference"));
                var targetHtml = Path.Combine(docsDir, "Manual", "RedirectedPage.html");
                var mbHtml = Path.Combine(docsDir, "ScriptReference", "MonoBehaviour.html");
                File.WriteAllText(targetHtml, "<html></html>");
                File.WriteAllText(mbHtml, "<html></html>");
                File.WriteAllText(Path.Combine(docsDir, "redirect.json"),
                    "{\"redirects\":{\"OldTopic\":\"Manual/RedirectedPage\"}}");
                Help.baseDocumentationUrl = docsDir;
                string topic = "OldTopic";
                Assert.True(Help.TryRedirect(ref topic));
                Assert.Equal("Manual/RedirectedPage", topic);
                Assert.Equal(Path.Combine(docsDir, "Manual/RedirectedPage.html"), Help.FindHelpNamed("OldTopic"));
                Assert.Equal(Path.Combine(docsDir, "ScriptReference/MonoBehaviour.html"), Help.GetHelpURLForObject(plain, true));
                Assert.Equal("", Help.GetHelpURLForObject(plain, false));
                Assert.True(Help.HasHelpForObject(plain, true));
                Assert.False(Help.HasHelpForObject(plain, false));
                Assert.Equal("MonoBehaviour", Help.GetNiceHelpNameForObject(plain, true));
                Assert.Equal("PlainScriptBehaviour", Help.GetNiceHelpNameForObject(plain, false));
            }
            finally
            {
                Help.docRedirectionServer = savedServer;
                Help.baseDocumentationUrl = savedBase;
                Help.ClearCache();
                Environment.SetEnvironmentVariable("XDG_CACHE_HOME", savedXdg);
                Object.DestroyImmediate(so);
                Object.DestroyImmediate(go);
                try { Directory.Delete(tmpCache, true); } catch { }
            }
        }

        [Fact]
        public void HelpBrowserOpeningMethodsRouteThroughDesktopOpener()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            var savedXdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
            var savedOpener = Environment.GetEnvironmentVariable("UNBOUND_OPEN_URL");
            var tmpDir = Path.Combine(Path.GetTempPath(), "unbound-help-open-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmpDir);
            var savedServer = Help.docRedirectionServer;
            var savedBase = Help.baseDocumentationUrl;
            var go = new GameObject("HelpBrowse");
            try
            {
                Environment.SetEnvironmentVariable("XDG_CACHE_HOME", tmpDir);
                var logPath = Path.Combine(tmpDir, "opened.log");
                var scriptPath = Path.Combine(tmpDir, "record-url.sh");
                File.WriteAllText(scriptPath, $"#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"{logPath}\"\n");
                var chmodPsi = new ProcessStartInfo("/bin/chmod") { UseShellExecute = false };
                chmodPsi.ArgumentList.Add("+x");
                chmodPsi.ArgumentList.Add(scriptPath);
                using (var chmod = Process.Start(chmodPsi))
                    chmod?.WaitForExit();
                Environment.SetEnvironmentVariable("UNBOUND_OPEN_URL", scriptPath);
                Help.docRedirectionServer = Help.DocRedirectionServer.PublicRedirect;

                string WaitNext(int index)
                {
                    for (int i = 0; i < 200; i++)
                    {
                        if (File.Exists(logPath))
                        {
                            var lines = File.ReadAllLines(logPath);
                            if (lines.Length > index) return lines[index];
                        }
                        Thread.Sleep(15);
                    }
                    var finalLines = File.Exists(logPath) ? File.ReadAllLines(logPath) : Array.Empty<string>();
                    throw new Xunit.Sdk.XunitException($"Expected at least {index + 1} opened URLs, got {finalLines.Length}");
                }

                // 1. BrowseURL: empty/null are no-ops, absolute URL passed verbatim, non-URI prefixed with file://
                Help.BrowseURL("");
                Help.BrowseURL(null);
                Help.BrowseURL("https://example.com/direct");
                Assert.Equal("https://example.com/direct", WaitNext(0));
                Help.BrowseURL("/tmp/local-help.html");
                Assert.Equal("file:///tmp/local-help.html", WaitNext(1));

                // 2. ShowHelpForObject
                var custom = go.AddComponent<CustomUrlBehaviour>();
                Help.ShowHelpForObject(null);
                Help.ShowHelpForObject(custom);
                Assert.Equal("https://example.com/unit-test-help", WaitNext(2));

                // 3. ShowHelpPage & ShowNamedHelp (with anchor on online URI)
                Help.ShowHelpPage("file:///unity/Manual/index.html#sec");
                Assert.Equal("https://docs-redirects.unity.com/?section=manual&version=6000.0#sec", WaitNext(3));
                Help.ShowNamedHelp("file:///unity/ScriptReference/index.html");
                Assert.Equal("https://docs-redirects.unity.com/?section=api&version=6000.0", WaitNext(4));

                // 4. OpenReleaseNotes & OpenThirdPartyNotices
                Help.OpenReleaseNotes();
                Assert.Equal("https://unity3d.com/unity/whats-new/6000.0.71", WaitNext(5));
                Help.OpenThirdPartyNotices();
                Assert.Equal("https://unity3d.com/unity/whats-new/6000.0.71#third-party-notices", WaitNext(6));

                // 5. ShowHelpPage with local file + anchor (prepends file://)
                var docsDir = Path.Combine(tmpDir, "docs");
                Directory.CreateDirectory(Path.Combine(docsDir, "Manual"));
                var localPage = Path.Combine(docsDir, "Manual", "Page.html");
                File.WriteAllText(localPage, "<html></html>");
                Help.baseDocumentationUrl = docsDir;
                Help.ShowHelpPage("file:///unity/Manual/Page.html#top");
                Assert.Equal($"file://{localPage}#top", WaitNext(7));
                Assert.Equal(8, File.ReadAllLines(logPath).Length);

                // 6. EditorGUI.DrawHelpButton click path (MouseDown + MouseUp on the header help button:
                //    DrawPresetButton takes [200, 216] for a Component, placing DrawHelpButton at [180, 196]).
                var headerRect = new Rect(200, 0, 16, 16);
                var clickPos = new Vector2(188, 8);
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 0;
                void SendHeaderEvent(EventType type)
                {
                    var prev = Event.current;
                    Event.current = new Event { type = type, mousePosition = clickPos, button = 0, clickCount = 1 };
                    GUIUtility.BeginGUI(0, 777, 0);
                    try { EditorGUIUtility.DrawEditorHeaderItems(headerRect, new Object[] { custom }, 4); }
                    finally
                    {
                        GUIUtility.EndGUI(0);
                        Event.current = prev;
                    }
                }
                SendHeaderEvent(EventType.MouseDown);
                SendHeaderEvent(EventType.MouseUp);
                GUIUtility.hotControl = 0;
                GUIUtility.keyboardControl = 0;
                Assert.Equal("https://example.com/unit-test-help", WaitNext(8));
                Assert.Equal(9, File.ReadAllLines(logPath).Length);
            }
            finally
            {
                Help.docRedirectionServer = savedServer;
                Help.baseDocumentationUrl = savedBase;
                Help.ClearCache();
                Environment.SetEnvironmentVariable("UNBOUND_OPEN_URL", savedOpener);
                Environment.SetEnvironmentVariable("XDG_CACHE_HOME", savedXdg);
                Object.DestroyImmediate(go);
                try { Directory.Delete(tmpDir, true); } catch { }
            }
        }

        [Fact]
        public void UnsupportedHelpersMatchRetailProfileAndEdgeCases()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Assert.False(Unsupported.IsDeveloperMode());
            Assert.False(Unsupported.IsDeveloperBuild());
            Assert.False(Unsupported.IsSourceBuild());
            Assert.False(Unsupported.IsSourceBuild(true));
            Assert.False(Unsupported.IsSourceBuild(false));
            Assert.False(Unsupported.IsBleedingEdgeBuild());
            Assert.True(Unsupported.IsNativeCodeBuiltInReleaseMode());

            var savedReg = Unsupported.IsRegistryValidationDisabled;
            try
            {
                Unsupported.IsRegistryValidationDisabled = true;
                Assert.False(Unsupported.IsRegistryValidationDisabled);
            }
            finally
            {
                Unsupported.IsRegistryValidationDisabled = savedReg;
            }

            Assert.Equal(typeof(Transform), Unsupported.GetTypeFromFullName("UnityEngine.Transform"));
            Assert.Equal(typeof(Editor), Unsupported.GetTypeFromFullName("UnityEditor.Editor"));
            Assert.Equal(typeof(int), Unsupported.GetTypeFromFullName("System.Int32"));
            Assert.Equal(typeof(NestedOuter.NestedInner),
                Unsupported.GetTypeFromFullName(typeof(NestedOuter).FullName.Replace('+', '/') + "/NestedInner"));
            Assert.Equal(typeof(NestedOuter.NestedInner.NestedDeep),
                Unsupported.GetTypeFromFullName(typeof(NestedOuter).FullName.Replace('+', '/') + "/NestedInner/NestedDeep"));
            Assert.Null(Unsupported.GetTypeFromFullName(typeof(NestedOuter.NestedInner).FullName));
            Assert.Null(Unsupported.GetTypeFromFullName("UnityEngine.Transform, UnityEngine.CoreModule"));
            Assert.Null(Unsupported.GetTypeFromFullName(null));
            Assert.Null(Unsupported.GetTypeFromFullName(""));
            Assert.Null(Unsupported.GetTypeFromFullName("No.Such.Type.Anywhere"));

            var niceNegZero = Unsupported.MakeNiceVector3(new Vector3(-0f, 89.99999f, -1e-6f));
            Assert.Equal(0, BitConverter.SingleToInt32Bits(niceNegZero.x));
            Assert.Equal(90f, niceNegZero.y);
            Assert.Equal(0f, niceNegZero.z);
            var niceBoundary = Unsupported.MakeNiceVector3(new Vector3(1e-5f, 89.9999f, 0.9999999f));
            Assert.Equal(1e-5f, niceBoundary.x);
            Assert.Equal(89.9999f, niceBoundary.y);
            Assert.Equal(1f, niceBoundary.z);
            Assert.False(Unsupported.IsHiddenFile(null));
            Assert.False(Unsupported.IsHiddenFile(""));
            Assert.False(Unsupported.IsHiddenFile(".dotfile"));
            Assert.False(Unsupported.IsHiddenFile("backup.txt~"));

            // Real symlink divergent control & macOS chflags hidden control
            var symDir = Path.Combine(Path.GetTempPath(), "unbound-unsup-sym-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(symDir);
            try
            {
                var targetFile = Path.Combine(symDir, "target.txt");
                var linkFile = Path.Combine(symDir, "link.txt");
                var dotFile = Path.Combine(symDir, ".dotfile");
                File.WriteAllText(targetFile, "hi");
                File.WriteAllText(dotFile, "dot");
                File.CreateSymbolicLink(linkFile, targetFile);
                var resolved = Unsupported.ResolveSymlinks(linkFile);
                Assert.NotEqual(linkFile, resolved);
                Assert.Equal("target.txt", Path.GetFileName(resolved));
                Assert.Equal("hi", File.ReadAllText(resolved));
                Assert.Equal(targetFile, Unsupported.ResolveSymlinks(targetFile));
                Assert.Equal("", Unsupported.ResolveSymlinks(""));

                Assert.False(Unsupported.IsHiddenFile(targetFile));
                Assert.False(Unsupported.IsHiddenFile(dotFile));
                if (OperatingSystem.IsMacOS())
                {
                    var hiddenFile = Path.Combine(symDir, "flag_hidden.txt");
                    File.WriteAllText(hiddenFile, "hidden");
                    var psi = new ProcessStartInfo("/usr/bin/chflags") { UseShellExecute = false };
                    psi.ArgumentList.Add("hidden");
                    psi.ArgumentList.Add(hiddenFile);
                    using (var proc = Process.Start(psi))
                        proc?.WaitForExit();
                    Assert.True(Unsupported.IsHiddenFile(hiddenFile));
                }
            }
            finally
            {
                try { Directory.Delete(symDir, true); } catch { }
            }

            var go = new GameObject("NonPersistent");
            var so = ScriptableObject.CreateInstance<DestroyCallbackAsset>();
            try
            {
                Assert.False(Unsupported.IsDestroyScriptableObject(so));
                Object.DestroyImmediate(so);
                Assert.True(so.InOnDisable);
                Assert.True(so.InOnDestroy);

                Assert.Throws<ArgumentNullException>(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(null));
                var ex = Assert.Throws<ArgumentException>(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(go));
                Assert.Equal("Input object must be persistent", ex.Message);
#pragma warning disable 618
                Assert.Equal(0, Unsupported.GetLocalIdentifierInFile(go.GetInstanceID()));
                Assert.Equal(0, Unsupported.GetLocalIdentifierInFile(0));
#pragma warning restore 618
                var rs1 = Unsupported.GetRenderSettings();
                var rs2 = Unsupported.GetRenderSettings();
                Assert.NotNull(rs1);
                Assert.IsType<RenderSettings>(rs1);
                Assert.Same(rs1, rs2);
                Assert.Equal("RenderSettings", rs1.name);
                Assert.Equal(HideFlags.None, rs1.hideFlags);
                Assert.False(EditorUtility.IsPersistent(rs1));
            }
            finally
            {
                if (so != null) Object.DestroyImmediate(so);
                Object.DestroyImmediate(go);
            }

            var savedFog = RenderSettings.fog;
            var savedDist = QualitySettings.shadowDistance;
            try
            {
                Unsupported.SetRenderSettingsUseFogNoDirty(!savedFog);
                Assert.Equal(!savedFog, RenderSettings.fog);
                Unsupported.SetQualitySettingsShadowDistanceTemporarily(77.5f);
                Assert.Equal(77.5f, QualitySettings.shadowDistance);
            }
            finally
            {
                Unsupported.SetRenderSettingsUseFogNoDirty(savedFog);
                Unsupported.SetQualitySettingsShadowDistanceTemporarily(savedDist);
            }
        }

        [Fact]
        public void AssetPreviewGetMiniTypeThumbnailMatchesNativeEngineOnlyRule()
        {
            using var _ = TestRelease.Pin(TestRelease.Measured);
            Assert.Null(AssetPreview.GetMiniTypeThumbnail((Type)null));
            Assert.Null(AssetPreview.GetMiniTypeThumbnail(typeof(int)));
            Assert.Null(AssetPreview.GetMiniTypeThumbnailFromType(null));
            Assert.Null(AssetPreview.GetMiniTypeThumbnailFromType(typeof(int)));

            var camIcon = AssetPreview.GetMiniTypeThumbnail(typeof(Camera));
            Assert.NotNull(camIcon);
            Assert.Same(camIcon, AssetPreview.GetMiniTypeThumbnail(typeof(Camera)));
            Assert.Same(camIcon, AssetPreview.GetMiniTypeThumbnailFromType(typeof(Camera)));
            Assert.NotNull(AssetPreview.GetMiniTypeThumbnail(typeof(Transform)));

            // Built-in concrete ScriptableObject/MonoBehaviour classes use their own icon.
            foreach (var (engineType, expectedFragment) in new (Type, string)[]
            {
                (typeof(GUISkin), "GUISkin Icon"),
                (typeof(UnityEngine.UIElements.UIDocument), "UIDocument Icon"),
                (typeof(UnityEngine.UIElements.StyleSheet), "StyleSheet Icon"),
                (typeof(UnityEngine.UIElements.ThemeStyleSheet), "ThemeStyleSheet Icon"),
                (typeof(UnityEngine.UIElements.VisualTreeAsset), "VisualTreeAsset Icon"),
                (typeof(UnityEngine.UIElements.PanelSettings), "PanelSettings Icon"),
                (typeof(UnityEditor.Build.Profile.BuildProfile), "BuildProfile Icon"),
            })
            {
                var icon = AssetPreview.GetMiniTypeThumbnail(engineType);
                Assert.NotNull(icon);
                Assert.Contains(expectedFragment, icon.name);
                Assert.Same(icon, AssetPreview.GetMiniTypeThumbnailFromType(engineType));
            }

            // Abstract engine SOs, engine SOs without icons, and non-engine scripts (even
            // subclassing StyleSheet/RenderPipelineAsset or in UnityEngine.UI/Timeline) fall back to DefaultAsset Icon.
            foreach (var scriptType in new[]
            {
                typeof(ScriptableObject),
                typeof(MonoBehaviour),
                typeof(ScriptableWizard),
                typeof(UnityEngine.Rendering.RenderPipelineAsset),
                typeof(DerivedRenderPipelineAsset),
                typeof(DerivedStyleSheet),
                typeof(PlainScriptBehaviour),
                typeof(PlainScriptAsset),
                typeof(UnityEngine.UI.Image),
                typeof(DerivedImage),
                typeof(UnityEngine.Timeline.SignalAsset),
                typeof(DerivedSignal),
            })
            {
                var icon = AssetPreview.GetMiniTypeThumbnail(scriptType);
                Assert.NotNull(icon);
                Assert.Contains("DefaultAsset Icon", icon.name);
                Assert.Same(icon, AssetPreview.GetMiniTypeThumbnailFromType(scriptType));
            }

            var thumbCaches = (System.Collections.Generic.Dictionary<Type, Texture2D>[])typeof(AssetPreview)
                .GetField("s_TypeThumbnails", System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)
                .GetValue(null);
            Assert.True(thumbCaches[0].Count > 0 || thumbCaches[1].Count > 0);
            AssetPreview.ClearTypeThumbnailCache();
            Assert.Empty(thumbCaches[0]);
            Assert.Empty(thumbCaches[1]);
            Assert.NotNull(AssetPreview.GetMiniTypeThumbnail(typeof(Camera)));
            Assert.True(thumbCaches[0].Count > 0 || thumbCaches[1].Count > 0);
        }

        [Fact]
        public void UnmeasuredReleaseReportsNotImplementedAcrossHelpUnsupportedAndAssetPreview()
        {
            using var _ = TestRelease.Pin(TestRelease.Unmeasured);
            var go = new GameObject("UnmeasuredCheck");
            var so = ScriptableObject.CreateInstance<PlainScriptAsset>();
            try
            {
                var cam = go.AddComponent<Camera>();

                // Help: all overloads agree and report Stubs.NotImplemented
                int hasHelp = StubHits("UnityEditor.Help.HasHelpForObject");
                int getUrl = StubHits("UnityEditor.Help.GetHelpURLForObject");
                int getNice = StubHits("UnityEditor.Help.GetNiceHelpNameForObject");
                int findNamed = StubHits("UnityEditor.Help.FindHelpNamed");
                int fileName = StubHits("UnityEditor.Help.HelpFileNameForObject");
                int relNotes = StubHits("UnityEditor.Help.GetReleaseNotesUrl");
                int browse = StubHits("UnityEditor.Help.BrowseURL");
                int showObj = StubHits("UnityEditor.Help.ShowHelpForObject");
                Assert.False(Help.HasHelpForObject(cam));
                Assert.False(Help.HasHelpForObject(cam, true));
                Assert.Equal(hasHelp + 2, StubHits("UnityEditor.Help.HasHelpForObject"));
                Assert.Null(Help.GetHelpURLForObject(cam));
                Assert.Null(Help.GetHelpURLForObject(cam, true));
                Assert.Equal(getUrl + 2, StubHits("UnityEditor.Help.GetHelpURLForObject"));
                Assert.Null(Help.GetNiceHelpNameForObject(cam));
                Assert.Equal(getNice + 1, StubHits("UnityEditor.Help.GetNiceHelpNameForObject"));
                Assert.Null(Help.FindHelpNamed("class-Camera"));
                Assert.Equal(findNamed + 1, StubHits("UnityEditor.Help.FindHelpNamed"));
                Assert.Null(Help.HelpFileNameForObject(cam));
                Assert.Equal(fileName + 1, StubHits("UnityEditor.Help.HelpFileNameForObject"));
                Assert.Null(Help.GetReleaseNotesUrl("6000.3.0", "6000.3.0f1"));
                Assert.Equal(relNotes + 1, StubHits("UnityEditor.Help.GetReleaseNotesUrl"));
                Help.BrowseURL("https://example.com");
                Assert.Equal(browse + 1, StubHits("UnityEditor.Help.BrowseURL"));
                Help.ShowHelpForObject(cam);
                Assert.Equal(showObj + 1, StubHits("UnityEditor.Help.ShowHelpForObject"));

                // AssetPreview
                int miniType = StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnail");
                int miniFrom = StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnailFromType");
                Assert.Null(AssetPreview.GetMiniTypeThumbnail(typeof(Camera)));
                Assert.Equal(miniType + 1, StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnail"));
                Assert.Null(AssetPreview.GetMiniTypeThumbnailFromType(typeof(Camera)));
                Assert.Equal(miniFrom + 1, StubHits("UnityEditor.AssetPreview.GetMiniTypeThumbnailFromType"));

                // Unsupported & RenderSettings.GetRenderSettings
                int isSource = StubHits("UnityEditor.Unsupported.IsSourceBuild");
                int isDestroy = StubHits("UnityEditor.Unsupported.IsDestroyScriptableObject");
                int getType = StubHits("UnityEditor.Unsupported.GetTypeFromFullName");
                int makeNice = StubHits("UnityEditor.Unsupported.MakeNiceVector3");
                int isHidden = StubHits("UnityEditor.Unsupported.IsHiddenFile");
                int getRs = StubHits("UnityEditor.Unsupported.GetRenderSettings");
                int coreRs = StubHits("UnityEngine.RenderSettings.GetRenderSettings");
                Assert.False(Unsupported.IsSourceBuild());
                Assert.Equal(isSource + 1, StubHits("UnityEditor.Unsupported.IsSourceBuild"));
                Assert.False(Unsupported.IsDestroyScriptableObject(so));
                Assert.Equal(isDestroy + 1, StubHits("UnityEditor.Unsupported.IsDestroyScriptableObject"));
                Assert.Null(Unsupported.GetTypeFromFullName("UnityEngine.Transform"));
                Assert.Equal(getType + 1, StubHits("UnityEditor.Unsupported.GetTypeFromFullName"));
                Assert.Equal(default(Vector3), Unsupported.MakeNiceVector3(new Vector3(1f, 2f, 3f)));
                Assert.Equal(makeNice + 1, StubHits("UnityEditor.Unsupported.MakeNiceVector3"));
                Assert.False(Unsupported.IsHiddenFile("Assets/a.txt"));
                Assert.Equal(isHidden + 1, StubHits("UnityEditor.Unsupported.IsHiddenFile"));
                Assert.Null(Unsupported.GetRenderSettings());
                Assert.Equal(getRs + 1, StubHits("UnityEditor.Unsupported.GetRenderSettings"));
                Assert.Null(RenderSettings.GetRenderSettings());
                Assert.Equal(coreRs + 1, StubHits("UnityEngine.RenderSettings.GetRenderSettings"));
            }
            finally
            {
                Object.DestroyImmediate(so);
                Object.DestroyImmediate(go);
            }
        }
    }
}
