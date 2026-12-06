using System;
using System.Collections.Generic;
using System.Globalization;
using UnityEngine;
using UnityEngine.UIElements;

// UXML <Columns>/<Column> and <SortColumnDescriptions>/<SortColumnDescription> instantiation for
// MultiColumnListView and MultiColumnTreeView. Documented (Unity 6000.0 Manual "MultiColumnListView",
// "MultiColumnTreeView"; Scripting API Columns, Column, SortColumnDescriptions,
// SortColumnDescription): column collection settings (primary-column-name, stretch-mode,
// reorderable, resizable, resize-preview), per-column attributes (name, title, width, min-width,
// max-width, visible, stretchable, sortable, resizable, optional, binding-path, header-template,
// cell-template), and sort descriptions (column-name, column-index, direction).
// Matches the Unity 6000.0.71f1 Editor, tests/projects/uitkmacoscontext (uxml profile):
//   - only the first <Columns> and first <SortColumnDescriptions> child are applied; duplicate
//     collection warnings and missing/empty column template URL warnings are emitted during import
//     (not on clone), while whitespace-only and wrong-type template URLs are silent;
//   - sortColumnDescriptions is assigned before columns (so columns with Count > 0 initializes the
//     view controller with the sort descriptions already in place);
//   - omitted attributes keep each object's constructor defaults; present invalid values overwrite
//     with the type's parsed default (0px for Length, false for bool, 0 for int, 0 for enum);
//   - header-template and cell-template resolve <Template> aliases first, then asset references,
//     setting both the template property and makeHeader/makeCell when non-null;
//   - mismatched child tags under <Columns>/<SortColumnDescriptions> are skipped.
namespace Unbound.UIElements
{
    internal static class UxmlMultiColumn
    {
        const string k_MultipleUxmlObjectsWarning =
            "Multiple UxmlObjects Found for UxmlObjectReference Field {0}. Only the first UxmlObject will be used in the current configuration. If you intend to use multiple UxmlObjects, it is recommended to convert the field into a list.";

        internal static bool IsMultiColumnObjectType(Type type) =>
            type != null && (typeof(Columns).IsAssignableFrom(type)
                || typeof(Column).IsAssignableFrom(type)
                || typeof(SortColumnDescriptions).IsAssignableFrom(type)
                || typeof(SortColumnDescription).IsAssignableFrom(type));

        /// <summary>Validates multi-column UXML objects during import: duplicate collection children
        /// warn once per non-list reference field on the view, and missing or explicitly empty
        /// column template URLs warn at import time (whitespace-only and wrong-type URLs stay
        /// silent).</summary>
        internal static void ValidateOnImport(VisualTreeAsset asset, UxmlNode node)
        {
            if (node == null) return;
            var elemType = UxmlBuilder.ResolveElementType(node);
            if (elemType != null && (typeof(MultiColumnListView).IsAssignableFrom(elemType)
                || typeof(MultiColumnTreeView).IsAssignableFrom(elemType)))
            {
                ValidateDuplicateUxmlObjects(node);
            }
            else if (UxmlBuilder.UxmlObjectType(node) is Type objType && typeof(Column).IsAssignableFrom(objType))
            {
                ValidateColumnTemplates(asset, node);
            }
            for (int i = 0; i < node.Children.Count; i++)
                ValidateOnImport(asset, node.Children[i]);
        }

        static void ValidateDuplicateUxmlObjects(UxmlNode node)
        {
            if (node.Children.Count < 2) return;
            HashSet<string> seen = null;
            string firstDuplicate = null;
            for (int i = 0; i < node.Children.Count; i++)
            {
                var child = node.Children[i];
                if (UxmlBuilder.UxmlObjectType(child) == null) continue;
                var typeName = UxmlBuilder.TypeName(child);
                seen ??= new HashSet<string>(StringComparer.Ordinal);
                if (!seen.Add(typeName))
                {
                    firstDuplicate = typeName;
                    break;
                }
            }
            if (firstDuplicate == null) return;
            var message = string.Format(k_MultipleUxmlObjectsWarning, firstDuplicate);
            Debug.LogWarning(message);
            Debug.LogWarning(message);
        }

        static string NormalizePath(string path)
        {
            if (string.IsNullOrEmpty(path)) return string.Empty;
            var parts = new List<string>();
            foreach (var part in path.Replace('\\', '/').Split('/'))
            {
                if (part == "..") { if (parts.Count > 0) parts.RemoveAt(parts.Count - 1); }
                else if (part != "." && part.Length > 0) parts.Add(part);
            }
            return string.Join("/", parts);
        }

        static bool IsSelfReference(VisualTreeAsset asset, string value)
        {
            if (asset == null || string.IsNullOrEmpty(asset.m_UaAssetPath) || string.IsNullOrWhiteSpace(value))
                return false;
            var selfPath = NormalizePath(asset.m_UaAssetPath);
            var resolved = AssetPaths.Resolve(selfPath, value.Trim(), out var guid, out _, out _);
            string selfGuid = null;
            try { selfGuid = Unbound.Runtime.AssetDatabaseRuntime.InfoByPath(selfPath)?.Guid; }
            catch (Exception) { }
            // Resolve the GUID first (path is only a hint when GUID resolves to an asset).
            if (!string.IsNullOrEmpty(guid))
            {
                if (!string.IsNullOrEmpty(selfGuid) && string.Equals(selfGuid, guid, StringComparison.OrdinalIgnoreCase))
                    return true;
                try
                {
                    var targetInfo = Unbound.Runtime.AssetDatabaseRuntime.Info(guid);
                    if (!string.IsNullOrEmpty(targetInfo?.Guid))
                        return false;
                }
                catch (Exception) { }
            }
            var resolvedPath = NormalizePath(resolved);
            return !string.IsNullOrEmpty(resolvedPath)
                && string.Equals(resolvedPath, selfPath, StringComparison.OrdinalIgnoreCase);
        }

        static bool HasDotSegment(string path)
        {
            if (string.IsNullOrEmpty(path)) return false;
            foreach (var part in path.Replace('\\', '/').Split('/'))
                if (part == "." || part == "..") return true;
            return false;
        }

        static string NormalizeProjectUrl(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return value;
            var trimmed = value.Trim();
            const string projectPrefix = "project://database/";
            if (!trimmed.StartsWith(projectPrefix, StringComparison.Ordinal)) return value;
            int suffixStart = trimmed.IndexOfAny(new[] { '?', '#' });
            string rawPath = suffixStart >= 0
                ? trimmed.Substring(projectPrefix.Length, suffixStart - projectPrefix.Length)
                : trimmed.Substring(projectPrefix.Length);
            if (!HasDotSegment(rawPath)) return value;
            string suffix = suffixStart >= 0 ? trimmed.Substring(suffixStart) : string.Empty;
            return projectPrefix + NormalizePath(rawPath) + suffix;
        }

        static bool IsRootRelativeDotPath(string value, out string normalizedPath)
        {
            normalizedPath = null;
            if (string.IsNullOrWhiteSpace(value)) return false;
            var trimmed = value.Trim();
            if (!trimmed.StartsWith("/", StringComparison.Ordinal)) return false;
            int suffixStart = trimmed.IndexOfAny(new[] { '?', '#' });
            if (suffixStart >= 0 && trimmed.IndexOf("guid=", suffixStart, StringComparison.Ordinal) >= 0)
                return false;
            string rawPath = suffixStart >= 0 ? trimmed.Substring(1, suffixStart - 1) : trimmed.Substring(1);
            if (!HasDotSegment(rawPath)) return false;
            normalizedPath = NormalizePath(rawPath);
            return true;
        }

        static void ValidateColumnTemplates(VisualTreeAsset asset, UxmlNode node)
        {
            for (int i = 0; i < node.Attributes.Count; i++)
            {
                var a = node.Attributes[i];
                if (a.Key != "header-template" && a.Key != "cell-template") continue;
                if (a.Value.Length == 0)
                {
                    Debug.LogWarning($" ({node.Line},{node.Column}): Semantic - The specified URL is empty or invalid : ''");
                    asset.importedWithWarnings = true;
                    continue;
                }
                if (string.IsNullOrWhiteSpace(a.Value)) continue;
                if (asset.ResolveTemplate(a.Value) != null) continue;
                var normalizedUrl = NormalizeProjectUrl(a.Value);
                if (IsSelfReference(asset, normalizedUrl)) continue;
                if (IsRootRelativeDotPath(normalizedUrl, out var rootDotPath))
                {
                    // Root-relative URLs with `.` or `..` segments do not load from AssetDatabase,
                    // but stay silent on import when the normalized project path exists on disk.
                    var dotStatus = UxmlAttributeValues.ResolveReference("project://database/" + rootDotPath, typeof(VisualTreeAsset), asset, out _);
                    if (dotStatus == UxmlAttributeValues.Reference.Missing)
                    {
                        UxmlAttributeValues.ReportUrl(node, a.Key, a.Value, asset);
                        asset.importedWithWarnings = true;
                    }
                    continue;
                }
                var status = UxmlAttributeValues.ResolveReference(normalizedUrl, typeof(VisualTreeAsset), asset, out _);
                if (status == UxmlAttributeValues.Reference.Missing)
                {
                    UxmlAttributeValues.ReportUrl(node, a.Key, normalizedUrl, asset);
                    asset.importedWithWarnings = true;
                }
            }
        }

        internal static void Apply(VisualTreeAsset asset, VisualElement element, UxmlNode node)
        {
            if (node.Children.Count == 0) return;
            UxmlNode columnsNode = null;
            Type columnsType = null;
            UxmlNode sortNode = null;
            Type sortType = null;
            for (int i = 0; i < node.Children.Count; i++)
            {
                var child = node.Children[i];
                var type = UxmlBuilder.UxmlObjectType(child);
                if (type == null || type.IsAbstract) continue;
                if (columnsNode == null && typeof(Columns).IsAssignableFrom(type))
                {
                    columnsNode = child;
                    columnsType = type;
                }
                else if (sortNode == null && typeof(SortColumnDescriptions).IsAssignableFrom(type))
                {
                    sortNode = child;
                    sortType = type;
                }
            }
            if (sortNode != null)
            {
                var descriptions = ReadSortColumnDescriptions(sortNode, sortType);
                if (element is MultiColumnListView mlv) mlv.UaSetSortColumnDescriptionsFromUxml(descriptions);
                else if (element is MultiColumnTreeView mtv) mtv.UaSetSortColumnDescriptionsFromUxml(descriptions);
            }
            if (columnsNode != null)
            {
                var columns = ReadColumns(asset, columnsNode, columnsType);
                if (element is MultiColumnListView mlv) mlv.UaSetColumnsFromUxml(columns);
                else if (element is MultiColumnTreeView mtv) mtv.UaSetColumnsFromUxml(columns);
            }
        }

        static Columns ReadColumns(VisualTreeAsset asset, UxmlNode node, Type type)
        {
            var columns = type == typeof(Columns) ? new Columns() : (Columns)Activator.CreateInstance(type, true);
            for (int i = 0; i < node.Attributes.Count; i++)
            {
                var a = node.Attributes[i];
                switch (a.Key)
                {
                    case "primary-column-name":
                        columns.primaryColumnName = a.Value;
                        break;
                    case "stretch-mode":
                        columns.stretchMode = ParseEnumOrDefault<Columns.StretchMode>(a.Value);
                        break;
                    case "reorderable":
                        columns.reorderable = ParseBool(a.Value);
                        break;
                    case "resizable":
                        columns.resizable = ParseBool(a.Value);
                        break;
                    case "resize-preview":
                        columns.resizePreview = ParseBool(a.Value);
                        break;
                }
            }
            for (int i = 0; i < node.Children.Count; i++)
            {
                var child = node.Children[i];
                var childType = UxmlBuilder.UxmlObjectType(child);
                if (childType == null || childType.IsAbstract || !typeof(Column).IsAssignableFrom(childType)) continue;
                columns.Add(ReadColumn(asset, child, childType));
            }
            return columns;
        }

        static Column ReadColumn(VisualTreeAsset asset, UxmlNode node, Type type)
        {
            var col = type == typeof(Column) ? new Column() : (Column)Activator.CreateInstance(type, true);
            for (int i = 0; i < node.Attributes.Count; i++)
            {
                var a = node.Attributes[i];
                switch (a.Key)
                {
                    case "name":
                        col.name = a.Value;
                        break;
                    case "title":
                        col.title = a.Value;
                        break;
                    case "visible":
                        col.visible = ParseBool(a.Value);
                        break;
                    case "width":
                        col.width = Length.ParseString(a.Value);
                        break;
                    case "min-width":
                        col.minWidth = Length.ParseString(a.Value);
                        break;
                    case "max-width":
                        col.maxWidth = Length.ParseString(a.Value);
                        break;
                    case "sortable":
                        col.sortable = ParseBool(a.Value);
                        break;
                    case "stretchable":
                        col.stretchable = ParseBool(a.Value);
                        break;
                    case "optional":
                        col.optional = ParseBool(a.Value);
                        break;
                    case "resizable":
                        col.resizable = ParseBool(a.Value);
                        break;
                    case "binding-path":
                        col.bindingPath = a.Value;
                        break;
                    case "header-template":
                    {
                        var tpl = ResolveTemplate(asset, a.Value);
                        if (tpl != null)
                        {
                            col.headerTemplate = tpl;
                            col.makeHeader = () => tpl.Instantiate();
                        }
                        break;
                    }
                    case "cell-template":
                    {
                        var tpl = ResolveTemplate(asset, a.Value);
                        if (tpl != null)
                        {
                            col.cellTemplate = tpl;
                            col.makeCell = () => tpl.Instantiate();
                        }
                        break;
                    }
                }
            }
            return col;
        }

        static SortColumnDescriptions ReadSortColumnDescriptions(UxmlNode node, Type type)
        {
            var descriptions = type == typeof(SortColumnDescriptions)
                ? new SortColumnDescriptions()
                : (SortColumnDescriptions)Activator.CreateInstance(type, true);
            for (int i = 0; i < node.Children.Count; i++)
            {
                var child = node.Children[i];
                var childType = UxmlBuilder.UxmlObjectType(child);
                if (childType == null || childType.IsAbstract || !typeof(SortColumnDescription).IsAssignableFrom(childType)) continue;
                descriptions.Add(ReadSortColumnDescription(child, childType));
            }
            return descriptions;
        }

        static SortColumnDescription ReadSortColumnDescription(UxmlNode node, Type type)
        {
            var desc = type == typeof(SortColumnDescription)
                ? new SortColumnDescription()
                : (SortColumnDescription)Activator.CreateInstance(type, true);
            for (int i = 0; i < node.Attributes.Count; i++)
            {
                var a = node.Attributes[i];
                switch (a.Key)
                {
                    case "column-name":
                        desc.columnName = a.Value;
                        break;
                    case "column-index":
                        desc.columnIndex = ParseInt(a.Value);
                        break;
                    case "direction":
                        desc.direction = ParseEnumOrDefault<SortDirection>(a.Value);
                        break;
                }
            }
            return desc;
        }

        static VisualTreeAsset ResolveTemplate(VisualTreeAsset asset, string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return null;
            var template = asset?.ResolveTemplate(value);
            if (template != null) return ReferenceEquals(template, asset) ? null : template;
            var normalizedUrl = NormalizeProjectUrl(value);
            if (IsSelfReference(asset, normalizedUrl)) return null;
            if (IsRootRelativeDotPath(normalizedUrl, out _)) return null;
            if (UxmlAttributeValues.ResolveReference(normalizedUrl, typeof(VisualTreeAsset), asset, out var obj)
                == UxmlAttributeValues.Reference.Found && obj is VisualTreeAsset resolved)
                return ReferenceEquals(resolved, asset) ? null : resolved;
            return null;
        }

        static bool ParseBool(string value) => bool.TryParse(value, out var result) && result;

        static int ParseInt(string value) =>
            int.TryParse(value, NumberStyles.Integer, CultureInfo.InvariantCulture, out var result) ? result : 0;

        static T ParseEnumOrDefault<T>(string value) where T : struct, Enum =>
            Enum.TryParse<T>(value, ignoreCase: true, out var result) ? result : default;
    }
}
