using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;
using Object = UnityEngine.Object;

public static class PackageExtractCompressProbe
{
    const string OutVar = "PACKAGE_EXTRACT_COMPRESS_OUT";

    [Serializable]
    struct Row { public string k; public string v; }

    public static void RecordAndExit()
    {
        try { Record(); }
        finally { EditorApplication.Exit(0); }
    }

    public static void Record()
    {
        string outDir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(outDir)) return;
        Directory.CreateDirectory(outDir);

        var rows = new List<string>();
        void Add(string k, string v) => rows.Add(JsonUtility.ToJson(new Row { k = k, v = v ?? "<null>" }));

        var logs = new List<string>();
        Application.LogCallback onLog = (msg, _, type) =>
        {
            if (type == LogType.Error || type == LogType.Exception || type == LogType.Warning)
                logs.Add(type + ":" + FirstLine(msg));
        };
        Application.logMessageReceived += onLog;
        try
        {
            RecordExportPackage(Add, logs);
            RecordExtractAsset(Add, logs);
            RecordCompressTexture(Add, logs);
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }

        rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), rows, new UTF8Encoding(false));
    }

    static string FirstLine(string s)
    {
        if (string.IsNullOrEmpty(s)) return "";
        int i = s.IndexOfAny(new[] { '\r', '\n' });
        return i < 0 ? s : s.Substring(0, i);
    }

    // --------------------------------------------------------------- tar.gz inspector

    sealed class PkgEntry
    {
        public string Guid;
        public string PathnameRaw;
        public byte[] Asset;
        public byte[] Meta;
        public bool HasPreview;
        public readonly List<string> ExtraNames = new List<string>();
    }

    static string InspectPackage(string filePath)
    {
        if (!File.Exists(filePath)) return "missing";
        var byGuid = new Dictionary<string, PkgEntry>(StringComparer.Ordinal);
        var topExtra = new List<string>();
        using (var fs = File.OpenRead(filePath))
        using (var gz = new GZipStream(fs, CompressionMode.Decompress))
        {
            var header = new byte[512];
            while (ReadExact(gz, header, 512) == 512)
            {
                bool allZero = true;
                for (int i = 0; i < 512; i++) { if (header[i] != 0) { allZero = false; break; } }
                if (allZero) break;

                string name = ReadTarString(header, 0, 100);
                string prefix = ReadTarString(header, 345, 155);
                if (!string.IsNullOrEmpty(prefix)) name = prefix + "/" + name;
                long size = ParseOctal(header, 124, 12);
                byte typeFlag = header[156];

                byte[] payload = size > 0 ? new byte[size] : Array.Empty<byte>();
                if (size > 0) ReadExact(gz, payload, (int)size);
                int pad = (int)((512 - (size % 512)) % 512);
                if (pad > 0) SkipExact(gz, pad);

                if (typeFlag == (byte)'5' || name.EndsWith("/")) continue; // directory entry
                if (typeFlag != 0 && typeFlag != (byte)'0') continue;

                var parts = name.Replace('\\', '/').Split(new[] { '/' }, StringSplitOptions.RemoveEmptyEntries)
                    .Where(p => p != ".").ToArray();
                // Skip macOS AppleDouble metadata entries emitted by bsdtar when COPYFILE_DISABLE is unset.
                if (parts.Length > 0 && parts[parts.Length - 1].StartsWith("._", StringComparison.Ordinal)) continue;
                if (parts.Length != 2)
                {
                    topExtra.Add(name);
                    continue;
                }
                string guid = parts[0];
                string leaf = parts[1];
                if (!byGuid.TryGetValue(guid, out var entry))
                {
                    entry = new PkgEntry { Guid = guid };
                    byGuid[guid] = entry;
                }
                switch (leaf)
                {
                    case "pathname": entry.PathnameRaw = Encoding.UTF8.GetString(payload); break;
                    case "asset": entry.Asset = payload; break;
                    case "asset.meta": entry.Meta = payload; break;
                    case "preview.png": entry.HasPreview = true; break;
                    default: entry.ExtraNames.Add(leaf); break;
                }
            }
        }

        string projectRoot = Directory.GetCurrentDirectory();
        var items = byGuid.Values
            .OrderBy(e => (e.PathnameRaw ?? "").Split('\n')[0].Trim(), StringComparer.Ordinal)
            .ThenBy(e => e.Guid, StringComparer.Ordinal)
            .ToList();

        var sb = new StringBuilder();
        sb.Append("count=").Append(items.Count);
        foreach (var item in items)
        {
            string rawPath = item.PathnameRaw ?? "";
            string cleanPath = rawPath.Split('\n')[0].Trim();
            bool hasNl = rawPath.EndsWith("\n");
            bool guidOk = string.Equals(item.Guid, AssetDatabase.AssetPathToGUID(cleanPath), StringComparison.OrdinalIgnoreCase);
            string diskPath = Path.Combine(projectRoot, cleanPath);
            bool assetEq = item.Asset != null && File.Exists(diskPath) && BytesEqual(item.Asset, File.ReadAllBytes(diskPath));
            bool metaEq = item.Meta != null && File.Exists(diskPath + ".meta") && BytesEqual(item.Meta, File.ReadAllBytes(diskPath + ".meta"));
            sb.Append('|').Append(cleanPath)
              .Append("(g=").Append(guidOk ? "1" : "0")
              .Append(",a=").Append(item.Asset != null ? (assetEq ? "eq" : "diff") : "no")
              .Append(",m=").Append(item.Meta != null ? (metaEq ? "eq" : "diff") : "no")
              .Append(",nl=").Append(hasNl ? "1" : "0");
            if (item.ExtraNames.Count > 0) sb.Append(",ex=").Append(string.Join(",", item.ExtraNames));
            sb.Append(')');
        }
        if (topExtra.Count > 0) sb.Append("|topExtra=").Append(string.Join(",", topExtra));
        return sb.ToString();
    }

    static int ReadExact(Stream s, byte[] buf, int count)
    {
        int total = 0;
        while (total < count)
        {
            int n = s.Read(buf, total, count - total);
            if (n <= 0) break;
            total += n;
        }
        return total;
    }

    static void SkipExact(Stream s, int count)
    {
        var tmp = new byte[count];
        ReadExact(s, tmp, count);
    }

    static string ReadTarString(byte[] buf, int offset, int len)
    {
        int end = offset;
        int limit = offset + len;
        while (end < limit && buf[end] != 0) end++;
        return Encoding.UTF8.GetString(buf, offset, end - offset);
    }

    static long ParseOctal(byte[] buf, int offset, int len)
    {
        string s = ReadTarString(buf, offset, len).Trim(' ', '\0');
        return string.IsNullOrEmpty(s) ? 0 : Convert.ToInt64(s, 8);
    }

    static bool BytesEqual(byte[] a, byte[] b)
    {
        if (a.Length != b.Length) return false;
        for (int i = 0; i < a.Length; i++) if (a[i] != b[i]) return false;
        return true;
    }

    // --------------------------------------------------------------- 1. ExportPackage

    static void RecordExportPackage(Action<string, string> add, List<string> logs)
    {
        string tmp = Path.Combine(Path.GetTempPath(), "unbound-pkg-probe-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            string p1 = Path.Combine(tmp, "single.unitypackage");
            AssetDatabase.ExportPackage("Assets/Deps/Text.txt", p1);
            add("export/singleDefault", InspectPackage(p1));

            string p2 = Path.Combine(tmp, "folder_default.unitypackage");
            logs.Clear();
            AssetDatabase.ExportPackage("Assets/Deps", p2, ExportPackageOptions.Default);
            add("export/folderDefault", InspectPackage(p2) + "|logs=" + logs.Count + (logs.Count > 0 ? "|log0=" + logs[0] : ""));

            string p3 = Path.Combine(tmp, "folder_recurse.unitypackage");
            AssetDatabase.ExportPackage("Assets/Deps", p3, ExportPackageOptions.Recurse);
            add("export/folderRecurse", InspectPackage(p3));

            string p4 = Path.Combine(tmp, "prefab_deps.unitypackage");
            AssetDatabase.ExportPackage("Assets/Deps/Prefab.prefab", p4, ExportPackageOptions.IncludeDependencies);
            add("export/prefabDeps", InspectPackage(p4));

            string p5 = Path.Combine(tmp, "array_default.unitypackage");
            AssetDatabase.ExportPackage(new[] { "Assets/Deps/Text.txt", "Assets/Deps/Tex.png", "Assets/Deps/Text.txt" }, p5);
            add("export/arrayDefaultDedup", InspectPackage(p5));

            string p6 = Path.Combine(tmp, "array_recurse_deps.unitypackage");
            AssetDatabase.ExportPackage(new[] { "Assets/Models", "Assets/Deps/Mat.mat" }, p6, ExportPackageOptions.Recurse | ExportPackageOptions.IncludeDependencies);
            add("export/arrayRecurseDeps", InspectPackage(p6));

            string relName = "TempExportProbeRel.unitypackage";
            string relFull = Path.Combine(Directory.GetCurrentDirectory(), relName);
            if (File.Exists(relFull)) File.Delete(relFull);
            AssetDatabase.ExportPackage("Assets/Deps/Text.txt", relName);
            add("export/relativeFileName", File.Exists(relFull) ? InspectPackage(relFull) : "missing");
            if (File.Exists(relFull)) File.Delete(relFull);

            // Edge/error cases
            add("export/edgeEmptyArray", CaptureExport(() => AssetDatabase.ExportPackage(Array.Empty<string>(), Path.Combine(tmp, "empty.unitypackage")), Path.Combine(tmp, "empty.unitypackage"), logs));
            add("export/edgeMissingAsset", CaptureExport(() => AssetDatabase.ExportPackage("Assets/DoesNotExist.txt", Path.Combine(tmp, "miss.unitypackage")), Path.Combine(tmp, "miss.unitypackage"), logs));
            add("export/edgeNullArray", CaptureExport(() => AssetDatabase.ExportPackage((string[])null, Path.Combine(tmp, "nullarr.unitypackage")), Path.Combine(tmp, "nullarr.unitypackage"), logs));
            add("export/edgeMissingParentDir", CaptureExport(() => AssetDatabase.ExportPackage("Assets/Deps/Text.txt", Path.Combine(tmp, "no_such_dir", "out.unitypackage")), Path.Combine(tmp, "no_such_dir", "out.unitypackage"), logs));
        }
        finally
        {
            if (Directory.Exists(tmp)) Directory.Delete(tmp, true);
        }
    }

    static string CaptureExport(Action call, string outFile, List<string> logs)
    {
        logs.Clear();
        string exc = "none";
        try { call(); }
        catch (Exception e) { exc = e.GetType().Name; }
        bool exists = !string.IsNullOrEmpty(outFile) && File.Exists(outFile);
        return $"exc={exc}|exists={exists}|logs={logs.Count}";
    }

    // --------------------------------------------------------------- 2. ExtractAsset

    static void RecordExtractAsset(Action<string, string> add, List<string> logs)
    {
        const string fbxPath = "Assets/Models/Single.fbx";
        var all = AssetDatabase.LoadAllAssetsAtPath(fbxPath);
        var embeddedMat = all.OfType<Material>().FirstOrDefault();
        var embeddedMesh = all.OfType<Mesh>().FirstOrDefault();
        var standaloneMat = AssetDatabase.LoadAssetAtPath<Material>("Assets/Deps/Mat.mat");
        var inMemMat = new Material(Shader.Find("Standard")) { name = "InMem" };

        AssetDatabase.CreateFolder("Assets", "Extracted");

        // Error / edge cases
        add("extract/nullAsset", CaptureExtract(() => AssetDatabase.ExtractAsset(null, "Assets/Extracted/Null.mat"), logs));
        add("extract/nullPath", CaptureExtract(() => AssetDatabase.ExtractAsset(embeddedMat, null), logs));
        add("extract/emptyPath", CaptureExtract(() => AssetDatabase.ExtractAsset(embeddedMat, ""), logs));
        add("extract/nonPersistent", CaptureExtract(() => AssetDatabase.ExtractAsset(inMemMat, "Assets/Extracted/InMem.mat"), logs));
        add("extract/standaloneMat", CaptureExtract(() => AssetDatabase.ExtractAsset(standaloneMat, "Assets/Extracted/Standalone.mat"), logs));
        add("extract/embeddedMesh", CaptureExtract(() => AssetDatabase.ExtractAsset(embeddedMesh, "Assets/Extracted/Mesh.asset"), logs));
        add("extract/missingFolder", CaptureExtract(() => AssetDatabase.ExtractAsset(embeddedMat, "Assets/NoSuchFolder/Mat.mat"), logs));
        add("extract/outsideAssets", CaptureExtract(() => AssetDatabase.ExtractAsset(embeddedMat, "OutsideMat.mat"), logs));

        // Valid extraction of embedded material from Single.fbx
        const string dstPath = "Assets/Extracted/M_Probe.mat";
        logs.Clear();
        string err = AssetDatabase.ExtractAsset(embeddedMat, dstPath);
        bool diskExistsBefore = File.Exists(dstPath);
        bool metaExistsBefore = File.Exists(dstPath + ".meta");
        var loadedBefore = AssetDatabase.LoadAssetAtPath<Material>(dstPath);
        var imp = AssetImporter.GetAtPath(fbxPath);
        var extMapBefore = imp.GetExternalObjectMap();
        bool impDirtyBefore = EditorUtility.IsDirty(imp);
        string fbxMetaBefore = File.ReadAllText(fbxPath + ".meta");
        bool fbxMetaHasExtBefore = !fbxMetaBefore.Contains("externalObjects: {}");

        add("extract/validImmediate", string.Format(CultureInfo.InvariantCulture,
            "err={0}|disk={1}|meta={2}|loaded={3}|name={4}|shader={5}|extMap={6}|impDirty={7}|metaWritten={8}",
            err == "" ? "<empty>" : err,
            diskExistsBefore,
            metaExistsBefore,
            loadedBefore != null,
            loadedBefore != null ? loadedBefore.name : "<null>",
            loadedBefore != null && loadedBefore.shader != null ? loadedBefore.shader.name : "<null>",
            extMapBefore.Count,
            impDirtyBefore,
            fbxMetaHasExtBefore));

        AssetDatabase.WriteImportSettingsIfDirty(fbxPath);
        AssetDatabase.ImportAsset(fbxPath, ImportAssetOptions.ForceUpdate);

        string fbxMetaAfter = File.ReadAllText(fbxPath + ".meta");
        string extractedGuid = AssetDatabase.AssetPathToGUID(dstPath);
        var modelGo = AssetDatabase.LoadAssetAtPath<GameObject>(fbxPath);
        var mr = modelGo != null ? modelGo.GetComponentInChildren<MeshRenderer>() : null;
        string boundPath = mr != null && mr.sharedMaterial != null ? AssetDatabase.GetAssetPath(mr.sharedMaterial) : "<none>";
        add("extract/afterReimport", string.Format(CultureInfo.InvariantCulture,
            "metaHasGuid={0}|extMap={1}|boundPath={2}|sameObj={3}",
            !string.IsNullOrEmpty(extractedGuid) && fbxMetaAfter.Contains(extractedGuid),
            AssetImporter.GetAtPath(fbxPath).GetExternalObjectMap().Count,
            boundPath,
            mr != null && mr.sharedMaterial == loadedBefore));

        // Copy Single.fbx to Single2.fbx (with fresh meta) and extract onto an already-existing dstPath
        File.Copy(fbxPath, "Assets/Models/Single2.fbx", true);
        AssetDatabase.ImportAsset("Assets/Models/Single2.fbx");
        var mat2 = AssetDatabase.LoadAllAssetsAtPath("Assets/Models/Single2.fbx").OfType<Material>().FirstOrDefault();
        string guidBeforeExisting = AssetDatabase.AssetPathToGUID(dstPath);
        File.WriteAllText(dstPath, File.ReadAllText(dstPath) + "\n# marker\n");
        var existingMatBefore = AssetDatabase.LoadAssetAtPath<Material>(dstPath);
        if (existingMatBefore != null) EditorUtility.SetDirty(existingMatBefore);
        string existingRes = CaptureExtract(() => AssetDatabase.ExtractAsset(mat2, dstPath), logs);
        var imp2 = AssetImporter.GetAtPath("Assets/Models/Single2.fbx");
        add("extract/existingDest", existingRes + "|extMap2=" + imp2.GetExternalObjectMap().Count);
        string guidAfterExisting = AssetDatabase.AssetPathToGUID(dstPath);
        bool hasMarkerAfter = File.ReadAllText(dstPath).Contains("# marker");
        var existingMatAfter = AssetDatabase.LoadAssetAtPath<Material>(dstPath);
        add("extract/existingDestDetails", string.Format(CultureInfo.InvariantCulture,
            "guidSame={0}|hasMarker={1}|dirtyAfter={2}|sameLoaded={3}",
            guidBeforeExisting == guidAfterExisting,
            hasMarkerAfter,
            existingMatAfter != null && EditorUtility.IsDirty(existingMatAfter),
            existingMatAfter == existingMatBefore));

        // Multi-entry externalObjects serialization order on WriteImportSettingsIfDirty
        var texDep = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Deps/Tex.png");
        imp2.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Material), "Z_Mat"), existingMatAfter);
        imp2.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Material), "A_Mat"), existingMatAfter);
        imp2.AddRemap(new AssetImporter.SourceAssetIdentifier(typeof(Texture2D), "B_Tex"), texDep);
        AssetDatabase.WriteImportSettingsIfDirty("Assets/Models/Single2.fbx");
        add("extract/multiRemapOrder", ExtractExternalObjectOrder(File.ReadAllText("Assets/Models/Single2.fbx.meta")));

        Object.DestroyImmediate(inMemMat);
    }

    static string ExtractExternalObjectOrder(string metaText)
    {
        var items = new List<string>();
        bool inExt = false;
        string curType = null;
        foreach (var rawLine in metaText.Replace("\r\n", "\n").Split('\n'))
        {
            if (!inExt)
            {
                if (rawLine.TrimEnd() == "  externalObjects:") inExt = true;
                continue;
            }
            if (rawLine.Length > 0 && !rawLine.StartsWith("  -") && !rawLine.StartsWith("    ")) break;
            string trimmed = rawLine.Trim();
            if (trimmed.StartsWith("type: ")) curType = trimmed.Substring("type: ".Length);
            else if (trimmed.StartsWith("name: ") && curType != null)
            {
                items.Add(curType + "/" + trimmed.Substring("name: ".Length));
                curType = null;
            }
        }
        return string.Join(",", items);
    }

    static string CaptureExtract(Func<string> call, List<string> logs)
    {
        logs.Clear();
        try
        {
            string res = call();
            return "ret=" + (res == null ? "<null>" : (res == "" ? "<empty>" : (res.Length > 0 ? "nonempty" : res))) + "|logs=" + logs.Count;
        }
        catch (Exception e)
        {
            return "exc=" + e.GetType().Name + "|logs=" + logs.Count;
        }
    }

    // --------------------------------------------------------------- 3. CompressTexture

    static Texture2D MakePattern(int w, int h, bool mipChain, TextureFormat fmt = TextureFormat.RGBA32)
    {
        var tex = new Texture2D(w, h, fmt, mipChain, linear: false);
        var pixels = new Color32[w * h];
        for (int y = 0; y < h; y++)
        {
            for (int x = 0; x < w; x++)
            {
                bool right = x >= w / 2;
                bool top = y >= h / 2;
                pixels[y * w + x] = (right, top) switch
                {
                    (false, false) => new Color32(220, 40, 20, 255),
                    (true, false)  => new Color32(40, 200, 60, 255),
                    (false, true)  => new Color32(30, 80, 230, 255),
                    (true, true)   => new Color32(200, 160, 40, 128),
                };
            }
        }
        tex.SetPixels32(pixels);
        tex.Apply(updateMipmaps: mipChain, makeNoLongerReadable: false);
        return tex;
    }

    static string DescribeTex(Texture2D t, bool exactPixels)
    {
        var raw = t.isReadable ? t.GetRawTextureData() : null;
        int rawLen = raw != null ? raw.Length : -1;
        string px = "unreadable";
        if (t.isReadable)
        {
            var c0 = (Color32)t.GetPixel(0, 0);
            var c1 = (Color32)t.GetPixel(t.width - 1, 0);
            var c2 = (Color32)t.GetPixel(0, t.height - 1);
            var c3 = (Color32)t.GetPixel(t.width - 1, t.height - 1);
            if (exactPixels)
            {
                px = $"({c0.r},{c0.g},{c0.b},{c0.a})|({c1.r},{c1.g},{c1.b},{c1.a})|({c2.r},{c2.g},{c2.b},{c2.a})|({c3.r},{c3.g},{c3.b},{c3.a})";
            }
            else
            {
                // For lossy block codecs, check quadrant color dominance + alpha range cleanly
                bool q0 = c0.r > 150 && c0.g < 100 && c0.b < 80;
                bool q1 = c1.g > 150 && c1.r < 100 && c1.b < 110;
                bool q2 = c2.b > 150 && c2.r < 100 && c2.g < 130;
                bool q3rgb = c3.r > 140 && c3.g > 110 && c3.b < 90;
                bool q3aHalf = c3.a >= 96 && c3.a <= 160;
                bool q3aOpaque = c3.a >= 245;
                px = $"q0={q0},q1={q1},q2={q2},q3rgb={q3rgb},q3a={(q3aHalf ? "half" : q3aOpaque ? "opaque" : "other")}";
            }
        }
        return $"fmt={t.format}|size={t.width}x{t.height}|mips={t.mipmapCount}|read={t.isReadable}|raw={rawLen}|{px}";
    }

    static void RecordCompressTexture(Action<string, string> add, List<string> logs)
    {
        // Null texture
        logs.Clear();
        string nullExc = "none";
        try { EditorUtility.CompressTexture(null, TextureFormat.DXT1, TextureCompressionQuality.Normal); }
        catch (Exception e) { nullExc = e.GetType().Name; }
        add("compress/nullTex", $"exc={nullExc}|logs={logs.Count}");

        // Uncompressed target formats (8x8, no mips and with mips)
        foreach (var fmt in new[] { TextureFormat.RGB24, TextureFormat.RGBA32, TextureFormat.Alpha8, TextureFormat.RGB565, TextureFormat.RGBA4444, TextureFormat.R8, TextureFormat.RG16 })
        {
            foreach (bool mips in new[] { false, true })
            {
                var t = MakePattern(8, 8, mips);
                logs.Clear();
                EditorUtility.CompressTexture(t, fmt, TextureCompressionQuality.Normal);
                add($"compress/uncomp/{fmt}/m{(mips ? 1 : 0)}", DescribeTex(t, exactPixels: true) + $"|logs={logs.Count}");
                Object.DestroyImmediate(t);
            }
        }

        // Compressed target formats (8x8, no mips and with mips)
        foreach (var fmt in new[] { TextureFormat.DXT1, TextureFormat.DXT5, TextureFormat.BC4, TextureFormat.BC5, TextureFormat.BC7, TextureFormat.ETC2_RGB, TextureFormat.ETC2_RGBA8, TextureFormat.ASTC_4x4, TextureFormat.ASTC_6x6 })
        {
            foreach (bool mips in new[] { false, true })
            {
                var t = MakePattern(8, 8, mips);
                logs.Clear();
                EditorUtility.CompressTexture(t, fmt, TextureCompressionQuality.Normal);
                bool singleOrDual = fmt == TextureFormat.BC4 || fmt == TextureFormat.BC5;
                string desc;
                if (singleOrDual)
                {
                    var c0 = (Color32)t.GetPixel(0, 0);
                    var c1 = (Color32)t.GetPixel(7, 0);
                    bool rOk = c0.r > 180 && c1.r < 80;
                    bool gOk = fmt == TextureFormat.BC4 ? (c0.g == 0 && c1.g == 0) : (c0.g < 80 && c1.g > 160);
                    desc = $"fmt={t.format}|size={t.width}x{t.height}|mips={t.mipmapCount}|read={t.isReadable}|raw={t.GetRawTextureData().Length}|rOk={rOk},gOk={gOk}";
                }
                else
                {
                    desc = DescribeTex(t, exactPixels: false);
                }
                add($"compress/block/{fmt}/m{(mips ? 1 : 0)}", desc + $"|logs={logs.Count}");
                Object.DestroyImmediate(t);
            }
        }

        // Quality overloads (Fast / Normal / Best / int -1 / int 150)
        foreach (int q in new[] { 0, 50, 100, -1, 150 })
        {
            var t = MakePattern(8, 8, false);
            logs.Clear();
            EditorUtility.CompressTexture(t, TextureFormat.DXT5, q);
            add($"compress/quality/{q}", DescribeTex(t, exactPixels: false) + $"|logs={logs.Count}");
            Object.DestroyImmediate(t);
        }

        // Already compressed -> another format (DXT5 -> DXT1, DXT5 -> RGB24, DXT5 -> RGBA32)
        foreach (var target in new[] { TextureFormat.DXT1, TextureFormat.RGB24, TextureFormat.RGBA32 })
        {
            var t = MakePattern(8, 8, false);
            EditorUtility.CompressTexture(t, TextureFormat.DXT5, TextureCompressionQuality.Normal);
            logs.Clear();
            EditorUtility.CompressTexture(t, target, TextureCompressionQuality.Normal);
            add($"compress/recompress/DXT5_to_{target}", DescribeTex(t, exactPixels: false) + $"|logs={logs.Count}");
            Object.DestroyImmediate(t);
        }

        // Non-readable texture
        {
            var t = MakePattern(8, 8, false);
            t.Apply(false, makeNoLongerReadable: true);
            logs.Clear();
            EditorUtility.CompressTexture(t, TextureFormat.DXT1, TextureCompressionQuality.Normal);
            add("compress/nonReadable/DXT1", $"fmt={t.format}|read={t.isReadable}|logs={logs.Count}");
            Object.DestroyImmediate(t);

            var t2 = MakePattern(8, 8, false);
            t2.Apply(false, makeNoLongerReadable: true);
            logs.Clear();
            EditorUtility.CompressTexture(t2, TextureFormat.RGB24, TextureCompressionQuality.Normal);
            add("compress/nonReadable/RGB24", $"fmt={t2.format}|read={t2.isReadable}|logs={logs.Count}");
            Object.DestroyImmediate(t2);
        }

        // NPOT 6x6 without mips vs with mips
        foreach (var fmt in new[] { TextureFormat.DXT1, TextureFormat.DXT5, TextureFormat.BC4, TextureFormat.BC5, TextureFormat.BC7, TextureFormat.ETC2_RGB, TextureFormat.ASTC_4x4, TextureFormat.RGB24 })
        {
            foreach (bool mips in new[] { false, true })
            {
                var t = MakePattern(6, 6, mips);
                logs.Clear();
                EditorUtility.CompressTexture(t, fmt, TextureCompressionQuality.Normal);
                add($"compress/npot6x6/{fmt}/m{(mips ? 1 : 0)}", $"fmt={t.format}|mips={t.mipmapCount}|raw={t.GetRawTextureData().Length}|logs={logs.Count}");
                Object.DestroyImmediate(t);
            }
        }

        // NPOT 12x12 (multiple of 4) without mips vs with mips: distinguishes POT+mips rule from multiple-of-4 rule
        foreach (var fmt in new[] { TextureFormat.DXT1, TextureFormat.BC4, TextureFormat.BC5, TextureFormat.BC7, TextureFormat.ETC2_RGB, TextureFormat.ASTC_4x4 })
        {
            foreach (bool mips in new[] { false, true })
            {
                var t = MakePattern(12, 12, mips);
                logs.Clear();
                EditorUtility.CompressTexture(t, fmt, TextureCompressionQuality.Normal);
                add($"compress/npot12x12/{fmt}/m{(mips ? 1 : 0)}", $"fmt={t.format}|mips={t.mipmapCount}|raw={t.GetRawTextureData().Length}|logs={logs.Count}");
                Object.DestroyImmediate(t);
            }
        }

        // Signed EAC (documented unsupported)
        foreach (var fmt in new[] { TextureFormat.EAC_R_SIGNED, TextureFormat.EAC_RG_SIGNED })
        {
            var t = MakePattern(8, 8, false);
            logs.Clear();
            EditorUtility.CompressTexture(t, fmt, TextureCompressionQuality.Normal);
            add($"compress/unsupported/{fmt}", $"fmt={t.format}|logs={logs.Count}");
            Object.DestroyImmediate(t);
        }

        // Non-RGBA32 source formats (R8, RG16, Alpha8, R16, RGBAFloat) -> RGBA32 and DXT5
        foreach (var srcFmt in new[] { TextureFormat.R8, TextureFormat.RG16, TextureFormat.Alpha8, TextureFormat.R16, TextureFormat.RGBAFloat })
        {
            var tRgba = new Texture2D(4, 4, srcFmt, false, linear: false);
            var fill = new Color[16];
            for (int i = 0; i < 16; i++) fill[i] = new Color(128f / 255f, 64f / 255f, 192f / 255f, 160f / 255f);
            tRgba.SetPixels(fill);
            tRgba.Apply(false, false);
            logs.Clear();
            EditorUtility.CompressTexture(tRgba, TextureFormat.RGBA32, TextureCompressionQuality.Normal);
            var cRgba = (Color32)tRgba.GetPixel(0, 0);
            add($"compress/src/{srcFmt}/to_RGBA32", $"fmt={tRgba.format}|raw={tRgba.GetRawTextureData().Length}|px={cRgba.r},{cRgba.g},{cRgba.b},{cRgba.a}|logs={logs.Count}");
            Object.DestroyImmediate(tRgba);

            var tDxt5 = new Texture2D(4, 4, srcFmt, false, linear: false);
            tDxt5.SetPixels(fill);
            tDxt5.Apply(false, false);
            logs.Clear();
            EditorUtility.CompressTexture(tDxt5, TextureFormat.DXT5, TextureCompressionQuality.Normal);
            var cDxt = (Color32)tDxt5.GetPixel(0, 0);
            static string Bucket(byte b) => b < 16 ? "zero" : b > 240 ? "max" : "mid";
            add($"compress/src/{srcFmt}/to_DXT5", $"fmt={tDxt5.format}|raw={tDxt5.GetRawTextureData().Length}|b={Bucket(cDxt.r)},{Bucket(cDxt.g)},{Bucket(cDxt.b)},{Bucket(cDxt.a)}|logs={logs.Count}");
            Object.DestroyImmediate(tDxt5);
        }
    }
}
