using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEngine;
using UnityEngine.UIElements;
using Object = UnityEngine.Object;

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
//     (not on clone), while whitespace-only, wrong-type, self-referencing, and existing-on-disk
//     dot-segment URLs stay silent;
//   - sortColumnDescriptions is assigned before columns (so columns with Count > 0 initializes the
//     view controller with the sort descriptions already in place);
//   - omitted attributes keep each object's constructor defaults; present invalid values overwrite
//     with the type's parsed default (0px for Length, false for bool, 0 for int, 0 for enum);
//   - header-template and cell-template resolve <Template> aliases first, then project/root/relative
//     URI references via System.Uri/UriBuilder, setting both the template property and
//     makeHeader/makeCell when non-null;
//   - mismatched child tags under <Columns>/<SortColumnDescriptions> are skipped.
namespace Unbound.UIElements
{
    internal static class UxmlMultiColumn
    {
        const string k_MultipleUxmlObjectsWarning =
            "Multiple UxmlObjects Found for UxmlObjectReference Field {0}. Only the first UxmlObject will be used in the current configuration. If you intend to use multiple UxmlObjects, it is recommended to convert the field into a list.";

        static readonly Uri s_ProjectRootUri = new Uri("project://database/");

        internal static bool IsMultiColumnObjectType(Type type) =>
            type != null && (typeof(Columns).IsAssignableFrom(type)
                || typeof(Column).IsAssignableFrom(type)
                || typeof(SortColumnDescriptions).IsAssignableFrom(type)
                || typeof(SortColumnDescription).IsAssignableFrom(type));

        /// <summary>Validates multi-column UXML objects during import: duplicate collection children
        /// warn once per non-list reference field on the view, and missing or explicitly empty
        /// column template URLs warn at import time.</summary>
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

        readonly struct ParsedTemplateUri
        {
            public readonly bool Ok;
            public readonly bool InvalidLocation;
            public readonly bool InvalidScheme;
            public readonly string ErrorToken;
            public readonly string ProjectPath;
            public readonly string Guid;
            public readonly long FileId;
            public readonly bool HasGuid;
            public readonly bool HasFileId;
            public readonly bool HasType;
            public readonly string SubAsset;

            public bool HasAllReferenceParams => HasGuid && HasFileId && HasType;

            public ParsedTemplateUri(bool ok, bool invalidLocation, bool invalidScheme, string errorToken,
                string projectPath, string guid, long fileId, bool hasGuid, bool hasFileId, bool hasType, string subAsset)
            {
                Ok = ok;
                InvalidLocation = invalidLocation;
                InvalidScheme = invalidScheme;
                ErrorToken = errorToken;
                ProjectPath = projectPath;
                Guid = guid;
                FileId = fileId;
                HasGuid = hasGuid;
                HasFileId = hasFileId;
                HasType = hasType;
                SubAsset = subAsset;
            }
        }

        static ParsedTemplateUri ParseTemplateUri(string assetPath, string rawUrl)
        {
            if (string.IsNullOrEmpty(rawUrl))
                return new ParsedTemplateUri(false, true, false, "''", null, null, 0, false, false, false, null);

            string path = rawUrl;
            string subAsset = null;
            int hash = path.LastIndexOf('#');
            if (hash >= 0)
            {
                subAsset = Uri.UnescapeDataString(path.Substring(hash + 1));
                path = path.Substring(0, hash);
            }

            Uri uri;
            if (path.StartsWith("/", StringComparison.Ordinal))
            {
                try
                {
                    uri = new UriBuilder(s_ProjectRootUri.Scheme, string.Empty, 0, path).Uri;
                }
                catch (UriFormatException)
                {
                    return new ParsedTemplateUri(false, true, false, assetPath ?? rawUrl, null, null, 0, false, false, false, null);
                }
            }
            else if (Uri.TryCreate(path, UriKind.Absolute, out uri))
            {
                if (!string.Equals(uri.Scheme, s_ProjectRootUri.Scheme, StringComparison.OrdinalIgnoreCase))
                    return new ParsedTemplateUri(false, false, true, uri.Scheme, null, null, 0, false, false, false, null);
            }
            else
            {
                var baseUri = new Uri(s_ProjectRootUri, assetPath ?? string.Empty);
                if (!Uri.TryCreate(baseUri, path, out uri))
                    return new ParsedTemplateUri(false, true, false, assetPath ?? rawUrl, null, null, 0, false, false, false, null);
            }

            string projectPath = Uri.UnescapeDataString(uri.AbsolutePath);
            if (projectPath.StartsWith("/", StringComparison.Ordinal))
                projectPath = projectPath.Substring(1);

            string guid = null;
            long fileId = 0;
            bool hasGuid = false, hasFileId = false, hasType = false;
            string query = uri.Query;
            if (!string.IsNullOrEmpty(query) && query.Length > 1)
            {
                foreach (var pair in query.Substring(1).Split('&'))
                {
                    int eq = pair.IndexOf('=');
                    if (eq <= 0 || eq >= pair.Length - 1)
                    {
                        hasGuid = hasFileId = hasType = false;
                        guid = null;
                        fileId = 0;
                        break;
                    }
                    var k = pair.Substring(0, eq);
                    var v = pair.Substring(eq + 1);
                    if (k == "guid")
                    {
                        guid = v;
                        hasGuid = !string.IsNullOrEmpty(v);
                    }
                    else if (k == "fileID")
                    {
                        hasFileId = long.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out fileId);
                    }
                    else if (k == "type")
                    {
                        hasType = int.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out _);
                    }
                }
            }

            return new ParsedTemplateUri(true, false, false, null, projectPath, guid, fileId, hasGuid, hasFileId, hasType, subAsset);
        }

        static bool HasDotSegment(string path)
        {
            if (string.IsNullOrEmpty(path)) return false;
            foreach (var part in path.Replace('\\', '/').Split('/'))
                if (part == "." || part == "..") return true;
            return false;
        }

        static string CollapseSlashes(string path)
        {
            if (string.IsNullOrEmpty(path)) return string.Empty;
            var parts = new List<string>();
            foreach (var part in path.Replace('\\', '/').Split('/'))
                if (part.Length > 0) parts.Add(part);
            return string.Join("/", parts);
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

        static Unbound.Runtime.AssetDatabaseRuntime.AssetInfo LookupInfoByGuid(string guid)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            try
            {
                var info = Unbound.Runtime.AssetDatabaseRuntime.Info(guid);
                return !string.IsNullOrEmpty(info?.Guid) ? info : null;
            }
            catch (Exception) { return null; }
        }

        static Unbound.Runtime.AssetDatabaseRuntime.AssetInfo LookupInfoByPath(string projectPath)
        {
            if (string.IsNullOrEmpty(projectPath) || HasDotSegment(projectPath)) return null;
            var collapsed = CollapseSlashes(projectPath);
            if (string.IsNullOrEmpty(collapsed)) return null;
            try
            {
                var info = Unbound.Runtime.AssetDatabaseRuntime.InfoByPath(collapsed);
                return !string.IsNullOrEmpty(info?.Guid) ? info : null;
            }
            catch (Exception) { return null; }
        }

        static bool ExistsOnDisk(string projectPath)
        {
            if (string.IsNullOrEmpty(projectPath)) return false;
            var projectRoot = ProjectInfo.ProjectPath;
            if (string.IsNullOrEmpty(projectRoot)) return false;
            try
            {
                var full = Path.GetFullPath(Path.Combine(projectRoot, projectPath));
                return File.Exists(full);
            }
            catch (Exception) { return false; }
        }

        static bool IsSameAssetPath(VisualTreeAsset asset, string projectPath)
        {
            if (asset == null || string.IsNullOrEmpty(asset.m_UaAssetPath) || string.IsNullOrEmpty(projectPath))
                return false;
            return string.Equals(NormalizePath(projectPath), NormalizePath(asset.m_UaAssetPath), StringComparison.OrdinalIgnoreCase);
        }

        static bool AssetExistsAtPath(VisualTreeAsset asset, string projectPath) =>
            LookupInfoByPath(projectPath) != null
            || ExistsOnDisk(projectPath)
            || IsSameAssetPath(asset, projectPath);

        static void ValidateColumnTemplates(VisualTreeAsset asset, UxmlNode node)
        {
            var where = $" ({node.Line},{node.Column}): Semantic - ";
            const string missingPrefix = "The specified URI does not exist in the current project : ";
            for (int i = 0; i < node.Attributes.Count; i++)
            {
                var a = node.Attributes[i];
                if (a.Key != "header-template" && a.Key != "cell-template") continue;
                if (!string.IsNullOrEmpty(a.Value) && asset.ResolveTemplate(a.Value) != null) continue;

                var parsed = ParseTemplateUri(asset?.m_UaAssetPath, a.Value);
                if (!parsed.Ok)
                {
                    if (parsed.InvalidLocation)
                        Debug.LogWarning($"{where}The specified URL is empty or invalid : {parsed.ErrorToken}");
                    else if (parsed.InvalidScheme)
                        Debug.LogWarning($"{where}The scheme specified for the URI is invalid : {parsed.ErrorToken}");
                    asset.importedWithWarnings = true;
                    continue;
                }

                // Bare GUID query (?guid=...) resolves directly when the GUID exists.
                if (parsed.HasGuid && !parsed.HasFileId && !parsed.HasType)
                {
                    if (LookupInfoByGuid(parsed.Guid) != null) continue;
                }

                // Full asset reference (?fileID=...&guid=...&type=...): resolve GUID first, else path.
                if (parsed.HasAllReferenceParams)
                {
                    if (LookupInfoByGuid(parsed.Guid) != null) continue;
                    if (AssetExistsAtPath(asset, parsed.ProjectPath)) continue;
                    Debug.LogWarning($"{where}{missingPrefix}Invalid asset path hint \"{parsed.ProjectPath}\" for referenced asset GUID \"{parsed.Guid}\"");
                    Debug.LogWarning($"{where}{missingPrefix}{a.Value}");
                    asset.importedWithWarnings = true;
                    continue;
                }

                if (!AssetExistsAtPath(asset, parsed.ProjectPath))
                {
                    var token = string.IsNullOrEmpty(parsed.ProjectPath) ? a.Value : parsed.ProjectPath;
                    Debug.LogWarning($"{where}{missingPrefix}{token}");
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

        static VisualTreeAsset LoadTemplateFromGuid(string guid, long fileId, string subAsset, VisualTreeAsset self)
        {
            if (string.IsNullOrEmpty(guid)) return null;
            var selfGuid = LookupInfoByPath(self?.m_UaAssetPath)?.Guid;
            if (!string.IsNullOrEmpty(selfGuid) && string.Equals(selfGuid, guid, StringComparison.OrdinalIgnoreCase))
                return null;
            try
            {
                Object loaded = null;
                if (fileId != 0) loaded = Unbound.Runtime.AssetDatabaseRuntime.Load(guid, fileId, null);
                if (loaded is VisualTreeAsset vta && !ReferenceEquals(vta, self)) return vta;
                if (string.IsNullOrEmpty(subAsset))
                {
                    var main = Unbound.Runtime.AssetDatabaseRuntime.LoadMain(guid, null);
                    if (main is VisualTreeAsset mainVta && !ReferenceEquals(mainVta, self)) return mainVta;
                }
                foreach (var obj in Unbound.Runtime.AssetDatabaseRuntime.LoadAll(guid))
                {
                    if (obj is VisualTreeAsset candidate && !ReferenceEquals(candidate, self)
                        && (string.IsNullOrEmpty(subAsset) || candidate.name == subAsset))
                        return candidate;
                }
            }
            catch (Exception) { }
            return null;
        }

        static VisualTreeAsset ResolveTemplate(VisualTreeAsset asset, string value)
        {
            if (string.IsNullOrEmpty(value)) return null;
            var template = asset?.ResolveTemplate(value);
            if (template != null) return ReferenceEquals(template, asset) ? null : template;

            var parsed = ParseTemplateUri(asset?.m_UaAssetPath, value);
            if (!parsed.Ok) return null;

            // Resolve GUID first (path is only a hint when GUID names a valid asset).
            if (parsed.HasGuid && (!parsed.HasFileId && !parsed.HasType || parsed.HasAllReferenceParams))
            {
                var info = LookupInfoByGuid(parsed.Guid);
                if (info != null)
                    return LoadTemplateFromGuid(info.Guid, parsed.HasFileId ? parsed.FileId : 0, parsed.SubAsset, asset);
            }

            // Fallback to project path (only when path has no uncollapsed dot segments).
            var pathInfo = LookupInfoByPath(parsed.ProjectPath);
            if (pathInfo == null) return null;
            return LoadTemplateFromGuid(pathInfo.Guid, 0, parsed.SubAsset, asset);
        }

        static bool ParseBool(string value) => bool.TryParse(value, out var result) && result;

        static int ParseInt(string value) =>
            int.TryParse(value, NumberStyles.Integer, CultureInfo.InvariantCulture, out var result) ? result : 0;

        static T ParseEnumOrDefault<T>(string value) where T : struct, Enum =>
            Enum.TryParse<T>(value, ignoreCase: true, out var result) ? result : default;
    }
}
