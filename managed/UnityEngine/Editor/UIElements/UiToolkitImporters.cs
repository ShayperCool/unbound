using System.IO;
using Unbound.UIElements;
using UnityEditor.AssetImporters;
using UnityEngine;
using UnityEngine.UIElements;

namespace UnityEditor.UIElements.StyleSheets
{
    /// <summary>
    /// Built-in Editor ScriptedImporter for <c>.uss</c> style sheets (Unity 6000.0.71f1:
    /// <c>tests/projects/importerpick</c>, <c>tests/projects/scenesave</c> <c>label-metas</c>,
    /// <c>tests/projects/uitkimporters</c>). Unbound imports <c>.uss</c> files through
    /// <see cref="UiImporters"/> and exposes this importer class and its <see cref="disableValidation"/>
    /// setting for <see cref="AssetImporter.GetAtPath"/>, <see cref="AssetDatabase"/> importer
    /// queries, <see cref="SerializedObject"/> editing, and <c>.meta</c> saves.
    /// </summary>
    [global::UnityEngine.@ExcludeFromPresetAttribute]
    [global::UnityEngine.@HelpURLAttribute("UIE-USS")]
    [global::UnityEditor.AssetImporters.@ScriptedImporterAttribute(12, "uss", 1100)]
    internal unsafe partial class StyleSheetImporter : global::UnityEditor.AssetImporters.ScriptedImporter
    {
        public bool disableValidation;
        internal bool isWhitelisted;

        public StyleSheetImporter() { }

        public override void OnImportAsset(global::UnityEditor.AssetImporters.AssetImportContext ctx)
        {
            if (ctx == null || string.IsNullOrEmpty(ctx.assetPath)) return;
            var file = AssetDatabase.FileOf(ctx.assetPath);
            if (string.IsNullOrEmpty(file) || !File.Exists(file)) return;
            var sheet = ScriptableObject.CreateInstance<StyleSheet>();
            var importer = new UssImporter(ctx.assetPath)
            {
                validate = !disableValidation,
                resolveAsset = AssetPaths.LoadUrl,
                resolveImport = href => AssetPaths.LoadImport(ctx.assetPath, href),
            };
            importer.Import(sheet, File.ReadAllText(file));
            ctx.AddObjectToAsset("stylesheet", sheet);
            ctx.SetMainObject(sheet);
        }

        internal bool IsWhiteListed(global::UnityEditor.AssetImporters.AssetImportContext ctx) => isWhitelisted;
    }

    /// <summary>
    /// Built-in Editor ScriptedImporter for <c>.tss</c> theme style sheets (Unity 6000.0.71f1:
    /// <c>tests/projects/uitkimporters</c>).
    /// </summary>
    [global::UnityEngine.@ExcludeFromPresetAttribute]
    [global::UnityEngine.@HelpURLAttribute("UIE-tss")]
    [global::UnityEditor.AssetImporters.@ScriptedImporterAttribute(9, "tss", 1101)]
    internal unsafe partial class ThemeStyleSheetImporter : StyleSheetImporter
    {
        public ThemeStyleSheetImporter() { }

        public override void OnImportAsset(global::UnityEditor.AssetImporters.AssetImportContext ctx)
        {
            if (ctx == null || string.IsNullOrEmpty(ctx.assetPath)) return;
            var file = AssetDatabase.FileOf(ctx.assetPath);
            if (string.IsNullOrEmpty(file) || !File.Exists(file)) return;
            var sheet = ScriptableObject.CreateInstance<ThemeStyleSheet>();
            var importer = new UssImporter(ctx.assetPath)
            {
                validate = !disableValidation,
                resolveAsset = AssetPaths.LoadUrl,
                resolveImport = href => AssetPaths.LoadImport(ctx.assetPath, href),
            };
            importer.Import(sheet, File.ReadAllText(file));
            ctx.AddObjectToAsset("stylesheet", sheet);
            ctx.SetMainObject(sheet);
        }
    }
}

namespace UnityEditor.UIElements
{
    /// <summary>
    /// Built-in Editor ScriptedImporter for <c>.uxml</c> visual tree assets (Unity 6000.0.71f1:
    /// <c>tests/projects/uitkimporters</c>).
    /// </summary>
    [global::UnityEngine.@ExcludeFromPresetAttribute]
    [global::UnityEngine.@HelpURLAttribute("UIE-VisualTree-landing")]
    [global::UnityEditor.AssetImporters.@ScriptedImporterAttribute(22, "uxml", 1102)]
    internal unsafe partial class UIElementsViewImporter : global::UnityEditor.AssetImporters.ScriptedImporter
    {
        public UIElementsViewImporter() { }

        public override void OnImportAsset(global::UnityEditor.AssetImporters.AssetImportContext args)
        {
            if (args == null || string.IsNullOrEmpty(args.assetPath)) return;
            var file = AssetDatabase.FileOf(args.assetPath);
            if (string.IsNullOrEmpty(file) || !File.Exists(file)) return;
            var asset = ScriptableObject.CreateInstance<VisualTreeAsset>();
            UxmlImporter.Import(args.assetPath, File.ReadAllText(file), asset);
            args.AddObjectToAsset("uxml", asset);
            args.SetMainObject(asset);
        }
    }
}
