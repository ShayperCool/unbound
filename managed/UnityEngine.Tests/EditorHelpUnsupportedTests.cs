using System;
using System.IO;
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
        public void UnsupportedHelpersMatchRetailProfileAndEdgeCases()
        {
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

            // Real symlink divergent control for Unsupported.ResolveSymlinks
            var symDir = Path.Combine(Path.GetTempPath(), "unbound-unsup-sym-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(symDir);
            try
            {
                var targetFile = Path.Combine(symDir, "target.txt");
                var linkFile = Path.Combine(symDir, "link.txt");
                File.WriteAllText(targetFile, "hi");
                File.CreateSymbolicLink(linkFile, targetFile);
                var resolved = Unsupported.ResolveSymlinks(linkFile);
                Assert.NotEqual(linkFile, resolved);
                Assert.Equal("target.txt", Path.GetFileName(resolved));
                Assert.Equal("hi", File.ReadAllText(resolved));
                Assert.Equal(targetFile, Unsupported.ResolveSymlinks(targetFile));
                Assert.Equal("", Unsupported.ResolveSymlinks(""));
            }
            finally
            {
                try { Directory.Delete(symDir, true); } catch { }
            }

            var go = new GameObject("NonPersistent");
            var so = ScriptableObject.CreateInstance<PlainScriptAsset>();
            try
            {
                Assert.False(Unsupported.IsDestroyScriptableObject(so));
                Assert.Throws<ArgumentNullException>(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(null));
                var ex = Assert.Throws<ArgumentException>(() => Unsupported.GetLocalIdentifierInFileForPersistentObject(go));
                Assert.Equal("Input object must be persistent", ex.Message);
#pragma warning disable 618
                Assert.Equal(0, Unsupported.GetLocalIdentifierInFile(go.GetInstanceID()));
                Assert.Equal(0, Unsupported.GetLocalIdentifierInFile(0));
#pragma warning restore 618
                var rs = Unsupported.GetRenderSettings();
                Assert.NotNull(rs);
                Assert.IsType<RenderSettings>(rs);
            }
            finally
            {
                Object.DestroyImmediate(so);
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
        public void AssetPreviewGetMiniTypeThumbnailMatchesMeasuredAndUnmeasuredContracts()
        {
            if (Compat.EditorTitlebarMeasured)
            {
                Assert.Null(AssetPreview.GetMiniTypeThumbnail((Type)null));
                Assert.Null(AssetPreview.GetMiniTypeThumbnail(typeof(int)));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnail(typeof(Camera)));
                Assert.NotNull(AssetPreview.GetMiniTypeThumbnail(typeof(Transform)));
                var scriptIcon = AssetPreview.GetMiniTypeThumbnail(typeof(PlainScriptBehaviour));
                var soIcon = AssetPreview.GetMiniTypeThumbnail(typeof(ScriptableObject));
                Assert.NotNull(scriptIcon);
                Assert.NotNull(soIcon);
                Assert.Contains("DefaultAsset Icon", scriptIcon.name);
                Assert.Contains("DefaultAsset Icon", soIcon.name);
            }

            using var unmeasured = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.Null(AssetPreview.GetMiniTypeThumbnail(typeof(Camera)));
        }
    }
}
