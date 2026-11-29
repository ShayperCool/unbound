using UnityEditor.AssetImporters;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Which importer imports a file whose .meta names a ScriptedImporter (Unity 6000.0.71f1 Editor,
    /// tests/projects/importselfload): the named one when it lists the file's extension among those it
    /// imports, or when the .meta sets an importer override; else the extension's own. The attribute's
    /// constructors are Unity's (Modules/AssetPipelineEditor/Public/ScriptedImporter.cs).
    /// </summary>
    [Collection("EditorState")]
    public sealed class ScriptedImporterSelectionTests
    {
        [ScriptedImporter(1, "gen")]
        sealed class GenImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [ScriptedImporter(2, new[] { ".over" }, new[] { "ovr2" }, 7)]
        sealed class OverImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [ScriptedImporter(1, new[] { "dup", "only1" }, new[] { "ovr2", "gen" })]
        sealed class DupOneImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [ScriptedImporter(1, new[] { ".dup", "" })]
        sealed class DupTwoImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [ScriptedImporter(1, "json")]
        sealed class JsonImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        sealed class NoAttributeImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [Fact]
        public void TheAttributeKeepsItsExtensionsOverridesAndQueueOffset()
        {
            var attribute = (ScriptedImporterAttribute)typeof(OverImporter).GetCustomAttributes(typeof(ScriptedImporterAttribute), false)[0];
            Assert.Equal(2, attribute.version);
            Assert.Equal(new[] { ".over" }, attribute.fileExtensions);
            Assert.Equal(new[] { "ovr2" }, attribute.overrideFileExtensions);
            Assert.Equal(7, attribute.importQueuePriority);
            var single = new ScriptedImporterAttribute(3, "gen");
            Assert.Equal(new[] { "gen" }, single.fileExtensions);
            Assert.Null(single.overrideFileExtensions);
        }

        /// <summary>An extension two importers declare is rejected for both, with the error Unity's
        /// ScriptedImporter.RegisterScriptedImporters logs (its published C#); an override extension
        /// is no default; a plug-in's importer is listed apart.</summary>
        [Fact]
        public void AnExtensionTwoImportersDeclareIsRejectedForBoth()
        {
            var selection = ScriptedImports.Select(
                new[] { typeof(DupTwoImporter), typeof(GenImporter), typeof(DupOneImporter), typeof(OverImporter) },
                type => type != typeof(OverImporter));
            Assert.Equal(new[] { "gen", "only1" }, Sorted(selection.ByExtension.Keys));
            Assert.Equal(typeof(GenImporter), selection.ByExtension["gen"]);
            Assert.Equal(typeof(DupOneImporter), selection.ByExtension["only1"]);
            Assert.Equal(new[] { "dup" }, Sorted(selection.Rejected));
            var error = Assert.Single(selection.Errors);
            var module = typeof(DupOneImporter).Module.FullyQualifiedName;
            Assert.Equal("Multiple scripted importers are targeting the extension 'dup' and have all been rejected: "
                + $"{typeof(DupOneImporter).FullName} (assembly: {module}), {typeof(DupTwoImporter).FullName} (assembly: {module}) ", error);
            // OverImporter is a plug-in's here: its default extension apart, its overrides not offered.
            Assert.Equal(typeof(OverImporter), Assert.Single(selection.Plugin).Value);
            Assert.Equal("over", Assert.Single(selection.Plugin).Key);
            Assert.Equal(new[] { "gen", "ovr2" }, Sorted(selection.Overrides.Keys));
            Assert.Equal(new[] { typeof(DupOneImporter) }, selection.Overrides["ovr2"]);
        }

        /// <summary>An extension Unity imports natively that a project's importer declares stays the
        /// native importer's ("Scripted importers can't handle a file extension that Unity already
        /// natively handles", Unity 6000.0 Manual, ScriptedImporters), unless an override is set.</summary>
        [Fact]
        public void ANativeExtensionAnImporterDeclaresIsNotImportedByIt()
        {
            Assert.True(ScriptedImports.ImportsAsset(typeof(JsonImporter), "Assets/Data/a.json", overridden: false));
            ScriptedImports.SetNativeDeclared(new[] { "json" });
            try
            {
                Assert.False(ScriptedImports.ImportsAsset(typeof(JsonImporter), "Assets/Data/a.JSON", overridden: false));
                Assert.True(ScriptedImports.ImportsAsset(typeof(JsonImporter), "Assets/Data/a.json", overridden: true));
                Assert.True(ScriptedImports.ImportsAsset(typeof(GenImporter), "Assets/Data/Thing.gen", overridden: false));
            }
            finally
            {
                ScriptedImports.SetNativeDeclared(System.Array.Empty<string>());
            }
        }

        /// <summary>The Editor's own SpeedTree9Importer is one of the declarers: a project's importer
        /// declaring `.st9` too is rejected with it.</summary>
        [Fact]
        public void TheEditorsOwnImporterCollidesWithAProjectsOne()
        {
            var types = ScriptedImports.ImporterTypes(new[] { typeof(St9Importer).Assembly });
            Assert.Contains(typeof(UnityEditor.SpeedTree.Importer.SpeedTree9Importer), types);
            Assert.Contains(typeof(St9Importer), types);
            Assert.DoesNotContain(typeof(NoAttributeImporter), types);
            var selection = ScriptedImports.Select(types, type => type.Assembly == typeof(St9Importer).Assembly);
            Assert.Contains("st9", selection.Rejected);
            Assert.False(selection.ByExtension.ContainsKey("st9"));
            Assert.Contains(selection.Errors, e => e.StartsWith("Multiple scripted importers are targeting the extension 'st9' and have all been rejected: ", System.StringComparison.Ordinal));
        }

        [ScriptedImporter(1, "st9")]
        sealed class St9Importer : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        static string[] Sorted(System.Collections.Generic.IEnumerable<string> keys)
        {
            var list = new System.Collections.Generic.List<string>(keys);
            list.Sort(System.StringComparer.Ordinal);
            return list.ToArray();
        }

        [Fact]
        public void AnImporterImportsTheExtensionsItListsOrAnOverride()
        {
            Assert.True(ScriptedImports.ImportsAsset(typeof(GenImporter), "Assets/Data/Thing.gen", overridden: false));
            Assert.True(ScriptedImports.ImportsAsset(typeof(GenImporter), "Assets/Data/THING.GEN", overridden: false));
            Assert.False(ScriptedImports.ImportsAsset(typeof(GenImporter), "Assets/Data/Mismatch.json", overridden: false));
            // A listed extension with its dot, and an override extension without an override set.
            Assert.True(ScriptedImports.ImportsAsset(typeof(OverImporter), "Assets/Data/Own.over", overridden: false));
            Assert.False(ScriptedImports.ImportsAsset(typeof(OverImporter), "Assets/Data/Override.ovr2", overridden: false));
            Assert.True(ScriptedImports.ImportsAsset(typeof(OverImporter), "Assets/Data/Override.ovr2", overridden: true));
            // A class that cannot be judged keeps the .meta's importer.
            Assert.True(ScriptedImports.ImportsAsset((System.Type)null, "Assets/Data/Mismatch.json", overridden: false));
            Assert.True(ScriptedImports.ImportsAsset(typeof(NoAttributeImporter), "Assets/Data/Mismatch.json", overridden: false));
            // Another release keeps the .meta's importer (unmeasured).
            using (TestRelease.Pin(TestRelease.Unmeasured))
                Assert.True(ScriptedImports.ImportsAsset(typeof(GenImporter), "Assets/Data/Mismatch.json", overridden: false));
        }

        [Fact]
        public void BuiltinUiToolkitImportersResolveSelectAndSerializeFreshSections()
        {
            const string builtinGuid = "0000000000000000e000000000000000";
            var styleType = typeof(UnityEditor.UIElements.StyleSheets.StyleSheetImporter);
            var themeType = typeof(UnityEditor.UIElements.StyleSheets.ThemeStyleSheetImporter);
            var viewType = typeof(UnityEditor.UIElements.UIElementsViewImporter);

            using (TestRelease.Pin(TestRelease.Measured))
            {
                Assert.Equal(styleType, EngineScripts.Resolve(builtinGuid, 12385));
                Assert.Equal(themeType, EngineScripts.Resolve(builtinGuid, 12388));
                Assert.Equal(viewType, EngineScripts.Resolve(builtinGuid, 13804));

                Assert.Equal((builtinGuid, 12385L, 0), ScriptedImports.ScriptOf(styleType));
                Assert.Equal((builtinGuid, 12388L, 0), ScriptedImports.ScriptOf(themeType));
                Assert.Equal((builtinGuid, 13804L, 0), ScriptedImports.ScriptOf(viewType));

                Assert.Equal(styleType, ScriptedImports.ForExtension("Assets/Data/Style.uss"));
                Assert.Equal(themeType, ScriptedImports.ForExtension("Assets/Data/Theme.TSS"));
                Assert.Equal(viewType, ScriptedImports.ForExtension("Assets/Data/View.uxml"));

                var ussSection = ScriptedImports.FreshSection(styleType);
                Assert.Contains("script: {fileID: 12385, guid: 0000000000000000e000000000000000, type: 0}", ussSection);
                Assert.Contains("disableValidation: 0", ussSection);

                var tssSection = ScriptedImports.FreshSection(themeType);
                Assert.Contains("script: {fileID: 12388, guid: 0000000000000000e000000000000000, type: 0}", tssSection);
                Assert.Contains("disableValidation: 0", tssSection);

                var uxmlSection = ScriptedImports.FreshSection(viewType);
                Assert.Contains("script: {fileID: 13804, guid: 0000000000000000e000000000000000, type: 0}", uxmlSection);
                Assert.DoesNotContain("disableValidation", uxmlSection);
            }

            // Unmeasured release family does not expose the 6000.0 UI Toolkit ScriptedImporter resolution or selection.
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Assert.Null(EngineScripts.Resolve(builtinGuid, 12385));
                Assert.Null(EngineScripts.Resolve(builtinGuid, 12388));
                Assert.Null(EngineScripts.Resolve(builtinGuid, 13804));
                Assert.Null(ScriptedImports.ForExtension("Assets/Data/Style.uss"));
                Assert.Null(ScriptedImports.ScriptOf(styleType));
            }
        }

        [Fact]
        public void UssImporterDisableValidationSuppressesPropertyWarnings()
        {
            var prevData = UnityEditor.UnityInstallInfo.DataPath;
            string data = null;
            foreach (var candidate in new[]
            {
                System.IO.Path.Combine(System.Environment.GetFolderPath(System.Environment.SpecialFolder.UserProfile), "Unity/Hub/Editor/6000.0.71f1/Editor/Data"),
                "/Applications/Unity/Hub/Editor/6000.0.71f1/Unity.app/Contents",
            })
                if (System.IO.File.Exists(System.IO.Path.Combine(candidate, "Managed/UnityEngine/UnityEngine.UIElementsModule.dll"))) { data = candidate; break; }
            if (data == null) return;

            var warnings = new System.Collections.Generic.List<string>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new WarningCapture(warnings);
            try
            {
                UnityEditor.UnityInstallInfo.DataPath = data;
                UnityEngine.UIElements.StyleSheets.UssValidation.Reset();
                using var release = TestRelease.Pin(TestRelease.Measured);

                var sheet1 = ScriptableObject.CreateInstance<UnityEngine.UIElements.StyleSheet>();
                new Unbound.UIElements.UssImporter("Assets/Test.uss").Import(sheet1, ".a { width: bogus; }\n");
                Assert.NotEmpty(warnings);

                warnings.Clear();
                var sheet2 = ScriptableObject.CreateInstance<UnityEngine.UIElements.StyleSheet>();
                new Unbound.UIElements.UssImporter("Assets/Test.uss") { validate = false }.Import(sheet2, ".a { width: bogus; }\n");
                Assert.Empty(warnings);

                Object.DestroyImmediate(sheet1);
                Object.DestroyImmediate(sheet2);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                UnityEditor.UnityInstallInfo.DataPath = prevData;
                UnityEngine.UIElements.StyleSheets.UssValidation.Reset();
            }
        }

        [Fact]
        public void UssImporterAdoptReplacesContentAndPreservesDefaultFlag()
        {
            var imported = ScriptableObject.CreateInstance<UnityEngine.UIElements.StyleSheet>();
            imported.isDefaultStyleSheet = true;
            var kept = ScriptableObject.CreateInstance<UnityEngine.UIElements.StyleSheet>();
            var copy = ScriptableObject.CreateInstance<UnityEngine.UIElements.StyleSheet>();
            try
            {
                new Unbound.UIElements.UssImporter("Assets/Test.uss").Import(kept, ".a { width: 10px; }\n");
                kept.isDefaultStyleSheet = true;

                // Flattening a fresh non-default copy that @imports a default sheet must not clear the imported sheet's default flag.
                new Unbound.UIElements.UssImporter("Assets/Test.uss") { resolveImport = _ => imported }
                    .Import(copy, "@import \"Base.uss\";\n.b { width: 42px; }\n");
                Assert.True(imported.isDefaultStyleSheet);
                int expectedHash = copy.contentHash;
                Assert.NotEqual(0, expectedHash);

                Unbound.UIElements.UssImporter.Adopt(kept, copy, "Assets/Test.uss", changed: false);
                Assert.True(kept.isDefaultStyleSheet);
                Assert.True(imported.isDefaultStyleSheet);
                Assert.Equal(expectedHash, kept.contentHash);
                Assert.Single(kept.rules);
                Assert.Equal("width", kept.rules[0].properties[0].name);
            }
            finally
            {
                Object.DestroyImmediate(imported);
                Object.DestroyImmediate(kept);
                Object.DestroyImmediate(copy);
            }
        }

        sealed class WarningCapture : ILogHandler
        {
            readonly System.Collections.Generic.List<string> m_Warnings;
            internal WarningCapture(System.Collections.Generic.List<string> warnings) => m_Warnings = warnings;
            public void LogException(System.Exception exception, Object context) { }
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
            {
                if (logType == LogType.Warning)
                    m_Warnings.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
            }
        }

        [ScriptedImporter(1, "uss")]
        sealed class ProjectUssImporter : ScriptedImporter
        {
            public override void OnImportAsset(AssetImportContext ctx) { }
        }

        [Fact]
        public void BuiltinStyleSheetImporterCollidesWithAProjectUssImporter()
        {
            var types = ScriptedImports.ImporterTypes(new[] { typeof(ProjectUssImporter).Assembly });
            Assert.Contains(typeof(UnityEditor.UIElements.StyleSheets.StyleSheetImporter), types);
            Assert.Contains(typeof(UnityEditor.UIElements.StyleSheets.ThemeStyleSheetImporter), types);
            Assert.Contains(typeof(UnityEditor.UIElements.UIElementsViewImporter), types);
            var selection = ScriptedImports.Select(types, type => type.Assembly == typeof(ProjectUssImporter).Assembly);
            Assert.Contains("uss", selection.Rejected);
            Assert.False(selection.ByExtension.ContainsKey("uss"));

            using (TestRelease.Pin(TestRelease.Measured))
            {
                ScriptedImports.SetRejected(selection.Rejected);
                try
                {
                    Assert.Null(ScriptedImports.ForExtension("Assets/Data/Style.uss"));
                    Assert.False(ScriptedImports.ImportsAsset(typeof(UnityEditor.UIElements.StyleSheets.StyleSheetImporter), "Assets/Data/Style.uss", overridden: false));
                    Assert.True(ScriptedImports.ImportsAsset(typeof(UnityEditor.UIElements.StyleSheets.StyleSheetImporter), "Assets/Data/Style.uss", overridden: true));
                }
                finally
                {
                    ScriptedImports.SetRejected(System.Array.Empty<string>());
                }
            }
        }
    }
}
