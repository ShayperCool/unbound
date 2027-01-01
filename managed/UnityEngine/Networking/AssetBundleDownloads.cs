using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using System.Threading;
using Unbound.Runtime;

namespace UnityEngine.Networking
{
    /// <summary>
    /// Downloads an AssetBundle and opens it as the request completes; with a version, a hash or a
    /// <see cref="CachedAssetBundle"/> it goes through the AssetBundle cache
    /// (<see cref="BundleCaches"/>). As the Unity 6000.0.71f1 Editor does
    /// (tests/projects/networkcaching):
    ///
    /// The archive is checked when the download completes, whether or not it loads then: a
    /// nonzero CRC that does not match the uncompressed content, or data that is no archive,
    /// completes the request as a DataProcessingError ("Data Processing Error, see Download
    /// Handler error") with the reason as the handler's error ("CRC Mismatch. Provided …,
    /// calculated … from data. Will not load AssetBundle '&lt;url&gt;'", "Failed to decompress data
    /// for the AssetBundle '&lt;url&gt;'."), nothing logged, nothing cached. A cached request
    /// whose version is in a cache completes without a transfer (response code 0, no bytes);
    /// with a nonzero CRC the cached version is checked first and, when it does not match, removed
    /// and downloaded again, a mismatch of that download then completing as a ConnectionError
    /// ("Unable to write data") with no bytes downloaded. Otherwise a cached request keeps the
    /// download in the current cache when there is room (bundle_cache) and the bundle loads from
    /// the cache, which keeps that version in use until the bundle unloads.
    ///
    /// The AssetBundle object is made on the first access to assetBundle (or GetContent), or with
    /// the request when autoLoadAssetBundle is set (it is false by default, documented); when
    /// another bundle of the same files is loaded it is null, the loader's error is logged and
    /// then again as "Error while getting Asset Bundle: …", and the request stays Success.
    /// isDownloadComplete is true once the request has finished, whatever its result. data and
    /// text throw NotSupportedException.
    ///
    /// Unbound's choices (unmeasured): with autoLoadAssetBundle, a bundle that does not load
    /// completes the request as a DataProcessingError with the loader's error as the handler's;
    /// a cached version that does not open is removed and downloaded again; the cached version is
    /// opened on the main thread as the request is sent.
    /// </summary>
    public sealed partial class DownloadHandlerAssetBundle : DownloadHandler
    {
        const long MaxPreallocBytes = 64L * 1024 * 1024;
        readonly object m_StreamLock = new object();
        readonly MemoryStream m_Stream = new MemoryStream();
        readonly string m_Url;
        readonly uint m_Crc;
        readonly bool m_Cached;
        readonly string m_Name;
        readonly Hash128 m_Hash;
        bool m_AutoLoad;
        bool m_DownloadComplete;
        /// <summary>A cached version failed its CRC and is being downloaded again.</summary>
        bool m_Redownload;
        UnityWebRequest.Result? m_Failure;
        /// <summary>The archive opened natively (its `bundle-open` answer), not yet made into an
        /// AssetBundle object.</summary>
        JsonElement? m_Opened;
        BundleCaches.Version m_Version;
        bool m_Made;
        AssetBundle m_AssetBundle;
        double m_StageOpenDurMs;
        string m_PreparedCacheDir;
        bool m_PreparedCompressionEnabled;
        bool m_PreparedFromLocalFile;
        string m_PreparedLocalPath;
        string m_PreparedFormPath;
        long m_PreparedFormRequired;
        bool m_PreparedFormRewritten;
        string m_PreparedFormWarning;
        string m_OpenLogMessage;
        List<(string File, List<YDocument> Docs)> m_PreparedHeaders;
        string m_PreparedHeadersError;

        public DownloadHandlerAssetBundle(string url, uint crc)
        {
            m_Url = url;
            m_Crc = crc;
        }

        public DownloadHandlerAssetBundle(string url, uint version, uint crc) : this(url, "", new Hash128(0, 0, 0, version), crc) { }

        public DownloadHandlerAssetBundle(string url, Hash128 hash, uint crc) : this(url, "", hash, crc) { }

        public DownloadHandlerAssetBundle(string url, string name, Hash128 hash, uint crc) : this(url, crc)
        {
            m_Cached = true;
            m_Name = name ?? "";
            m_Hash = hash;
        }

        public DownloadHandlerAssetBundle(string url, CachedAssetBundle cachedBundle, uint crc) : this(url, cachedBundle.name, cachedBundle.hash, crc) { }

        public bool autoLoadAssetBundle
        {
            get => m_AutoLoad;
            set => m_AutoLoad = value;
        }

        public bool isDownloadComplete
        {
            get
            {
                if (!m_DownloadComplete && m_Owner != null)
                    _ = m_Owner.isDone;
                return m_DownloadComplete;
            }
        }

        public AssetBundle assetBundle
        {
            get
            {
                if (m_DownloadComplete && !m_Made && Make() is { } error)
                    Debug.LogError("Error while getting Asset Bundle: " + error);
                return m_AssetBundle;
            }
        }

        internal override bool AcceptsOffMainThread => true;

        internal override void BeginOffMainThread(string contentType, long contentLength)
        {
            base.BeginOffMainThread(contentType, contentLength);
            if (contentLength > 0 && contentLength <= MaxPreallocBytes)
            {
                lock (m_StreamLock)
                {
                    if (!m_Disposed && m_Stream.Capacity < contentLength)
                        m_Stream.Capacity = (int)contentLength;
                }
            }
        }

        internal override bool Accept(byte[] data, int length)
        {
            lock (m_StreamLock)
            {
                if (m_Disposed) return false;
                m_Stream.Write(data, 0, length);
                return true;
            }
        }

        internal override bool StartRequest()
        {
            if (!m_Cached) return false;
            var (store, version) = BundleCaches.Find(m_Url, m_Name, m_Hash);
            if (version == null)
            {
                SnapshotCacheTarget();
                return false;
            }
            string escapedPath = JsonEncodedText.Encode(version.DataPath).ToString();
            var opened = OpenNative($"{{\"path\":\"{escapedPath}\",\"crc\":{m_Crc},\"reportCrc\":true}}", out var mismatch);
            if (opened == null || mismatch)
            {
                // The cached copy is not the bundle asked for: it goes, and the bundle downloads,
                // its own result deciding the request's. As measured, the room the copy took
                // stays counted in the cache's occupied space.
                if (version.Users == 0) store.Delete(version, keepCounted: true);
                m_Redownload = mismatch;
                m_Failure = null;
                m_Error = "";
                SnapshotCacheTarget();
                return false;
            }
            store.Touch(version);
            m_Opened = opened;
            m_Version = version;
            return true;
        }

        void SnapshotCacheTarget()
        {
            var current = BundleCaches.Current;
            m_PreparedCacheDir = current?.Path;
            m_PreparedCompressionEnabled = BundleCaches.CompressionEnabled;
        }

        /// <summary>Opens a local <c>file://</c> AssetBundle directly by path on the worker thread
        /// without reading the file into a managed <see cref="MemoryStream"/> or pinning archive
        /// bytes in native RAM. For cached requests, also prepares the cache form off the main
        /// thread so main-thread completion only reserves space and moves the file.</summary>
        internal void PrepareLocalFile(string localPath, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            lock (m_StreamLock)
            {
                if (m_Disposed) return;
                m_PreparedFromLocalFile = true;
                m_PreparedLocalPath = localPath;
            }
            string requestJson = $"{{\"path\":\"{JsonEncodedText.Encode(localPath)}\",\"crc\":{m_Crc},\"reportCrc\":true}}";
            var opened = OpenNative(requestJson, out _, offMainThread: true);
            if (opened == null) return;

            List<(string File, List<YDocument> Docs)> preparedHeaders = null;
            string preparedHeadersError = null;
            try
            {
                token.ThrowIfCancellationRequested();
                ulong nativeId = opened.Value.GetProperty("id").GetUInt64();
                var files = new List<string>();
                foreach (var f in opened.Value.GetProperty("files").EnumerateArray())
                    if (f.GetProperty("serialized").GetBoolean())
                        files.Add(f.GetProperty("path").GetString());
                preparedHeaders = AssetBundle.ReadHeaderDocumentsOffMainThread(nativeId, files, token);
            }
            catch (OperationCanceledException)
            {
                CloseNativeHandle(opened.Value);
                throw;
            }
            catch (Exception e)
            {
                preparedHeadersError = e.Message;
            }

            string formPath = null;
            long formRequired = 0;
            bool formRewritten = false;
            string formWarning = null;
            if (m_Cached && !string.IsNullOrEmpty(m_PreparedCacheDir))
            {
                var cacheDir = m_PreparedCacheDir;
                var candidate = Path.Combine(cacheDir, BundleCaches.DownloadPrefix + Guid.NewGuid().ToString("N") + BundleCaches.FormSuffix);
                try
                {
                    token.ThrowIfCancellationRequested();
                    Directory.CreateDirectory(cacheDir);
                    string cacheReq = $"{{\"source\":\"{JsonEncodedText.Encode(localPath)}\",\"dest\":\"{JsonEncodedText.Encode(candidate)}\",\"compress\":{(m_PreparedCompressionEnabled ? "true" : "false")}}}";
                    var answer = JsonDocument.Parse(Native.Call("bundle-cache-form", cacheReq)).RootElement;
                    formRewritten = answer.TryGetProperty("rewritten", out var rw) && rw.ValueKind == JsonValueKind.True;
                    formRequired = answer.GetProperty("required").GetInt64();
                    formPath = candidate;
                }
                catch (OperationCanceledException)
                {
                    BundleCaches.TryDelete(candidate);
                    CloseNativeHandle(opened.Value);
                    throw;
                }
                catch (Exception e) when (e is IOException || e is UnauthorizedAccessException || e is InvalidOperationException)
                {
                    BundleCaches.TryDelete(candidate);
                    formWarning = $"Unbound: the AssetBundle '{m_Url}' could not be kept in the cache '{cacheDir}': {e.Message}";
                }
            }

            bool disposedAfterOpen = false;
            lock (m_StreamLock)
            {
                if (m_Disposed || token.IsCancellationRequested)
                {
                    disposedAfterOpen = true;
                }
                else
                {
                    m_Opened = opened;
                    m_PreparedHeaders = preparedHeaders;
                    m_PreparedHeadersError = preparedHeadersError;
                    m_PreparedFormPath = formPath;
                    m_PreparedFormRequired = formRequired;
                    m_PreparedFormRewritten = formRewritten;
                    m_PreparedFormWarning = formWarning;
                }
            }
            if (disposedAfterOpen)
            {
                if (formPath != null) BundleCaches.TryDelete(formPath);
                CloseNativeHandle(opened.Value);
                token.ThrowIfCancellationRequested();
                throw new UnityWebRequest.DownloadRejectedException();
            }
        }

        static void CloseNativeHandle(JsonElement opened)
        {
            try { Native.Call("bundle-close", $"{{\"id\":{opened.GetProperty("id").GetUInt64()}}}"); }
            catch (Exception) { }
        }

        internal override void End(bool received)
        {
            m_DownloadComplete = true;
            if (m_OpenLogMessage != null)
            {
                if (received) ConsoleLog.Append(m_OpenLogMessage);
                m_OpenLogMessage = null;
            }
            if (!received)
            {
                ReleasePreparedResources();
            }
            else if (m_PreparedFromLocalFile)
            {
                FinalizeLocalFileCache();
            }
            else if (m_Opened == null)
            {
                Receive();
            }
            if (received && m_Failure == null && m_AutoLoad && Make() is { } error)
            {
                m_Error = error;
                m_Failure = UnityWebRequest.Result.DataProcessingError;
            }
            base.End(received);
        }

        void ReleasePreparedResources()
        {
            JsonElement? opened;
            string formPath;
            lock (m_StreamLock)
            {
                opened = m_Opened;
                m_Opened = null;
                m_PreparedHeaders = null;
                m_PreparedHeadersError = null;
                formPath = m_PreparedFormPath;
                m_PreparedFormPath = null;
            }
            if (formPath != null) BundleCaches.TryDelete(formPath);
            if (opened is { } handle) CloseNativeHandle(handle);
        }

        void FinalizeLocalFileCache()
        {
            if (m_Opened is not { } opened || !m_Cached)
            {
                string unusedForm;
                lock (m_StreamLock)
                {
                    unusedForm = m_PreparedFormPath;
                    m_PreparedFormPath = null;
                }
                if (unusedForm != null) BundleCaches.TryDelete(unusedForm);
                return;
            }
            string formPath;
            long required;
            bool rewritten;
            string warning;
            string localPath;
            lock (m_StreamLock)
            {
                formPath = m_PreparedFormPath;
                m_PreparedFormPath = null;
                required = m_PreparedFormRequired;
                rewritten = m_PreparedFormRewritten;
                warning = m_PreparedFormWarning;
                m_PreparedFormWarning = null;
                localPath = m_PreparedLocalPath;
            }
            var store = BundleCaches.Current;
            bool sameTarget = string.Equals(store.Path, m_PreparedCacheDir, StringComparison.Ordinal)
                && BundleCaches.CompressionEnabled == m_PreparedCompressionEnabled;
            if (sameTarget && warning != null)
            {
                Debug.LogWarning(warning);
                if (formPath != null) BundleCaches.TryDelete(formPath);
                return;
            }
            if (sameTarget && formPath != null)
            {
                try
                {
                    var name = BundleCaches.NameOf(m_Url, m_Name);
                    if (!store.Reserve(required))
                    {
                        ConsoleLog.Append($"Not enough space in cache to write file '{Path.Combine(store.Path, name, m_Hash.ToString())}'.");
                    }
                    else
                    {
                        m_Version = store.Keep(name, m_Hash, formPath);
                    }
                }
                catch (Exception e) when (e is IOException || e is UnauthorizedAccessException || e is InvalidOperationException)
                {
                    Debug.LogWarning($"Unbound: the AssetBundle '{m_Url}' could not be kept in the cache '{store.Path}': {e.Message}");
                }
                finally
                {
                    BundleCaches.TryDelete(formPath);
                }
            }
            else
            {
                if (formPath != null) BundleCaches.TryDelete(formPath);
                if (!string.IsNullOrEmpty(localPath))
                    m_Version = Keep(localPath, out rewritten);
            }
            if (rewritten && m_Version != null && TryReopenCached(m_Version.DataPath) is { } cached)
            {
                m_Opened = cached;
                CloseNativeHandle(opened);
            }
        }

        /// <summary>Checks and opens the download and, for a cached request, keeps it.</summary>
        void Receive()
        {
            string download = m_Cached ? WriteDownload() : null;
            if (download == null && Native.HasCallBinary)
            {
                string requestJson = $"{{\"crc\":{m_Crc},\"reportCrc\":true}}";
                var span = new ReadOnlySpan<byte>(m_Stream.GetBuffer(), 0, (int)m_Stream.Length);
                m_Opened = OpenNativeBinary(requestJson, span, out _);
                m_Stream.SetLength(0);
                m_Stream.Capacity = 0;
                return;
            }
            string json = download != null
                ? $"{{\"path\":\"{JsonEncodedText.Encode(download)}\",\"crc\":{m_Crc},\"reportCrc\":true}}"
                : $"{{\"data\":\"{Convert.ToBase64String(m_Stream.GetBuffer(), 0, (int)m_Stream.Length)}\",\"crc\":{m_Crc},\"reportCrc\":true}}";
            // The archive opens (or is refused) from here on: the download is not needed any more.
            m_Stream.SetLength(0);
            m_Stream.Capacity = 0;
            try
            {
                m_Opened = OpenNative(json, out _);
                if (m_Opened is { } opened && download != null)
                {
                    m_Version = Keep(download, out bool rewritten);
                    // When the cache rewrote the archive (for example LZMA -> chunked LZ4), switch
                    // the open handle to the cached file and close the temporary download so we do
                    // not keep an unlinked LZMA archive open in RAM/disk.
                    if (rewritten && m_Version != null && TryReopenCached(m_Version.DataPath) is { } cached)
                    {
                        m_Opened = cached;
                        try { Native.Call("bundle-close", $"{{\"id\":{opened.GetProperty("id").GetUInt64()}}}"); }
                        catch (Exception) { }
                    }
                }
            }
            finally
            {
                if (download != null) BundleCaches.TryDelete(download);
            }
        }

        /// <summary>The download as a file next to the current cache, so keeping it is a move on one
        /// volume; null, with a warning, when it cannot be written (the bundle then loads from
        /// memory, not kept).</summary>
        string WriteDownload()
        {
            var store = BundleCaches.Current;
            var path = Path.Combine(store.Path, BundleCaches.DownloadPrefix + Guid.NewGuid().ToString("N"));
            try
            {
                Directory.CreateDirectory(store.Path);
                using (var file = File.Create(path)) m_Stream.WriteTo(file);
                return path;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                Debug.LogWarning($"Unbound: the AssetBundle '{m_Url}' cannot be kept in the cache '{store.Path}': {e.Message}");
                BundleCaches.TryDelete(path);
                return null;
            }
        }

        /// <summary>Opens an archive natively via binary FFI (zero Base64); null, with the
        /// handler's error and failure set, when it does not.</summary>
        JsonElement? OpenNativeBinary(string requestJson, ReadOnlySpan<byte> blob, out bool crcMismatch)
        {
            crcMismatch = false;
            long stageStart = StageProfile.BeginTimestamp();
            JsonElement info;
            try
            {
                info = JsonDocument.Parse(Native.CallBinary("bundle-open", requestJson, blob, out _)).RootElement;
            }
            catch (Exception e)
            {
                ConsoleLog.Append($"Unbound: the AssetBundle '{m_Url}' does not open: {e.Message}");
                m_Error = $"Failed to decompress data for the AssetBundle '{m_Url}'.";
                m_Failure = UnityWebRequest.Result.DataProcessingError;
                return null;
            }
            if (stageStart != 0L) m_StageOpenDurMs += StageProfile.ElapsedMsSince(stageStart);
            return FinishOpenNative(info, out crcMismatch);
        }

        /// <summary>Opens an archive natively; null, with the handler's error and failure set,
        /// when it does not.</summary>
        JsonElement? OpenNative(string requestJson, out bool crcMismatch, bool offMainThread = false)
        {
            crcMismatch = false;
            long stageStart = StageProfile.BeginTimestamp();
            JsonElement info;
            try
            {
                info = JsonDocument.Parse(Native.Call("bundle-open", requestJson)).RootElement;
            }
            catch (Exception e)
            {
                // The reason goes to the log file only: the Editor logs nothing here.
                string logMsg = $"Unbound: the AssetBundle '{m_Url}' does not open: {e.Message}";
                if (offMainThread) m_OpenLogMessage = logMsg;
                else ConsoleLog.Append(logMsg);
                m_Error = $"Failed to decompress data for the AssetBundle '{m_Url}'.";
                m_Failure = UnityWebRequest.Result.DataProcessingError;
                return null;
            }
            if (stageStart != 0L) m_StageOpenDurMs += StageProfile.ElapsedMsSince(stageStart);
            return FinishOpenNative(info, out crcMismatch);
        }

        JsonElement? FinishOpenNative(JsonElement info, out bool crcMismatch)
        {
            crcMismatch = false;
            if (!info.TryGetProperty("crcMismatch", out var mismatch)) return info;
            crcMismatch = true;
            m_Error = $"CRC Mismatch. Provided {mismatch.GetProperty("expected").GetUInt32():x}, calculated {mismatch.GetProperty("actual").GetUInt32():x} from data. Will not load AssetBundle '{m_Url}'";
            m_Failure = m_Redownload ? UnityWebRequest.Result.ConnectionError : UnityWebRequest.Result.DataProcessingError;
            return null;
        }

        /// <summary>Reopens a cached archive path whose CRC was already verified; returns null
        /// without disturbing handler error state if opening fails.</summary>
        static JsonElement? TryReopenCached(string dataPath)
        {
            try
            {
                string escaped = JsonEncodedText.Encode(dataPath).ToString();
                var info = JsonDocument.Parse(Native.Call("bundle-open", $"{{\"path\":\"{escaped}\",\"crc\":0,\"reportCrc\":true}}")).RootElement;
                return info.TryGetProperty("crcMismatch", out _) ? null : info;
            }
            catch (Exception)
            {
                return null;
            }
        }

        /// <summary>Keeps the download in the current cache when it has room for it.</summary>
        BundleCaches.Version Keep(string download, out bool rewritten)
        {
            rewritten = false;
            var store = BundleCaches.Current;
            var name = BundleCaches.NameOf(m_Url, m_Name);
            string form = null;
            try
            {
                // Stage the cache form inside `store.Path` (never next to `download`, which may be
                // a read-only project or StreamingAssets path) so keeping it is an atomic rename on
                // the cache volume and never writes into the source directory.
                Directory.CreateDirectory(store.Path);
                form = Path.Combine(store.Path, BundleCaches.DownloadPrefix + Guid.NewGuid().ToString("N") + BundleCaches.FormSuffix);
                string cacheReq = $"{{\"source\":\"{JsonEncodedText.Encode(download)}\",\"dest\":\"{JsonEncodedText.Encode(form)}\",\"compress\":{(BundleCaches.CompressionEnabled ? "true" : "false")}}}";
                var answer = JsonDocument.Parse(Native.Call("bundle-cache-form", cacheReq)).RootElement;
                rewritten = answer.TryGetProperty("rewritten", out var rw) && rw.ValueKind == JsonValueKind.True;
                if (!store.Reserve(answer.GetProperty("required").GetInt64()))
                {
                    ConsoleLog.Append($"Not enough space in cache to write file '{Path.Combine(store.Path, name, m_Hash.ToString())}'.");
                    return null;
                }
                // A version in use stays as it is; the download then loads without being kept.
                return store.Keep(name, m_Hash, form);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException || e is InvalidOperationException)
            {
                Debug.LogWarning($"Unbound: the AssetBundle '{m_Url}' could not be kept in the cache '{store.Path}': {e.Message}");
                return null;
            }
            finally
            {
                if (form != null) BundleCaches.TryDelete(form);
            }
        }

        /// <summary>Makes the AssetBundle object once; the loader's error when it is not made.</summary>
        string Make()
        {
            m_Made = true;
            if (m_Opened is not { } opened) return null;
            long stageStart = StageProfile.BeginTimestamp();
            m_Opened = null;
            var preparedHeaders = m_PreparedHeaders;
            var preparedHeadersError = m_PreparedHeadersError;
            m_PreparedHeaders = null;
            m_PreparedHeadersError = null;
            m_AssetBundle = AssetBundle.FromOpened(opened, m_Url, out var error, preparedHeaders, preparedHeadersError);
            if (m_AssetBundle != null && m_Version != null)
            {
                m_AssetBundle.m_CacheVersion = m_Version;
                BundleCaches.Use(m_Version);
            }
            if (stageStart != 0L)
                StageProfile.EmitAssetBundleLoad(m_Url, async: true, m_StageOpenDurMs + StageProfile.ElapsedMsSince(stageStart));
            return m_AssetBundle == null ? error : null;
        }

        internal override UnityWebRequest.Result? CompletionFailure => m_Failure;

        protected override byte[] GetData() => throw new NotSupportedException("Raw data access is not supported for asset bundles");

        protected override string GetText() => throw new NotSupportedException("String access is not supported for asset bundles");

        public override void Dispose()
        {
            JsonElement? opened;
            string formPath;
            lock (m_StreamLock)
            {
                base.Dispose();
                if (m_Stream.CanWrite)
                {
                    m_Stream.SetLength(0);
                    m_Stream.Capacity = 0;
                }
                m_Stream.Dispose();
                opened = m_Opened;
                m_Opened = null;
                m_PreparedHeaders = null;
                m_PreparedHeadersError = null;
                formPath = m_PreparedFormPath;
                m_PreparedFormPath = null;
            }
            if (formPath != null) BundleCaches.TryDelete(formPath);
            // An archive opened for a bundle nobody asked for is closed.
            if (opened is { } handle) CloseNativeHandle(handle);
        }

        public static AssetBundle GetContent(UnityWebRequest www) => GetCheckedDownloader<DownloadHandlerAssetBundle>(www).assetBundle;
    }

    public static partial class UnityWebRequestAssetBundle
    {
        static string UrlOf(Uri uri) => uri == null ? null : uri.IsAbsoluteUri ? uri.AbsoluteUri : uri.OriginalString;

        static UnityWebRequest Get(string uri, DownloadHandlerAssetBundle handler) =>
            new UnityWebRequest(uri, UnityWebRequest.kHttpVerbGET, handler, null);

        static UnityWebRequest Get(Uri uri, DownloadHandlerAssetBundle handler) =>
            new UnityWebRequest(uri, UnityWebRequest.kHttpVerbGET, handler, null);

        public static UnityWebRequest GetAssetBundle(string uri) => GetAssetBundle(uri, 0U);

        public static UnityWebRequest GetAssetBundle(Uri uri) => GetAssetBundle(uri, 0U);

        public static UnityWebRequest GetAssetBundle(string uri, uint crc) => Get(uri, new DownloadHandlerAssetBundle(uri, crc));

        public static UnityWebRequest GetAssetBundle(Uri uri, uint crc) => Get(uri, new DownloadHandlerAssetBundle(UrlOf(uri), crc));

        public static UnityWebRequest GetAssetBundle(string uri, uint version, uint crc) => Get(uri, new DownloadHandlerAssetBundle(uri, version, crc));

        public static UnityWebRequest GetAssetBundle(Uri uri, uint version, uint crc) => Get(uri, new DownloadHandlerAssetBundle(UrlOf(uri), version, crc));

        public static UnityWebRequest GetAssetBundle(string uri, Hash128 hash, uint crc = 0U) => Get(uri, new DownloadHandlerAssetBundle(uri, hash, crc));

        public static UnityWebRequest GetAssetBundle(Uri uri, Hash128 hash, uint crc = 0U) => Get(uri, new DownloadHandlerAssetBundle(UrlOf(uri), hash, crc));

        public static UnityWebRequest GetAssetBundle(string uri, CachedAssetBundle cachedAssetBundle, uint crc = 0U) =>
            Get(uri, new DownloadHandlerAssetBundle(uri, cachedAssetBundle, crc));

        public static UnityWebRequest GetAssetBundle(Uri uri, CachedAssetBundle cachedAssetBundle, uint crc = 0U) =>
            Get(uri, new DownloadHandlerAssetBundle(UrlOf(uri), cachedAssetBundle, crc));
    }
}
