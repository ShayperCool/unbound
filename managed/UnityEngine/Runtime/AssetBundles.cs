using System;
using System.Buffers;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.Json;
using Unbound.Runtime;
using BundleEntry = (string Name, int PreloadIndex, int PreloadSize, long Asset);

namespace UnityEngine
{
    /// <summary>
    /// An AssetBundle the Editor built (UnityFS: uncompressed, LZ4 or LZMA): its archive stays open on
    /// the native side; its AssetBundle object lists its assets (by stored path) or scenes. The
    /// objects of its serialized files are made when an asset is first loaded, so references into
    /// bundles loaded after it (its dependencies) resolve, as in Unity.
    /// </summary>
    [global::UnityEngine.@ExcludeFromPresetAttribute] public partial class AssetBundle : Object
    {
        internal ulong m_NativeId;
        internal readonly List<string> m_Files = new List<string>();
        internal readonly List<BundleEntry> m_Container = new();
        internal readonly List<long> m_PreloadTable = new List<long>();
        internal readonly List<bool> m_PreloadIsLocal = new List<bool>();
        internal string m_AssetFile;
        internal bool m_IsStreamedScene;
        /// <summary>The serialized <c>m_PathFlags</c>: which names find an asset (see <see cref="Lookup"/>).</summary>
        internal int m_PathFlags = PathFlagsAll;
        /// <summary>The AssetBundle cache version it was loaded from, in use until it unloads.</summary>
        internal BundleCaches.Version m_CacheVersion;
        internal readonly List<(string Path, string Key)> m_Scenes = new List<(string, string)>();
        internal readonly List<(string Path, string File)> m_SceneHashes = new List<(string, string)>();
        static readonly List<AssetBundle> s_Loaded = new List<AssetBundle>();
        static readonly List<PendingFileLoad> s_PendingFileLoads = new List<PendingFileLoad>();

        public AssetBundle() { }

        public bool isStreamedSceneAssetBundle => m_IsStreamedScene;

        public static uint memoryBudgetKB { get; set; }

        public static IEnumerable<AssetBundle> GetAllLoadedAssetBundles() => s_Loaded.ToArray();

        internal static AssetBundle[] GetAllLoadedAssetBundles_Native() => s_Loaded.ToArray();

        public static void UnloadAllAssetBundles(bool unloadAllObjects)
        {
            PendingFileLoad[] pending;
            lock (s_PendingFileLoads)
            {
                pending = s_PendingFileLoads.Count > 0 ? s_PendingFileLoads.ToArray() : Array.Empty<PendingFileLoad>();
                s_PendingFileLoads.Clear();
            }
            for (int i = 0; i < pending.Length; i++) pending[i].Discard();
            var loaded = s_Loaded.ToArray();
            try
            {
                for (int i = 0; i < loaded.Length; i++) loaded[i].UnloadInternal(unloadAllObjects, reclaimNative: false);
            }
            finally
            {
                if (unloadAllObjects && loaded.Length > 0) ReclaimAfterUnload();
            }
        }

        // ------------------------------------------------------------ loading

        public static AssetBundle LoadFromFile(string path) => LoadFromFile(path, 0, 0);
        public static AssetBundle LoadFromFile(string path, uint crc) => LoadFromFile(path, crc, 0);
        public static AssetBundle LoadFromFile(string path, uint crc, ulong offset) => LoadFromFile_Internal(path, crc, offset);

        internal static AssetBundle LoadFromFile_Internal(string path, uint crc, ulong offset) =>
            LoadFromFile_Internal(path, crc, offset, async: false);

        internal static bool AllowOffMainFileLoadInTests;

        static bool IsAndroidPackedPath(string path) =>
            ProjectInfo.IsAndroidPlayer
            && !string.IsNullOrEmpty(ProjectInfo.UnboundDirectoryPath)
            && path.StartsWith(ProjectInfo.UnboundDirectoryPath, StringComparison.Ordinal);

        static bool CanLoadFromFileOffMainThread() =>
            AllowOffMainFileLoadInTests
            || (Native.HasCall && Native.CallOverride == null && Native.DocumentLoaderOverride == null);

        static void LogAndroidDirectOpenFailure(string path, string message)
        {
            if (message != null && message.IndexOf("Unable to open archive file", StringComparison.Ordinal) >= 0)
            {
                LoadErrors.Unreadable($"Unable to open archive file: {path}", Path.GetFileName(path));
                return;
            }
            if (message != null
                && (message.IndexOf("not a UnityFS AssetBundle", StringComparison.Ordinal) >= 0
                    || message.IndexOf("truncated bundle", StringComparison.Ordinal) >= 0
                    || message.IndexOf("offset lies past", StringComparison.Ordinal) >= 0
                    || message.IndexOf("archive slice", StringComparison.Ordinal) >= 0))
            {
                LoadErrors.Unreadable($"Unable to read header from archive file: {path}", Path.GetFileName(path));
                return;
            }
            Debug.LogError($"Failed to read data for the AssetBundle '{path}'. ({message})");
        }

        internal static AssetBundle LoadFromFile_Internal(string path, uint crc, ulong offset, bool async)
        {
            long stageStart = StageProfile.BeginTimestamp();
            try
            {
                if (string.IsNullOrEmpty(path))
                {
                    LoadErrors.Unreadable($"Unable to open archive file: {path}", Path.GetFileName(path ?? ""));
                    return null;
                }
                if (!File.Exists(path))
                {
                    if (IsAndroidPackedPath(path))
                    {
                        string escapedAndroidPath = JsonEncodedText.Encode(path).ToString();
                        return OpenAndroidDirect(
                            $"{{\"path\":\"{escapedAndroidPath}\",\"offset\":{offset},\"crc\":{crc}}}",
                            path);
                    }
                    LoadErrors.Unreadable($"Unable to open archive file: {path}", Path.GetFileName(path));
                    return null;
                }
                if (!LoadErrors.IsArchive(path, offset))
                {
                    LoadErrors.Unreadable($"Unable to read header from archive file: {path}", Path.GetFileName(path));
                    return null;
                }
                string escapedPath = JsonEncodedText.Encode(Path.GetFullPath(path)).ToString();
                return Open($"{{\"path\":\"{escapedPath}\",\"offset\":{offset},\"crc\":{crc}}}", path);
            }
            finally
            {
                if (stageStart != 0L)
                    StageProfile.EmitAssetBundleLoad(path, async, StageProfile.ElapsedMsSince(stageStart));
            }
        }

        public static AssetBundle LoadFromMemory(byte[] binary) => LoadFromMemory(binary, 0);
        public static AssetBundle LoadFromMemory(byte[] binary, uint crc) => LoadFromMemory_Internal(binary, crc);

        internal static AssetBundle LoadFromMemory_Internal(byte[] binary, uint crc) =>
            LoadFromMemory_Internal(binary, crc, async: false);

        internal static AssetBundle LoadFromMemory_Internal(byte[] binary, uint crc, bool async)
        {
            if (binary == null) return null;
            long stageStart = StageProfile.BeginTimestamp();
            try
            {
                if (!LoadErrors.IsArchive(binary))
                {
                    Debug.LogError($"Failed to decompress data for the AssetBundle '{LoadErrors.Memory}'.");
                    return null;
                }
                return OpenBytes(binary, crc, LoadErrors.Memory);
            }
            finally
            {
                if (stageStart != 0L)
                    StageProfile.EmitAssetBundleLoad(LoadErrors.Memory, async, StageProfile.ElapsedMsSince(stageStart));
            }
        }

        static AssetBundle OpenBytes(ReadOnlySpan<byte> binary, uint crc, string description)
        {
            if (Native.HasCallBinary)
                return OpenBinary($"{{\"crc\":{crc}}}", binary, description);
            return Open($"{{\"data\":\"{Convert.ToBase64String(binary)}\",\"crc\":{crc}}}", description);
        }

        public static AssetBundle LoadFromStream(Stream stream) => LoadFromStream(stream, 0, 0);
        public static AssetBundle LoadFromStream(Stream stream, uint crc) => LoadFromStream(stream, crc, 0);
        public static AssetBundle LoadFromStream(Stream stream, uint crc, uint managedReadBufferSize) => LoadFromStreamInternal(stream, crc, managedReadBufferSize);

        internal static void ValidateLoadFromStream(Stream stream)
        {
            // The release's reference assemblies pass the message as the parameter name here.
            if (stream == null) throw new ArgumentNullException("ManagedStream object must be non-null", nameof(stream));
            if (!stream.CanRead) throw new ArgumentException("ManagedStream object must be readable (stream.CanRead must return true)", nameof(stream));
            if (!stream.CanSeek) throw new ArgumentException("ManagedStream object must be seekable (stream.CanSeek must return true)", nameof(stream));
        }

        internal static AssetBundle LoadFromStreamInternal(Stream stream, uint crc, uint managedReadBufferSize) =>
            LoadFromStreamInternal(stream, crc, managedReadBufferSize, async: false);

        internal static AssetBundle LoadFromStreamInternal(Stream stream, uint crc, uint managedReadBufferSize, bool async)
        {
            ValidateLoadFromStream(stream);
            long stageStart = StageProfile.BeginTimestamp();
            try
            {
                if (stream.GetType() == typeof(MemoryStream) && stream is MemoryStream ms && ms.TryGetBuffer(out var msSeg))
                {
                    long pos = ms.Position;
                    long remaining = ms.Length - pos;
                    if (pos >= 0 && pos <= ms.Length && remaining <= int.MaxValue && msSeg.Offset + pos + remaining <= msSeg.Array.Length)
                    {
                        var direct = new ReadOnlySpan<byte>(msSeg.Array, msSeg.Offset + (int)pos, (int)remaining);
                        ms.Position = ms.Length;
                        if (!LoadErrors.IsArchive(direct))
                        {
                            // A stream is read as an archive file without a path.
                            LoadErrors.Unreadable("Unable to read header from archive file: ", LoadErrors.Stream);
                            return null;
                        }
                        return OpenBytes(direct, crc, LoadErrors.Stream);
                    }
                }
                int initialCapacity = 0;
                if (stream.CanSeek)
                {
                    long remaining = stream.Length - stream.Position;
                    if (remaining > 0 && remaining <= int.MaxValue)
                        initialCapacity = (int)remaining;
                }
                using var memory = initialCapacity > 0 ? new MemoryStream(initialCapacity) : new MemoryStream();
                stream.CopyTo(memory);
                ReadOnlySpan<byte> binary = memory.TryGetBuffer(out var seg)
                    ? new ReadOnlySpan<byte>(seg.Array, seg.Offset, seg.Count)
                    : memory.ToArray();
                if (!LoadErrors.IsArchive(binary))
                {
                    // A stream is read as an archive file without a path.
                    LoadErrors.Unreadable("Unable to read header from archive file: ", LoadErrors.Stream);
                    return null;
                }
                return OpenBytes(binary, crc, LoadErrors.Stream);
            }
            finally
            {
                if (stageStart != 0L)
                    StageProfile.EmitAssetBundleLoad(LoadErrors.Stream, async, StageProfile.ElapsedMsSince(stageStart));
            }
        }

        /// <summary>The errors of a load that finds no archive, as the Unity 6000.0.71f1 Editor
        /// logs them (tests/projects/apierrors `bundle.*`): a file or a stream fails to read, with
        /// the bundle named after the file; bytes in memory fail to decompress.</summary>
        static class LoadErrors
        {
            internal const string Memory = "Memory";
            internal const string Stream = "IO.Stream";

            static readonly byte[][] s_Signatures =
                { "UnityFS\0"u8.ToArray(), "UnityWeb\0"u8.ToArray(), "UnityRaw\0"u8.ToArray(), "UnityArchive\0"u8.ToArray() };

            /// <summary>Whether the data starts with an archive signature; what follows is the
            /// native side's to read and report.</summary>
            internal static bool IsArchive(ReadOnlySpan<byte> head)
            {
                foreach (var signature in s_Signatures)
                    if (head.StartsWith(signature)) return true;
                return false;
            }

            internal static bool IsArchive(string path, ulong offset)
            {
                Span<byte> head = stackalloc byte[16];
                try
                {
                    using var file = File.OpenRead(path);
                    if (offset > (ulong)file.Length) return false;
                    file.Position = (long)offset;
                    return IsArchive(head[..file.Read(head)]);
                }
                catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { return false; }
            }

            internal static void Unreadable(string error, string name)
            {
                Debug.LogError(error);
                Debug.LogError($"Failed to read data for the AssetBundle '{name}'.");
            }
        }

        public static AssetBundleCreateRequest LoadFromFileAsync(string path) => LoadFromFileAsync(path, 0, 0);
        public static AssetBundleCreateRequest LoadFromFileAsync(string path, uint crc) => LoadFromFileAsync(path, crc, 0);
        public static AssetBundleCreateRequest LoadFromFileAsync(string path, uint crc, ulong offset) => LoadFromFileAsync_Internal(path, crc, offset);
        internal static AssetBundleCreateRequest LoadFromFileAsync_Internal(string path, uint crc, ulong offset)
        {
            if (string.IsNullOrEmpty(path) || !CanLoadFromFileOffMainThread())
                return Request(LoadFromFile_Internal(path, crc, offset, async: true));

            bool existsOnDisk = File.Exists(path);
            bool androidDirect = !existsOnDisk && IsAndroidPackedPath(path);
            if (!existsOnDisk && !androidDirect)
                return Request(LoadFromFile_Internal(path, crc, offset, async: true));

            string fullPath = androidDirect ? path : Path.GetFullPath(path);
            return EnqueueAsyncBundleLoad(path, () => PrepareFileLoadOffMainThread(path, fullPath, crc, offset, androidDirect));
        }

        static AssetBundleCreateRequest EnqueueAsyncBundleLoad(string description, Func<PreparedFileLoad> prepareOffMain)
        {
            long stageStart = StageProfile.BeginTimestamp();
            var pending = new PendingFileLoad();
            lock (s_PendingFileLoads) s_PendingFileLoads.Add(pending);
            var task = System.Threading.Tasks.Task.Run(() =>
            {
                var prepared = prepareOffMain();
                pending.SetPrepared(prepared);
            });

            var state = new AssetBundleCreateRequestState();
            state.IsReadyToComplete = () => task.IsCompleted;
            state.OnDiscard = () =>
            {
                lock (s_PendingFileLoads) s_PendingFileLoads.Remove(pending);
                pending.Discard();
            };
            state.BeforeComplete = () =>
            {
                if (state.Finalized) return;
                state.Finalized = true;
                state.OnDiscard = null;
                try
                {
                    task.GetAwaiter().GetResult();
                }
                catch (Exception e)
                {
                    lock (s_PendingFileLoads) s_PendingFileLoads.Remove(pending);
                    pending.Discard();
                    Debug.LogError($"Failed to read data for the AssetBundle '{description}'. ({e.Message})");
                    state.AssetBundle = null;
                    state.CompletionProgress = 0f;
                    if (stageStart != 0L)
                        StageProfile.EmitAssetBundleLoad(description, async: true, StageProfile.ElapsedMsSince(stageStart));
                    return;
                }
                lock (s_PendingFileLoads) s_PendingFileLoads.Remove(pending);
                if (!pending.TryClaim(out var prepared) || prepared == null)
                {
                    state.AssetBundle = null;
                    state.CompletionProgress = 0f;
                    if (stageStart != 0L)
                        StageProfile.EmitAssetBundleLoad(description, async: true, StageProfile.ElapsedMsSince(stageStart));
                    return;
                }
                var bundle = FinalizePreparedFileLoadOnMainThread(prepared, description);
                state.AssetBundle = bundle;
                state.CompletionProgress = bundle == null ? 0f : 1f;
                if (stageStart != 0L)
                    StageProfile.EmitAssetBundleLoad(description, async: true, StageProfile.ElapsedMsSince(stageStart));
            };
            var request = AsyncOperation.BindState(new AssetBundleCreateRequest(), state, completionProgress: 1f);
            AsyncOperations.CompleteAsAssetLoad(request);
            return request;
        }

        static void CloseNativeQuietly(ulong nativeId)
        {
            if (nativeId == 0) return;
            try { Native.Call("bundle-close", $"{{\"id\":{nativeId}}}"); }
            catch (Exception) { }
        }

        /// <summary>Synchronizes ownership of an off-main-thread native bundle handle between the
        /// background preparation worker, main-thread finalization, and invalidation paths
        /// (<see cref="UnloadAllAssetBundles"/> / scene queue teardown).</summary>
        sealed class PendingFileLoad
        {
            readonly object m_Gate = new object();
            PreparedFileLoad m_Prepared;
            bool m_Claimed;
            bool m_Discarded;

            internal void SetPrepared(PreparedFileLoad prepared)
            {
                ulong closeId = 0;
                lock (m_Gate)
                {
                    if (m_Discarded)
                        closeId = prepared != null ? prepared.NativeId : 0;
                    else
                        m_Prepared = prepared;
                }
                if (closeId != 0) CloseNativeQuietly(closeId);
            }

            internal void Discard()
            {
                ulong closeId = 0;
                lock (m_Gate)
                {
                    if (m_Discarded || m_Claimed) return;
                    m_Discarded = true;
                    if (m_Prepared != null)
                    {
                        closeId = m_Prepared.NativeId;
                        m_Prepared = null;
                    }
                }
                if (closeId != 0) CloseNativeQuietly(closeId);
            }

            internal bool TryClaim(out PreparedFileLoad prepared)
            {
                lock (m_Gate)
                {
                    if (m_Discarded || m_Claimed)
                    {
                        prepared = null;
                        return false;
                    }
                    m_Claimed = true;
                    prepared = m_Prepared;
                    m_Prepared = null;
                    return true;
                }
            }
        }

        sealed class PreparedFileLoad
        {
            internal ulong NativeId;
            internal List<string> Files;
            internal List<(string File, List<YDocument> Docs)> HeaderDocs;
            internal bool MissingFile;
            internal bool InvalidHeader;
            internal bool InvalidMemoryArchive;
            internal bool InvalidStreamArchive;
            internal bool AndroidDirect;
            internal string OpenError;
            internal string ReadContentsError;
        }

        static PreparedFileLoad OpenAndReadHeadersOffMainThread(
            string responseJson, bool androidDirect)
        {
            ulong id = 0;
            List<string> files;
            try
            {
                using var doc = JsonDocument.Parse(responseJson);
                var info = doc.RootElement;
                id = info.GetProperty("id").GetUInt64();
                files = new List<string>();
                foreach (var f in info.GetProperty("files").EnumerateArray())
                    if (f.GetProperty("serialized").GetBoolean())
                        files.Add(f.GetProperty("path").GetString());
            }
            catch (Exception e)
            {
                return new PreparedFileLoad { AndroidDirect = androidDirect, OpenError = e.Message };
            }

            List<(string File, List<YDocument> Docs)> headerDocs;
            try
            {
                headerDocs = ReadHeaderDocumentsOffMainThread(id, files);
            }
            catch (Exception e)
            {
                CloseNativeQuietly(id);
                return new PreparedFileLoad { ReadContentsError = e.Message };
            }

            return new PreparedFileLoad
            {
                NativeId = id,
                Files = files,
                HeaderDocs = headerDocs,
            };
        }

        static PreparedFileLoad PrepareBytesLoadOffMainThread(
            ReadOnlySpan<byte> binary, uint crc, bool fromStream)
        {
            if (!LoadErrors.IsArchive(binary))
            {
                return fromStream
                    ? new PreparedFileLoad { InvalidStreamArchive = true }
                    : new PreparedFileLoad { InvalidMemoryArchive = true };
            }
            string responseJson;
            try
            {
                responseJson = Native.HasCallBinary
                    ? Native.CallBinary("bundle-open", $"{{\"crc\":{crc}}}", binary, out _)
                    : Native.Call("bundle-open", $"{{\"data\":\"{Convert.ToBase64String(binary)}\",\"crc\":{crc}}}");
            }
            catch (Exception e)
            {
                return new PreparedFileLoad { OpenError = e.Message };
            }
            return OpenAndReadHeadersOffMainThread(responseJson, androidDirect: false);
        }

        static PreparedFileLoad PrepareStreamLoadOffMainThread(Stream stream, uint crc)
        {
            int initialCapacity = 0;
            if (stream.CanSeek)
            {
                long remaining = stream.Length - stream.Position;
                if (remaining > 0 && remaining <= int.MaxValue)
                    initialCapacity = (int)remaining;
            }
            using var memory = initialCapacity > 0 ? new MemoryStream(initialCapacity) : new MemoryStream();
            stream.CopyTo(memory);
            ReadOnlySpan<byte> binary = memory.TryGetBuffer(out var seg)
                ? new ReadOnlySpan<byte>(seg.Array, seg.Offset, seg.Count)
                : memory.ToArray();
            return PrepareBytesLoadOffMainThread(binary, crc, fromStream: true);
        }

        static PreparedFileLoad PrepareFileLoadOffMainThread(
            string path, string fullPath, uint crc, ulong offset, bool androidDirect)
        {
            if (!androidDirect)
            {
                if (!File.Exists(fullPath))
                    return new PreparedFileLoad { MissingFile = true };
                if (!LoadErrors.IsArchive(fullPath, offset))
                    return new PreparedFileLoad { InvalidHeader = true };
            }
            string escapedPath = JsonEncodedText.Encode(fullPath).ToString();
            string requestJson = $"{{\"path\":\"{escapedPath}\",\"offset\":{offset},\"crc\":{crc}}}";
            string responseJson;
            try
            {
                responseJson = Native.Call("bundle-open", requestJson);
            }
            catch (Exception e)
            {
                return new PreparedFileLoad { AndroidDirect = androidDirect, OpenError = e.Message };
            }
            return OpenAndReadHeadersOffMainThread(responseJson, androidDirect);
        }

        internal static List<(string File, List<YDocument> Docs)> ReadHeaderDocumentsOffMainThread(
            ulong id, List<string> files, System.Threading.CancellationToken token = default)
        {
            var fileSet = new HashSet<string>(files, StringComparer.OrdinalIgnoreCase);
            var headerDocs = new List<(string File, List<YDocument> Docs)>();
            foreach (var file in files)
            {
                token.ThrowIfCancellationRequested();
                bool isScene = !file.EndsWith(".sharedAssets", StringComparison.OrdinalIgnoreCase)
                    && (file.StartsWith("BuildPlayer-", StringComparison.Ordinal)
                        || fileSet.Contains(file + ".sharedAssets"));
                if (isScene) continue;
                List<YDocument> docs;
                try
                {
                    docs = Native.LoadDocuments($"bundle:header:{id}/{file}");
                }
                catch (InvalidOperationException)
                {
                    docs = Native.LoadDocuments($"bundle:{id}/{file}");
                }
                headerDocs.Add((file, docs));
            }
            return headerDocs;
        }

        static AssetBundle FinalizePreparedFileLoadOnMainThread(PreparedFileLoad prepared, string path)
        {
            if (prepared.MissingFile)
            {
                LoadErrors.Unreadable($"Unable to open archive file: {path}", Path.GetFileName(path));
                return null;
            }
            if (prepared.InvalidHeader)
            {
                LoadErrors.Unreadable($"Unable to read header from archive file: {path}", Path.GetFileName(path));
                return null;
            }
            if (prepared.InvalidMemoryArchive)
            {
                Debug.LogError($"Failed to decompress data for the AssetBundle '{LoadErrors.Memory}'.");
                return null;
            }
            if (prepared.InvalidStreamArchive)
            {
                LoadErrors.Unreadable("Unable to read header from archive file: ", LoadErrors.Stream);
                return null;
            }
            if (prepared.OpenError != null)
            {
                if (prepared.AndroidDirect)
                    LogAndroidDirectOpenFailure(path, prepared.OpenError);
                else
                    Debug.LogError($"Failed to read data for the AssetBundle '{path}'. ({prepared.OpenError})");
                return null;
            }
            if (prepared.ReadContentsError != null)
            {
                Debug.LogError($"Failed to read the AssetBundle '{path}': {prepared.ReadContentsError}");
                return null;
            }
            foreach (var other in s_Loaded)
                if (HasSharedFile(other.m_Files, prepared.Files))
                {
                    try { Native.Call("bundle-close", $"{{\"id\":{prepared.NativeId}}}"); }
                    catch (Exception) { }
                    Debug.LogError($"The AssetBundle '{path}' can't be loaded because another AssetBundle with the same files is already loaded.");
                    return null;
                }
            AssetBundle bundle;
            using (Compat.SceneFileInstanceIdsMeasured ? ObjectRegistry.AsAssets() : default)
                bundle = new AssetBundle { m_NativeId = prepared.NativeId, IsPersistentAsset = Compat.SceneFileInstanceIdsMeasured };
            bundle.m_Files.AddRange(prepared.Files);
            try
            {
                bundle.ApplyHeaderDocuments(prepared.HeaderDocs);
            }
            catch (Exception e)
            {
                bundle.m_Destroyed = true;
                ObjectRegistry.Unregister(bundle);
                try { Native.Call("bundle-close", $"{{\"id\":{prepared.NativeId}}}"); }
                catch (Exception) { }
                Debug.LogError($"Failed to read the AssetBundle '{path}': {e.Message}");
                return null;
            }
            s_Loaded.Add(bundle);
            return bundle;
        }

        public static AssetBundleCreateRequest LoadFromMemoryAsync(byte[] binary) => LoadFromMemoryAsync(binary, 0);
        public static AssetBundleCreateRequest LoadFromMemoryAsync(byte[] binary, uint crc) => LoadFromMemoryAsync_Internal(binary, crc);
        internal static AssetBundleCreateRequest LoadFromMemoryAsync_Internal(byte[] binary, uint crc)
        {
            // No data makes no request (tests/projects/apierrors `bundle.load_memory_async_null_request`).
            if (binary == null) return null;
            if (!CanLoadFromFileOffMainThread())
                return Request(LoadFromMemory_Internal(binary, crc, async: true));
            // Snapshot caller bytes synchronously before handing off to a background worker,
            // matching Unity's synchronous copy at the native boundary so caller buffer reuse
            // or mutation cannot race with off-main decompression.
            var snapshot = binary.Length == 0 ? Array.Empty<byte>() : new byte[binary.Length];
            if (binary.Length > 0) Buffer.BlockCopy(binary, 0, snapshot, 0, binary.Length);
            return EnqueueAsyncBundleLoad(LoadErrors.Memory, () => PrepareBytesLoadOffMainThread(snapshot, crc, fromStream: false));
        }

        public static AssetBundleCreateRequest LoadFromStreamAsync(Stream stream) => LoadFromStreamAsync(stream, 0, 0);
        public static AssetBundleCreateRequest LoadFromStreamAsync(Stream stream, uint crc) => LoadFromStreamAsync(stream, crc, 0);
        public static AssetBundleCreateRequest LoadFromStreamAsync(Stream stream, uint crc, uint managedReadBufferSize) => LoadFromStreamAsyncInternal(stream, crc, managedReadBufferSize);
        internal static AssetBundleCreateRequest LoadFromStreamAsyncInternal(Stream stream, uint crc, uint managedReadBufferSize)
        {
            ValidateLoadFromStream(stream);
            if (!CanLoadFromFileOffMainThread())
                return Request(LoadFromStreamInternal(stream, crc, managedReadBufferSize, async: true));
            if (stream.GetType() == typeof(MemoryStream) && stream is MemoryStream ms && ms.TryGetBuffer(out var msSeg))
            {
                long pos = ms.Position;
                long remaining = ms.Length - pos;
                if (pos >= 0 && pos <= ms.Length && remaining <= int.MaxValue && msSeg.Offset + pos + remaining <= msSeg.Array.Length)
                {
                    int offset = msSeg.Offset + (int)pos;
                    int count = (int)remaining;
                    var snapshot = count == 0 ? Array.Empty<byte>() : new byte[count];
                    if (count > 0) Buffer.BlockCopy(msSeg.Array, offset, snapshot, 0, count);
                    ms.Position = ms.Length;
                    return EnqueueAsyncBundleLoad(LoadErrors.Stream, () => PrepareBytesLoadOffMainThread(snapshot, crc, fromStream: true));
                }
            }
            return EnqueueAsyncBundleLoad(LoadErrors.Stream, () => PrepareStreamLoadOffMainThread(stream, crc));
        }

        static AssetBundleCreateRequest Request(AssetBundle bundle)
        {
            var request = AsyncOperation.BindState(new AssetBundleCreateRequest(),
                new AssetBundleCreateRequestState { AssetBundle = bundle },
                completionProgress: bundle == null ? 0f : 1f);
            AsyncOperations.CompleteAsAssetLoad(request);
            return request;
        }

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Method CreateFromFile has been renamed to LoadFromFile (UnityUpgradable) -> LoadFromFile(*)", true)]
        public static AssetBundle CreateFromFile(string path) => LoadFromFile(path);

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Method CreateFromMemory has been renamed to LoadFromMemoryAsync (UnityUpgradable) -> LoadFromMemoryAsync(*)", true)]
        public static AssetBundleCreateRequest CreateFromMemory(byte[] binary) => LoadFromMemoryAsync(binary);

        [global::System.@ObsoleteAttribute("Method CreateFromMemoryImmediate has been renamed to LoadFromMemory (UnityUpgradable) -> LoadFromMemory(*)", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)]
        public static AssetBundle CreateFromMemoryImmediate(byte[] binary) => LoadFromMemory(binary);

        /// <summary>Opens an archive on the native side and reads its AssetBundle object. A nonzero
        /// `crc` in the request is checked there against the uncompressed content before the archive
        /// is registered; a mismatch is reported and gives null, like any other failure to open.</summary>
        static AssetBundle Open(string request, string description)
        {
            JsonElement info;
            try
            {
                info = JsonDocument.Parse(Native.Call("bundle-open", request)).RootElement;
            }
            catch (Exception e)
            {
                Debug.LogError($"Failed to read data for the AssetBundle '{description}'. ({e.Message})");
                return null;
            }
            return FromOpened(info, description, out _);
        }

        static AssetBundle OpenAndroidDirect(string request, string path)
        {
            try
            {
                using var doc = JsonDocument.Parse(Native.Call("bundle-open", request));
                return FromOpened(doc.RootElement, path, out _);
            }
            catch (Exception e)
            {
                LogAndroidDirectOpenFailure(path, e.Message);
                return null;
            }
        }

        static AssetBundle OpenBinary(string request, ReadOnlySpan<byte> blob, string description)
        {
            JsonElement info;
            try
            {
                info = JsonDocument.Parse(Native.CallBinary("bundle-open", request, blob, out _)).RootElement;
            }
            catch (Exception e)
            {
                Debug.LogError($"Failed to read data for the AssetBundle '{description}'. ({e.Message})");
                return null;
            }
            return FromOpened(info, description, out _);
        }

        static bool HasSharedFile(List<string> a, List<string> b)
        {
            for (int i = 0; i < a.Count; i++)
                for (int j = 0; j < b.Count; j++)
                    if (string.Equals(a[i], b[j], StringComparison.Ordinal)) return true;
            return false;
        }

        /// <summary>The AssetBundle of an archive the native side has opened (`bundle-open`'s
        /// answer). Null, with the reason logged and given in <paramref name="error"/>, when
        /// another bundle of the same files is loaded or its contents do not read; the archive is
        /// closed then.</summary>
        internal static AssetBundle FromOpened(JsonElement info, string description, out string error,
            List<(string File, List<YDocument> Docs)> preparedHeaders = null, string preparedHeadersError = null)
        {
            error = null;
            ulong id = info.GetProperty("id").GetUInt64();
            var files = new List<string>();
            foreach (var f in info.GetProperty("files").EnumerateArray())
                if (f.GetProperty("serialized").GetBoolean()) files.Add(f.GetProperty("path").GetString());
            // Another bundle of the same files is loaded: Unity refuses.
            foreach (var other in s_Loaded)
                if (HasSharedFile(other.m_Files, files))
                {
                    Native.Call("bundle-close", $"{{\"id\":{id}}}");
                    error = $"The AssetBundle '{description}' can't be loaded because another AssetBundle with the same files is already loaded.";
                    Debug.LogError(error);
                    return null;
                }
            if (preparedHeadersError != null)
            {
                Native.Call("bundle-close", $"{{\"id\":{id}}}");
                error = $"Failed to read the AssetBundle '{description}': {preparedHeadersError}";
                Debug.LogError(error);
                return null;
            }
            AssetBundle bundle;
            using (Compat.SceneFileInstanceIdsMeasured ? ObjectRegistry.AsAssets() : default)
                bundle = new AssetBundle { m_NativeId = id, IsPersistentAsset = Compat.SceneFileInstanceIdsMeasured };
            bundle.m_Files.AddRange(files);
            try
            {
                if (preparedHeaders != null) bundle.ApplyHeaderDocuments(preparedHeaders);
                else bundle.ReadContents();
            }
            catch (Exception e)
            {
                bundle.m_Destroyed = true;
                ObjectRegistry.Unregister(bundle);
                Native.Call("bundle-close", $"{{\"id\":{id}}}");
                error = $"Failed to read the AssetBundle '{description}': {e.Message}";
                Debug.LogError(error);
                return null;
            }
            s_Loaded.Add(bundle);
            return bundle;
        }

        void ApplyHeaderDocuments(List<(string File, List<YDocument> Docs)> headerDocs)
        {
            foreach (var (file, documents) in headerDocs)
            {
                BundleFiles.RegisterScripts(file, documents);
                BundleFiles.Register(this, file, documents);
                foreach (var doc in documents)
                {
                    if (doc.ClassId != 142) continue;
                    var body = doc.Body;
                    m_AssetFile = file;
                    ReadContentsDocument(body);
                }
            }
            if (m_IsStreamedScene)
                PopulateStreamedScenes();
        }

        /// <summary>The AssetBundle object (the files' class 142 document): the container, the
        /// preload table, whether it holds scenes; the scripts the files name.</summary>
        void ReadContents()
        {
            var fileSet = new HashSet<string>(m_Files, StringComparer.OrdinalIgnoreCase);
            foreach (var file in m_Files)
            {
                // A built scene's documents load with the scene (its scripts are its shared assets').
                // Legacy BuildPipeline names scene files `BuildPlayer-<Name>`; Scriptable Build
                // Pipeline / Addressables names them `CAB-<hash>` alongside `CAB-<hash>.sharedAssets`.
                bool isScene = !file.EndsWith(".sharedAssets", StringComparison.OrdinalIgnoreCase)
                    && (file.StartsWith("BuildPlayer-", StringComparison.Ordinal)
                        || fileSet.Contains(file + ".sharedAssets"));
                if (isScene) continue;
                var documents = BundleFiles.HeaderDocuments(this, file);
                BundleFiles.RegisterScripts(file, documents);
                BundleFiles.Register(this, file, documents);
                foreach (var doc in documents)
                {
                    if (doc.ClassId != 142) continue;
                    var body = doc.Body;
                    m_AssetFile = file;
                    ReadContentsDocument(body);
                }
            }
            if (m_IsStreamedScene)
                PopulateStreamedScenes();
        }

        internal void PopulateStreamedScenes()
        {
            var mappedFiles = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var (scenePath, sceneFile) in m_SceneHashes)
            {
                string actualFile = m_Files.FirstOrDefault(f => string.Equals(f, sceneFile, StringComparison.OrdinalIgnoreCase));
                if (actualFile == null) continue;
                m_Scenes.Add((scenePath, $"bundle:{m_NativeId}/{actualFile}"));
                mappedFiles.Add(actualFile);
            }
            foreach (var file in m_Files)
            {
                if (mappedFiles.Contains(file)) continue;
                if (!file.StartsWith("BuildPlayer-", StringComparison.Ordinal) || file.EndsWith(".sharedAssets", StringComparison.OrdinalIgnoreCase)) continue;
                string sceneName = file.Substring("BuildPlayer-".Length);
                string path = m_Container.Select(c => c.Name).FirstOrDefault(n => string.Equals(Path.GetFileNameWithoutExtension(n), sceneName, StringComparison.OrdinalIgnoreCase)) ?? sceneName;
                m_Scenes.Add((path, $"bundle:{m_NativeId}/{file}"));
            }
        }

        internal void ReadContentsDocument(YNode body)
        {
            ClearNameIndexes();
            m_Name = body.Str("m_Name");
            if (string.IsNullOrEmpty(m_Name)) m_Name = body.Str("m_AssetBundleName");
            m_IsStreamedScene = body.Bool("m_IsStreamedSceneAssetBundle");
            m_PathFlags = body.Get("m_PathFlags") != null ? body.Int("m_PathFlags") : PathFlagsAll;
            foreach (var p in body.Get("m_PreloadTable")?.Seq() ?? Array.Empty<YNode>())
            {
                m_PreloadTable.Add(p.Long("fileID"));
                m_PreloadIsLocal.Add(string.IsNullOrEmpty(p.Str("guid")));
            }
            foreach (var entry in body.Get("m_Container")?.Seq() ?? Array.Empty<YNode>())
            {
                var second = entry.Get("second");
                m_Container.Add((entry.Str("first"), second?.Int("preloadIndex") ?? 0, second?.Int("preloadSize") ?? 0, second?.Get("asset")?.Long("fileID") ?? 0));
            }
            foreach (var entry in body.Get("m_SceneHashes")?.Seq() ?? Array.Empty<YNode>())
            {
                var scenePath = entry.Str("first");
                var sceneFile = entry.Str("second");
                if (!string.IsNullOrEmpty(scenePath) && !string.IsNullOrEmpty(sceneFile))
                    m_SceneHashes.Add((scenePath, sceneFile));
            }
        }

        // ------------------------------------------------------------ assets

        string m_AssetGuid;
        string AssetGuid => m_AssetFile == null ? null : m_AssetGuid ??= "bundle:" + m_AssetFile;

        Object Resolve(long fileId) => m_AssetFile == null || fileId == 0 ? null : BundleFiles.Load(AssetGuid, fileId);

        // m_PathFlags bits: a name without '/' may be an asset's file name without its extension (1)
        // or with it (2); the name is lower-cased before it is compared (4), as BuildPipeline stores
        // lower-case paths. A bundle without the field (an older format, not measured) takes all three.
        const int PathFlagFileName = 1, PathFlagFileNameWithExtension = 2, PathFlagLowerCase = 4;
        const int PathFlagsAll = PathFlagFileName | PathFlagFileNameWithExtension | PathFlagLowerCase;

        // Stored paths are immutable once the header has been read. The indexes borrow slices of
        // those strings, so even long file names cost no additional string storage.
        sealed class NameComparer : IEqualityComparer<ReadOnlyMemory<char>>
        {
            internal static readonly NameComparer Instance = new();
            public bool Equals(ReadOnlyMemory<char> x, ReadOnlyMemory<char> y) => x.Span.SequenceEqual(y.Span);
            public int GetHashCode(ReadOnlyMemory<char> key) => string.GetHashCode(key.Span);
        }

        // Most names have just one match. Keep that entry inline and allocate a list only for
        // repeated names. Like the previous scan, a lookup snapshots its matches before loading.
        internal readonly struct NameMatches : IReadOnlyList<BundleEntry>
        {
            readonly BundleEntry m_First;
            readonly List<BundleEntry> m_Others;

            internal NameMatches(BundleEntry first, List<BundleEntry> others = null)
                => (m_First, m_Others) = (first, others);

            internal NameMatches Append(BundleEntry entry)
            {
                var others = m_Others ?? new List<BundleEntry>();
                others.Add(entry);
                return new NameMatches(m_First, others);
            }

            public int Count => m_First.Name == null ? 0 : 1 + (m_Others?.Count ?? 0);
            public BundleEntry this[int index]
            {
                get
                {
                    if ((uint)index >= (uint)Count) throw new ArgumentOutOfRangeException(nameof(index));
                    return index == 0 ? m_First : m_Others[index - 1];
                }
            }

            public IEnumerator<BundleEntry> GetEnumerator()
            {
                for (int i = 0; i < Count; i++) yield return this[i];
            }

            System.Collections.IEnumerator System.Collections.IEnumerable.GetEnumerator() => GetEnumerator();
        }

        enum NameKind { Path, Stem, File }

        sealed class NameIndex : Dictionary<ReadOnlyMemory<char>, NameMatches>
        {
            internal NameIndex(List<BundleEntry> entries, NameKind kind) : base(entries.Count, NameComparer.Instance)
            {
                for (int i = 0; i < entries.Count; i++)
                {
                    var key = entries[i].Name.AsMemory();
                    if (kind != NameKind.Path)
                    {
                        key = key.Slice(key.Span.LastIndexOf('/') + 1);
                        if (kind == NameKind.Stem)
                            key = key.Slice(0, Path.GetFileNameWithoutExtension(key.Span).Length);
                    }
                    ref var matches = ref CollectionsMarshal.GetValueRefOrAddDefault(this, key, out bool exists);
                    matches = exists ? matches.Append(entries[i]) : new NameMatches(entries[i]);
                }
            }
        }

        NameIndex m_ExactNames, m_FileNames, m_FileNamesWithExtension;

        void ClearNameIndexes()
        {
            m_ExactNames = m_FileNames = m_FileNamesWithExtension = null;
            m_AssetGuid = null;
        }

        /// <summary>The container entries a name finds, as Unity 6000.0.71f1 looks them up
        /// (tests/projects/bundlenames): backslashes read as '/', lower case when the bundle's names
        /// are, then the stored names compared exactly. Only when that finds none and the name has
        /// no '/', the entries whose file name (without, then with its extension) equals it.</summary>
        internal NameMatches Lookup(string name)
        {
            bool lower = (m_PathFlags & PathFlagLowerCase) != 0;
            for (int i = 0; i < name.Length; i++)
            {
                char c = name[i];
                if (c == '\\' || (lower && AsciiLower(c) != c))
                    return NormalizeAndLookup(name, lower);
            }
            return LookupNormalized(name.AsMemory());
        }

        NameMatches NormalizeAndLookup(string name, bool lower)
        {
            var buffer = ArrayPool<char>.Shared.Rent(name.Length);
            try
            {
                for (int i = 0; i < name.Length; i++)
                    buffer[i] = name[i] == '\\' ? '/' : lower ? AsciiLower(name[i]) : name[i];
                return LookupNormalized(buffer.AsMemory(0, name.Length));
            }
            finally
            {
                ArrayPool<char>.Shared.Return(buffer);
            }
        }

        NameMatches LookupNormalized(ReadOnlyMemory<char> query)
        {
            if (m_Container.Count == 0) return default;
            var exact = m_ExactNames ??= new NameIndex(m_Container, NameKind.Path);
            if (exact.TryGetValue(query, out var matches) || query.Span.Contains('/')) return matches;
            if ((m_PathFlags & PathFlagFileName) != 0)
            {
                var stems = m_FileNames ??= new NameIndex(m_Container, NameKind.Stem);
                if (stems.TryGetValue(query, out matches)) return matches;
            }
            if ((m_PathFlags & PathFlagFileNameWithExtension) != 0)
            {
                var files = m_FileNamesWithExtension ??= new NameIndex(m_Container, NameKind.File);
                files.TryGetValue(query, out matches);
            }
            return matches;
        }

        /// <summary>Lower case for ASCII letters only, independently of the current culture; other
        /// characters stay (asset names: tests/projects/bundlenames; bundle names: manifestadapters).</summary>
        internal static char AsciiLower(char c) => c >= 'A' && c <= 'Z' ? (char)(c + ('a' - 'A')) : c;

        static Object Typed(Object o, Type type)
        {
            if (o == null) return null;
            if (type == null || type.IsInstanceOfType(o)) return o;
            if (o is GameObject go && typeof(Component).IsAssignableFrom(type)) return go.GetComponent(type);
            return null;
        }

        void ThrowIfUnloaded()
        {
            if (m_NativeId == 0) throw new NullReferenceException("This AssetBundle has been unloaded.");
        }

        static void CheckName(string name)
        {
            if (name == null) throw new NullReferenceException("The input asset name cannot be null.");
            if (name.Length == 0) throw new ArgumentException("The input asset name cannot be empty.");
        }

        public bool Contains(string name) => Lookup(name).Count > 0;

        public Object LoadAsset(string name) => LoadAsset(name, typeof(Object));
        public T LoadAsset<T>(string name) where T : Object => (T)LoadAsset(name, typeof(T));

        void PreloadSubset(BundleEntry entry)
        {
            if (m_AssetFile == null || entry.Asset == 0) return;
            var ids = new List<long>(1 + Math.Max(0, entry.PreloadSize));
            CollectSubset(entry, ids, new HashSet<long>());
            BundleFiles.LoadSubset(AssetGuid, ids);
        }

        void CollectSubset(BundleEntry entry, List<long> ids, HashSet<long> seen)
        {
            if (entry.Asset == 0) return;
            if (seen.Add(entry.Asset)) ids.Add(entry.Asset);
            for (int i = entry.PreloadIndex; i < entry.PreloadIndex + entry.PreloadSize && i < m_PreloadTable.Count; i++)
            {
                long id = m_PreloadTable[i];
                if (id != 0 && (i >= m_PreloadIsLocal.Count || m_PreloadIsLocal[i]) && seen.Add(id))
                    ids.Add(id);
            }
        }

        public Object LoadAsset(string name, Type type)
        {
            CheckName(name);
            if (type == null) throw new NullReferenceException("The input type cannot be null.");
            ThrowIfUnloaded();
            string fileGuid = AssetGuid;
            var matches = Lookup(name);
            for (int index = 0; index < matches.Count; index++)
            {
                var found = MatchAsset(matches[index], type, fileGuid, preload: true);
                if (found != null) return found;
            }
            return null;
        }

        Object MatchAsset(BundleEntry entry, Type type, string fileGuid, bool preload)
        {
            if (fileGuid != null && BundleFiles.TryGetLoaded(fileGuid, entry.Asset, out var existing))
            {
                var direct = Typed(existing, type);
                if (direct != null) return direct;
            }
            if (preload) PreloadSubset(entry);
            var main = Resolve(entry.Asset);
            var found = Typed(main, type);
            if (found != null) return found;
            for (int i = entry.PreloadIndex; i < entry.PreloadIndex + entry.PreloadSize && i < m_PreloadTable.Count; i++)
            {
                if (i < m_PreloadIsLocal.Count && !m_PreloadIsLocal[i]) continue;
                found = Typed(Resolve(m_PreloadTable[i]), type);
                if (found != null && found.m_Name == main?.m_Name) return found;
            }
            return null;
        }

        public Object[] LoadAssetWithSubAssets(string name) => LoadAssetWithSubAssets(name, typeof(Object));
        public T[] LoadAssetWithSubAssets<T>(string name) where T : Object => ConvertObjects<T>(LoadAssetWithSubAssets(name, typeof(T)));

        public Object[] LoadAssetWithSubAssets(string name, Type type) => LoadAssetWithSubAssets_Internal(name, type);

        // Preserve first-seen order and Unity object equality. A single result needs no set.
        static void AddUnique(List<Object> result, ref HashSet<Object> seen, Object value)
        {
            if (value == null) return;
            if (result.Count == 0 || (seen ??= new HashSet<Object> { result[0] }).Add(value))
                result.Add(value);
        }

        internal Object[] LoadAssetWithSubAssets_Internal(string name, Type type)
        {
            CheckName(name);
            ThrowIfUnloaded();
            return CollectSubAssets(Lookup(name), type, preload: true);
        }

        Object[] CollectSubAssets(NameMatches matches, Type type, bool preload)
        {
            if (matches.Count == 0) return Array.Empty<Object>();
            var result = new List<Object>();
            HashSet<Object> seen = null;
            for (int index = 0; index < matches.Count; index++)
            {
                var entry = matches[index];
                if (preload) PreloadSubset(entry);
                var main = Resolve(entry.Asset);
                AddUnique(result, ref seen, Typed(main, type));
                // When a texture asset only records the Texture2D in m_Container and places its
                // sliced Sprite sub-assets in m_PreloadTable, surface those sub-sprites too.
                if (main is Texture2D mainTex && (type == null || type.IsAssignableFrom(typeof(Sprite))))
                {
                    for (int i = entry.PreloadIndex; i < entry.PreloadIndex + entry.PreloadSize && i < m_PreloadTable.Count; i++)
                    {
                        if (i < m_PreloadIsLocal.Count && !m_PreloadIsLocal[i]) continue;
                        if (Resolve(m_PreloadTable[i]) is Sprite subSprite
                            && (ReferenceEquals(subSprite.texture, mainTex) || subSprite.texture == null))
                            AddUnique(result, ref seen, Typed(subSprite, type));
                    }
                }
            }
            return result.ToArray();
        }

        internal static T[] ConvertObjects<T>(Object[] rawObjects) where T : Object
        {
            if (rawObjects == null) return null;
            var typed = new T[rawObjects.Length];
            for (int i = 0; i < typed.Length; i++) typed[i] = (T)rawObjects[i];
            return typed;
        }

        public Object[] LoadAllAssets() => LoadAllAssets(typeof(Object));
        public T[] LoadAllAssets<T>() where T : Object => ConvertObjects<T>(LoadAllAssets(typeof(T)));

        public Object[] LoadAllAssets(Type type)
        {
            if (type == null) throw new NullReferenceException("The input type cannot be null.");
            ThrowIfUnloaded();
            if (m_AssetFile != null && m_Container.Count > 1)
            {
                var allSeeds = new List<long>(m_Container.Count);
                var seen = new HashSet<long>();
                for (int i = 0; i < m_Container.Count; i++)
                {
                    long assetId = m_Container[i].Asset;
                    if (assetId != 0 && seen.Add(assetId)) allSeeds.Add(assetId);
                }
                if (allSeeds.Count > 0)
                    BundleFiles.LoadSubset(AssetGuid, allSeeds);
            }
            return CollectAll(type);
        }

        Object[] CollectAll(Type type)
        {
            var result = new List<Object>();
            HashSet<Object> seenObjects = null;
            foreach (var entry in m_Container)
                AddUnique(result, ref seenObjects, Typed(Resolve(entry.Asset), type));
            return result.ToArray();
        }

        public AssetBundleRequest LoadAssetAsync(string name) => LoadAssetAsync(name, typeof(Object));
        public AssetBundleRequest LoadAssetAsync<T>(string name) => LoadAssetAsync(name, typeof(T));
        public AssetBundleRequest LoadAssetAsync(string name, Type type) => AssetRequest(name, type, RequestKind.Single);

        public AssetBundleRequest LoadAssetWithSubAssetsAsync(string name) => LoadAssetWithSubAssetsAsync(name, typeof(Object));
        public AssetBundleRequest LoadAssetWithSubAssetsAsync<T>(string name) => LoadAssetWithSubAssetsAsync(name, typeof(T));
        public AssetBundleRequest LoadAssetWithSubAssetsAsync(string name, Type type) => AssetRequest(name, type, RequestKind.SubAssets);

        public AssetBundleRequest LoadAllAssetsAsync() => LoadAllAssetsAsync(typeof(Object));
        public AssetBundleRequest LoadAllAssetsAsync<T>() => LoadAllAssetsAsync(typeof(T));
        public AssetBundleRequest LoadAllAssetsAsync(Type type) => AssetRequest(null, type, RequestKind.All);

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Method Load has been deprecated. Script updater cannot update it as the loading behaviour has changed. Please use LoadAsset instead and check the documentation for details.", true)] [Unbound.EditorFaithful("obsolete: Unity's body answers null (bundles since 5.0 have no main asset)")]
        public Object Load(string name) => null;

        [global::System.@ObsoleteAttribute("Method Load has been deprecated. Script updater cannot update it as the loading behaviour has changed. Please use LoadAsset instead and check the documentation for details.", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [Unbound.EditorFaithful("obsolete: Unity's body answers null (bundles since 5.0 have no main asset)")]
        public Object Load<T>(string name) => null;

        [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [global::System.@ObsoleteAttribute("Method LoadAll has been deprecated. Script updater cannot update it as the loading behaviour has changed. Please use LoadAllAssets instead and check the documentation for details.", true)] [Unbound.EditorFaithful("obsolete: Unity's body answers null (bundles since 5.0 have no main asset)")]
        public T[] LoadAll<T>() where T : Object => null;

        [global::System.@ObsoleteAttribute("Method LoadAll has been deprecated. Script updater cannot update it as the loading behaviour has changed. Please use LoadAllAssets instead and check the documentation for details.", true)] [global::System.ComponentModel.@EditorBrowsableAttribute((global::System.ComponentModel.EditorBrowsableState)1)] [Unbound.EditorFaithful("obsolete: Unity's body answers null (bundles since 5.0 have no main asset)")]
        public Object[] LoadAll() => null;

        [Obsolete("mainAsset has been made obsolete. Please use the new AssetBundle build system introduced in 5.0 and check BuildAssetBundles documentation for details.")]
        [Unbound.EditorFaithful("obsolete: Unity's body answers null (bundles since 5.0 have no main asset)")]
        public Object mainAsset => null;

        internal static Object returnMainAsset(AssetBundle bundle) => null;

        [global::System.@ObsoleteAttribute("This method is deprecated.Use GetAllAssetNames() instead.", false)]
        public string[] AllAssetNames() => GetAllAssetNames();

        public string[] GetAllAssetNames() => m_IsStreamedScene ? Array.Empty<string>() : m_Container.Select(c => c.Name).Distinct().ToArray();

        public string[] GetAllScenePaths() => m_IsStreamedScene ? m_Scenes.Select(s => s.Path).ToArray() : Array.Empty<string>();

        /// <summary>A loaded bundle's scene by name or path, as LoadScene accepts it: its path and the
        /// key its documents load by.</summary>
        internal static bool FindScene(string sceneName, out string path, out string key)
        {
            foreach (var bundle in s_Loaded)
                foreach (var (p, k) in bundle.m_Scenes)
                {
                    var withoutExtension = p.EndsWith(".unity", StringComparison.OrdinalIgnoreCase) ? p.Substring(0, p.Length - 6) : p;
                    if (string.Equals(p, sceneName, StringComparison.OrdinalIgnoreCase)
                        || string.Equals(withoutExtension, sceneName, StringComparison.OrdinalIgnoreCase)
                        || string.Equals(Path.GetFileNameWithoutExtension(p), sceneName, StringComparison.OrdinalIgnoreCase)
                        || withoutExtension.EndsWith("/" + sceneName, StringComparison.OrdinalIgnoreCase))
                    {
                        path = p;
                        key = k;
                        return true;
                    }
                }
            path = key = null;
            return false;
        }

        // ------------------------------------------------------------ unloading

        public void Unload(bool unloadAllLoadedObjects) =>
            UnloadInternal(unloadAllLoadedObjects, reclaimNative: true);

        void UnloadInternal(bool unloadAllLoadedObjects, bool reclaimNative)
        {
            if (m_NativeId == 0 || m_DrainingRequests) return;
            MainThreadCheck.Check("Unload");
            DrainRequests();
            s_Loaded.Remove(this);
            if (m_CacheVersion != null) BundleCaches.Release(m_CacheVersion);
            m_CacheVersion = null;
            for (int i = 0; i < m_Files.Count; i++) BundleFiles.Unregister(m_Files[i], unloadAllLoadedObjects);
            m_Files.Clear();
            m_Files.TrimExcess();
            ClearNameIndexes();
            m_Container.Clear();
            m_Container.TrimExcess();
            m_PreloadTable.Clear();
            m_PreloadTable.TrimExcess();
            m_PreloadIsLocal.Clear();
            m_PreloadIsLocal.TrimExcess();
            m_Scenes.Clear();
            m_Scenes.TrimExcess();
            m_SceneHashes.Clear();
            m_SceneHashes.TrimExcess();
            m_AssetFile = null;
            try { Native.Call("bundle-close", $"{{\"id\":{m_NativeId}}}"); }
            catch (Exception) { }
            m_NativeId = 0;
            DestroyImmediate(this, allowDestroyingAssets: true);
            if (unloadAllLoadedObjects && reclaimNative) ReclaimAfterUnload();
        }

        static void ReclaimAfterUnload()
        {
            CookedMeshCache.PurgeDeadEntries();
            GpuHandleLease.DrainPendingReleases(flushStream: true);
            ObjectRegistry.Compact();
        }

        public AssetBundleUnloadOperation UnloadAsync(bool unloadAllLoadedObjects)
        {
            Unload(unloadAllLoadedObjects);
            var op = new AssetBundleUnloadOperation();
            AsyncOperations.CompleteNextFrame(op);
            return op;
        }

        public static AssetBundleRecompressOperation RecompressAssetBundleAsync(string inputPath, string outputPath, BuildCompression method, uint expectedCRC = 0, ThreadPriority priority = ThreadPriority.Low) =>
            RecompressAssetBundleAsync_Internal(inputPath, outputPath, method, expectedCRC, priority);

        internal static AssetBundleRecompressOperation RecompressAssetBundleAsync_Internal(string inputPath, string outputPath, BuildCompression method, uint expectedCRC, ThreadPriority priority)
        {
            Debug.LogWarning("Unbound: AssetBundle.RecompressAssetBundleAsync is not supported; the bundle is left as it is.");
            var op = AsyncOperation.BindState(new AssetBundleRecompressOperation(),
                new AssetBundleRecompressState { InputPath = inputPath, OutputPath = outputPath, Result = AssetBundleLoadResult.FailedWrite });
            AsyncOperations.CompleteNextFrame(op);
            return op;
        }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public partial class AssetBundleCreateRequest : AsyncOperation
    {
        public AssetBundleCreateRequest() { }

        AssetBundleCreateRequest(IntPtr ptr) : base(ptr) { }

        internal new static partial class BindingsMarshaller
        {
            public static AssetBundleCreateRequest ConvertToManaged(IntPtr ptr) => new AssetBundleCreateRequest(ptr);
            public static IntPtr ConvertToNative(AssetBundleCreateRequest assetBundleCreateRequest) => assetBundleCreateRequest.m_Ptr;
        }

        public AssetBundle assetBundle
        {
            get
            {
                var state = RequireState<AssetBundleCreateRequestState>();
                if (state == null) return null;
                Complete();
                return state.AssetBundle;
            }
        }

        internal void DisableCompatibilityChecks() { }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public partial class AssetBundleRequest : ResourceRequest
    {
        public AssetBundleRequest() { }

        AssetBundleRequest(IntPtr ptr) : base(ptr) { }

        internal new static partial class BindingsMarshaller
        {
            public static AssetBundleRequest ConvertToManaged(IntPtr ptr) => new AssetBundleRequest(ptr);
            public static IntPtr ConvertToNative(AssetBundleRequest request) => request.m_Ptr;
        }

        protected override Object GetResult()
        {
            var state = RequireState<AssetBundleRequestState>();
            if (state == null) return null;
            Complete();
            return state.Asset == null ? null : state.Asset;
        }

        public new Object asset => GetResult();

        public Object[] allAssets
        {
            get
            {
                var state = RequireState<AssetBundleRequestState>();
                if (state == null) return Array.Empty<Object>();
                Complete();
                return state.LiveAssets();
            }
        }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public partial class AssetBundleUnloadOperation : AsyncOperation
    {
        public AssetBundleUnloadOperation() { }

        AssetBundleUnloadOperation(IntPtr ptr) : base(ptr) { }

        internal new static partial class BindingsMarshaller
        {
            public static AssetBundleUnloadOperation ConvertToManaged(IntPtr ptr) => new AssetBundleUnloadOperation(ptr);
            public static IntPtr ConvertToNative(AssetBundleUnloadOperation assetBundleUnloadOperation) => assetBundleUnloadOperation.m_Ptr;
        }

        public void WaitForCompletion() { RequireOperation(); Complete(); }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = Unbound.Runtime.Coroutines.YieldWrapperPacking)]
    public partial class AssetBundleRecompressOperation : AsyncOperation
    {
        public AssetBundleRecompressOperation() { }

        AssetBundleRecompressOperation(IntPtr ptr) : base(ptr) { }

        internal new static partial class BindingsMarshaller
        {
            public static AssetBundleRecompressOperation ConvertToManaged(IntPtr ptr) => new AssetBundleRecompressOperation(ptr);
            public static IntPtr ConvertToNative(AssetBundleRecompressOperation op) => op.m_Ptr;
        }

        public string humanReadableResult => (RequireState<AssetBundleRecompressState>()?.Result ?? default).ToString();
        public string inputPath => RequireState<AssetBundleRecompressState>()?.InputPath;
        public string outputPath => RequireState<AssetBundleRecompressState>()?.OutputPath;
        public AssetBundleLoadResult result => RequireState<AssetBundleRecompressState>()?.Result ?? default;
        public bool success => (RequireState<AssetBundleRecompressState>()?.Result ?? default) == AssetBundleLoadResult.Success;
    }

    /// <summary>A bundle build's manifest: the bundles, their hashes and dependencies.</summary>
    [ClassId(290)]
    public partial class AssetBundleManifest : Object
    {
        readonly SortedDictionary<int, string> m_Names = new SortedDictionary<int, string>();
        readonly Dictionary<int, (Hash128 Hash, int[] Dependencies)> m_Infos = new Dictionary<int, (Hash128, int[])>();
        readonly List<string> m_WithVariant = new List<string>();

        internal AssetBundleManifest() { }

        internal Object CloneObject()
        {
            // Runtime manifest clones use transient ownership, independently of source flags.
            var copy = new AssetBundleManifest { hideFlags = HideFlags.HideAndDontSave };
            foreach (var pair in m_Names) copy.m_Names.Add(pair.Key, pair.Value);
            foreach (var pair in m_Infos)
                copy.m_Infos.Add(pair.Key, (pair.Value.Hash, (int[])pair.Value.Dependencies.Clone()));
            copy.m_WithVariant.AddRange(m_WithVariant);
            return copy;
        }

        int IndexOf(string name)
        {
            foreach (var pair in m_Names)
                if (MatchesName(pair.Value, name)) return pair.Key;
            return -1;
        }

        // Bundle names use ASCII case folding, independently of the current culture.
        // Ownership and lookup controls: tests/projects/manifestadapters, Unity 6000.0.71f1.
        static bool MatchesName(string stored, string query)
        {
            if (query == null) return stored.Length == 0;
            if (stored.Length != query.Length) return false;
            for (int i = 0; i < stored.Length; i++)
                if (stored[i] != AssetBundle.AsciiLower(query[i])) return false;
            return true;
        }

        public string[] GetAllAssetBundles() => SortedNames(m_Names.Values);

        public string[] GetAllAssetBundlesWithVariant() => SortedNames(m_WithVariant);

        static string[] SortedNames(IEnumerable<string> values)
        {
            var result = values.ToArray();
            Array.Sort(result, StringComparer.Ordinal);
            return result;
        }

        public Hash128 GetAssetBundleHash(string assetBundleName) =>
            m_Infos.TryGetValue(IndexOf(assetBundleName), out var info) ? info.Hash : default;

        public string[] GetDirectDependencies(string assetBundleName) =>
            m_Infos.TryGetValue(IndexOf(assetBundleName), out var info) ? info.Dependencies.Select(d => m_Names.TryGetValue(d, out var n) ? n : "").ToArray() : Array.Empty<string>();

        public string[] GetAllDependencies(string assetBundleName)
        {
            var result = new List<string>();
            var pending = new Queue<int>();
            int root = IndexOf(assetBundleName);
            if (m_Infos.TryGetValue(root, out var start))
                foreach (var d in start.Dependencies) pending.Enqueue(d);
            while (pending.Count > 0)
            {
                int d = pending.Dequeue();
                if (!m_Names.TryGetValue(d, out var name) || result.Contains(name) || d == root) continue;
                result.Add(name);
                if (m_Infos.TryGetValue(d, out var info))
                    foreach (var next in info.Dependencies) pending.Enqueue(next);
            }
            return result.ToArray();
        }

        internal void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            foreach (var pair in body.Get("AssetBundleNames")?.Seq() ?? Array.Empty<YNode>())
                m_Names[pair.Int("first")] = pair.Str("second");
            foreach (var name in body.Get("AssetBundlesWithVariant")?.Seq() ?? Array.Empty<YNode>())
                m_WithVariant.Add(name.AsString());
            foreach (var pair in body.Get("AssetBundleInfos")?.Seq() ?? Array.Empty<YNode>())
            {
                var info = pair.Get("second");
                var bytes = new byte[16];
                var hash = info?.Get("AssetBundleHash");
                for (int i = 0; i < 16; i++) bytes[i] = (byte)(hash?.Int($"bytes[{i}]") ?? 0);
                var dependencies = new List<int>();
                foreach (var d in info?.Get("AssetBundleDependencies")?.Seq() ?? Array.Empty<YNode>()) dependencies.Add(d.AsInt());
                m_Infos[pair.Int("first")] = (new Hash128(BitConverter.ToUInt32(bytes, 0), BitConverter.ToUInt32(bytes, 4), BitConverter.ToUInt32(bytes, 8), BitConverter.ToUInt32(bytes, 12)), dependencies.ToArray());
            }
        }
    }
}

namespace Unbound.Runtime
{
    /// <summary>The serialized files of the loaded bundles by their pseudo GUID (`bundle:&lt;file&gt;`,
    /// what references into them name): their documents, their objects once made, the script
    /// classes their MonoScripts name.</summary>
    internal static class BundleFiles
    {
        internal sealed class Entry
        {
            internal UnityEngine.AssetBundle Bundle;
            internal string File;
            internal LoadedFile Loaded;
            internal HashSet<long> NonObjectIds;
            internal HashSet<long> UnloadedIds;
            internal int UnloadEpoch;
            internal bool FullyLoaded;
            internal bool ClosureUnsupported;
        }

        static readonly Dictionary<string, Entry> s_Files = new Dictionary<string, Entry>(StringComparer.Ordinal);
        static readonly Dictionary<(string File, long Id), Type> s_Scripts = new Dictionary<(string, long), Type>();
        /// <summary>Live assets orphaned by <see cref="UnityEngine.AssetBundle.Unload(bool)"/> with
        /// <c>unloadAllLoadedObjects: false</c>, kept until explicitly destroyed or reclaimed by
        /// <see cref="UnityEngine.Resources.UnloadUnusedAssets"/> so their native GPU/audio handles
        /// are released rather than leaked once unreferenced.</summary>
        static readonly List<UnityEngine.Object> s_OrphanedAssets = new List<UnityEngine.Object>();
        /// <summary>The parsed documents of bundle files, held weakly: a bundle's whole tree is
        /// needed to read its header and to build its objects, not afterwards (thousands of loaded
        /// bundles would otherwise keep their YAML alive, hundreds of MB); a collected tree is
        /// parsed again when asked for.</summary>
        static readonly Dictionary<(UnityEngine.AssetBundle, string), WeakReference<List<YDocument>>> s_Documents = new Dictionary<(UnityEngine.AssetBundle, string), WeakReference<List<YDocument>>>();
        static bool s_AnyBundleOpened;
        const double DefaultSlowLoadWarnMs = 500.0;
        internal static readonly long DefaultSlowLoadWarnTicks = (long)(System.Diagnostics.Stopwatch.Frequency * (DefaultSlowLoadWarnMs / 1000.0));
        internal static long SlowLoadWarnThresholdTicks = DefaultSlowLoadWarnTicks;
        static readonly double s_TicksToMs = 1000.0 / System.Diagnostics.Stopwatch.Frequency;

        internal static bool IsFullyLoaded(string guid) =>
            guid != null && s_Files.TryGetValue(guid, out var entry) && entry.FullyLoaded;

        static void WarnSlowLoad(Entry entry, string mode, int docCount, long nativeTicks, long buildTicks, long totalTicks)
        {
            string name = !string.IsNullOrEmpty(entry.Bundle?.m_Name) ? entry.Bundle.m_Name : entry.File;
            double totalMs = totalTicks * s_TicksToMs;
            double nativeMs = nativeTicks * s_TicksToMs;
            double buildMs = buildTicks * s_TicksToMs;
            UnityEngine.Debug.LogWarning(string.Create(
                System.Globalization.CultureInfo.InvariantCulture,
                $"{Log.DiagnosticPrefix}slow AssetBundle load '{name}' (mode={mode}, docs={docCount}, totalMs={totalMs:F1}, nativeMs={nativeMs:F1}, buildMs={buildMs:F1})"));
        }

        internal static int UnloadEpoch(string guid) =>
            !string.IsNullOrEmpty(guid) && s_Files.TryGetValue(guid, out var entry) ? entry.UnloadEpoch : 0;

        internal static int TrackedOrphanCount
        {
            get
            {
                PruneDestroyedOrphans();
                return s_OrphanedAssets.Count;
            }
        }

        internal static List<YDocument> Documents(UnityEngine.AssetBundle bundle, string file)
        {
            if (s_Documents.TryGetValue((bundle, file), out var weak) && weak.TryGetTarget(out var docs)) return docs;
            docs = Native.LoadDocuments($"bundle:{bundle.m_NativeId}/{file}");
            s_Documents[(bundle, file)] = new WeakReference<List<YDocument>>(docs);
            return docs;
        }

        /// <summary>Only the header documents (`AssetBundle` class 142 and `MonoScript` class 115)
        /// for bundle open; falls back to full documents when a test pre-populates
        /// <see cref="s_Documents"/> or when a host does not recognize `bundle:header:`.</summary>
        internal static List<YDocument> HeaderDocuments(UnityEngine.AssetBundle bundle, string file)
        {
            if (s_Documents.TryGetValue((bundle, file), out var weak) && weak.TryGetTarget(out var docs)) return docs;
            try
            {
                return Native.LoadDocuments($"bundle:header:{bundle.m_NativeId}/{file}");
            }
            catch (InvalidOperationException)
            {
                return Documents(bundle, file);
            }
        }

        internal static bool TryGetLoaded(string guid, long fileId, out UnityEngine.Object obj)
        {
            if (fileId != 0 && s_Files.TryGetValue(guid, out var entry) && entry.Loaded != null
                && entry.Loaded.Objects.TryGetValue(fileId, out obj))
                return true;
            obj = null;
            return false;
        }

        /// <summary>The classes the file's MonoScripts name (by assembly, namespace and class).</summary>
        internal static void RegisterScripts(string file, List<YDocument> documents, Dictionary<(string File, long Id), Type> scripts = null)
        {
            foreach (var doc in documents)
            {
                if (doc.ClassId != 115) continue;
                var body = doc.Body;
                var type = ScriptType(body);
                if (type != null) (scripts ?? s_Scripts)[("bundle:" + file, doc.FileId)] = type;
            }
        }

        internal static Type ScriptType(YNode body) => ScriptType(body.Str("m_AssemblyName"), body.Str("m_Namespace"), body.Str("m_ClassName"));

        static Type ScriptType(string assembly, string ns, string name)
        {
            var full = string.IsNullOrEmpty(ns) ? name : ns + "." + name;
            if (assembly.EndsWith(".dll", StringComparison.OrdinalIgnoreCase)) assembly = assembly.Substring(0, assembly.Length - 4);
            var found = GameDomain.Find(assembly)?.GetType(full);
            if (found != null) return found;
            found = EditorHooks.FindEngineOrEditorType(full);
            if (found != null) return found;
            if (!string.IsNullOrEmpty(assembly))
            {
                found = Type.GetType($"{full}, {assembly}", throwOnError: false);
                if (found != null) return found;
            }
            return GameDomain.FindTypeByName(full) ?? Type.GetType(full, throwOnError: false);
        }

        /// <summary>The class a MonoBehaviour's `m_Script` names in a bundle file; null when the
        /// reference is not into a bundle.</summary>
        internal static Type Script(ObjectRef script, string fileGuid, Dictionary<(string File, long Id), Type> scripts = null)
        {
            string file = script.IsLocal ? fileGuid : script.Guid;
            if (file == null || !file.StartsWith("bundle:", StringComparison.Ordinal)) return null;
            return (scripts ?? s_Scripts).TryGetValue((file, script.FileId), out var type) ? type : null;
        }

        internal static bool IsBundleScript(ObjectRef script, string fileGuid)
        {
            string file = script.IsLocal ? fileGuid : script.Guid;
            return file != null && file.StartsWith("bundle:", StringComparison.Ordinal);
        }

        /// <summary>The native id of the bundle a file (`bundle:CAB-…`) belongs to; 0 when it is not a
        /// loaded bundle's.</summary>
        internal static ulong NativeId(string guid) =>
            guid != null && s_Files.TryGetValue(guid, out var entry) ? entry.Bundle.m_NativeId : 0;

        /// <summary>A bundle file's documents given rather than read from the bundle (tests).</summary>
        internal static void KeepDocuments(UnityEngine.AssetBundle bundle, string file, List<YDocument> documents) =>
            s_Documents[(bundle, file)] = new WeakReference<List<YDocument>>(documents);

        internal static void Register(UnityEngine.AssetBundle bundle, string file, List<YDocument> headerDocs = null)
        {
            HashSet<long> nonObjectIds = null;
            if (headerDocs != null)
            {
                for (int i = 0; i < headerDocs.Count; i++)
                {
                    var doc = headerDocs[i];
                    if (doc.ClassId == 142 || doc.ClassId == 115)
                        (nonObjectIds ??= new HashSet<long>()).Add(doc.FileId);
                }
            }
            s_Files["bundle:" + file] = new Entry { Bundle = bundle, File = file, NonObjectIds = nonObjectIds };
            s_AnyBundleOpened = true;
        }

        static bool HasVisualEffectDocument(List<YDocument> docs)
        {
            for (int i = 0; i < docs.Count; i++)
                if (docs[i].TypeName == "VisualEffectAsset") return true;
            return false;
        }

        static void MergeLoaded(Entry entry, LoadedFile built, bool hasVfx)
        {
            if (entry.Loaded == null)
            {
                entry.Loaded = built;
            }
            else if (!ReferenceEquals(entry.Loaded, built))
            {
                foreach (var pair in built.Objects)
                    entry.Loaded.Objects[pair.Key] = pair.Value;
                foreach (var pair in entry.Loaded.Objects)
                    built.Objects.TryAdd(pair.Key, pair.Value);
            }
            if (hasVfx) NameBuiltGraphs(entry);
        }

        internal static (string Closure, string Reload) PrepareKeys(string guid, List<long> ids)
        {
            if (ids.Count == 0 || !s_Files.TryGetValue(guid, out var entry)
                || entry.ClosureUnsupported
                || (s_Documents.TryGetValue((entry.Bundle, entry.File), out var weak) && weak.TryGetTarget(out _)))
                return default;
            var missing = MissingIds(entry, ids);
            List<long> reload = null;
            if (entry.UnloadedIds != null)
            {
                int keep = 0;
                for (int i = 0; i < missing.Count; i++)
                {
                    long id = missing[i];
                    if (entry.UnloadedIds.Contains(id)) (reload ??= new()).Add(id);
                    else missing[keep++] = id;
                }
                missing.RemoveRange(keep, missing.Count - keep);
            }
            return (entry.FullyLoaded || missing.Count == 0 ? null : DocumentKey(entry, missing, "prepare"),
                reload == null ? null : DocumentKey(entry, reload, "ids"));
        }

        static List<long> MissingIds(Entry entry, IReadOnlyList<long> ids)
        {
            var missing = new List<long>(ids.Count);
            for (int i = 0; i < ids.Count; i++)
            {
                long id = ids[i];
                if (id != 0
                    && (entry.Loaded == null || !entry.Loaded.Objects.ContainsKey(id))
                    && (entry.NonObjectIds == null || !entry.NonObjectIds.Contains(id)))
                    missing.Add(id);
            }
            return missing;
        }

        static string DocumentKey(Entry entry, List<long> missing, string mode)
        {
            var inv = System.Globalization.CultureInfo.InvariantCulture;
            var sb = new System.Text.StringBuilder("bundle:").Append(mode).Append(':');
            sb.Append(entry.Bundle.m_NativeId.ToString(inv));
            sb.Append('/');
            sb.Append(entry.File);
            sb.Append('#');
            for (int i = 0; i < missing.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(inv, $"{missing[i]}");
            }
            return sb.ToString();
        }

        static string SingleIdDocumentKey(Entry entry, long fileId, string mode)
        {
            var inv = System.Globalization.CultureInfo.InvariantCulture;
            return string.Concat("bundle:", mode, ":", entry.Bundle.m_NativeId.ToString(inv), "/", entry.File, "#", fileId.ToString(inv));
        }

        /// <summary>Loads a single Mesh document from an open AssetBundle for transparent on-demand
        /// rehydration of a dehydrated non-readable bundle mesh (e.g. when MeshCollider or
        /// ParticleSystem reads its CPU geometry).</summary>
        internal static YDocument TryLoadMeshDocument(string guid, long fileId)
        {
            if (fileId == 0 || string.IsNullOrEmpty(guid) || !s_Files.TryGetValue(guid, out var entry))
                return null;
            if (s_Documents.TryGetValue((entry.Bundle, entry.File), out var weak) && weak.TryGetTarget(out var cachedDocs))
            {
                for (int i = 0; i < cachedDocs.Count; i++)
                    if (cachedDocs[i].FileId == fileId) return cachedDocs[i];
            }
            if (!entry.ClosureUnsupported && entry.Bundle != null && entry.Bundle.m_NativeId != 0)
            {
                try
                {
                    var docs = Native.LoadDocuments(SingleIdDocumentKey(entry, fileId, "ids"));
                    if (docs != null)
                        for (int i = 0; i < docs.Count; i++)
                            if (docs[i].FileId == fileId) return docs[i];
                    return null;
                }
                catch (InvalidOperationException) { }
            }
            if (entry.Bundle != null && entry.Bundle.m_NativeId != 0)
            {
                var allDocs = Documents(entry.Bundle, entry.File);
                if (allDocs != null)
                    for (int i = 0; i < allDocs.Count; i++)
                        if (allDocs[i].FileId == fileId) return allDocs[i];
            }
            return null;
        }

        /// <summary>Selectively decodes and builds the transitive local PPtr closure reachable from
        /// <paramref name="ids"/> so <see cref="UnityEngine.AssetBundle.LoadAsset"/> and external
        /// bundle references avoid decoding unrelated assets in large shared bundles. Returns false
        /// only when the host does not support <c>bundle:closure:</c> or documents are pre-populated
        /// by a unit test.</summary>
        static bool LoadClosure(Entry entry, string guid, IReadOnlyList<long> ids, List<YDocument> prepared = null)
        {
            if (ids == null || ids.Count == 0 || entry.FullyLoaded) return true;
            if (entry.ClosureUnsupported) return false;
            // Pre-populated full documents (unit tests) already exist in memory.
            if (s_Documents.TryGetValue((entry.Bundle, entry.File), out var weak) && weak.TryGetTarget(out _))
                return false;
            var missing = MissingIds(entry, ids);
            if (missing.Count == 0) return true;
            long startTicks = System.Diagnostics.Stopwatch.GetTimestamp();
            long nativeTicks = 0;
            List<YDocument> docs;
            try
            {
                if (prepared != null)
                {
                    docs = prepared;
                }
                else
                {
                    docs = Native.LoadDocuments(DocumentKey(entry, missing, "closure"));
                    nativeTicks = System.Diagnostics.Stopwatch.GetTimestamp() - startTicks;
                }
            }
            catch (InvalidOperationException)
            {
                entry.ClosureUnsupported = true;
                return false;
            }
            if (docs.Count == 0)
            {
                var nonObj = entry.NonObjectIds ??= new HashSet<long>();
                for (int i = 0; i < missing.Count; i++) nonObj.Add(missing[i]);
                long emptyTotal = System.Diagnostics.Stopwatch.GetTimestamp() - startTicks;
                if (emptyTotal >= SlowLoadWarnThresholdTicks)
                    WarnSlowLoad(entry, "closure", 0, nativeTicks, 0, emptyTotal);
                return true;
            }
            var existingObjs = entry.Loaded?.Objects;
            var nonObjIds = entry.NonObjectIds;
            if ((existingObjs != null && existingObjs.Count > 0) || (nonObjIds != null && nonObjIds.Count > 0))
            {
                var filtered = new List<YDocument>(docs.Count);
                for (int i = 0; i < docs.Count; i++)
                {
                    long fid = docs[i].FileId;
                    if ((existingObjs == null || !existingObjs.ContainsKey(fid))
                        && (nonObjIds == null || !nonObjIds.Contains(fid)))
                        filtered.Add(docs[i]);
                }
                docs = filtered;
            }
            long buildTicks = 0;
            if (docs.Count > 0)
            {
                // ObjectGraphBuilder attaches components within this batch's GameObject set and
                // builds Transform hierarchies against targetFile (entry.Loaded + newly built docs).
                // Allow references to already-loaded objects in entry.Loaded.Objects or known
                // non-object IDs (header docs, missing/stripped scripts) without falling back to
                // full-bundle decoding.
                var presentIds = new HashSet<long>(docs.Count);
                bool hasVfx = false;
                for (int i = 0; i < docs.Count; i++)
                {
                    presentIds.Add(docs[i].FileId);
                    if (docs[i].TypeName == "VisualEffectAsset") hasVfx = true;
                }
                for (int i = 0; i < docs.Count; i++)
                {
                    var doc = docs[i];
                    if (doc.ClassId == EngineTypes.GameObjectId)
                    {
                        foreach (var compRef in ObjectGraphBuilder.ComponentReferences(doc.Body))
                        {
                            if (!compRef.IsLocal || compRef.FileId == 0) continue;
                            if (!presentIds.Contains(compRef.FileId)
                                && (nonObjIds == null || !nonObjIds.Contains(compRef.FileId)))
                                return false;
                        }
                        continue;
                    }
                    var owner = doc.Body.Ref("m_GameObject");
                    if (!owner.IsNull)
                    {
                        if (!owner.IsLocal || !presentIds.Contains(owner.FileId))
                            return false;
                    }
                    if (doc.ClassId == EngineTypes.TransformId || doc.ClassId == EngineTypes.RectTransformId)
                    {
                        var father = ObjectGraphBuilder.ParentOf(doc.Body);
                        if (!father.IsNull && father.IsLocal
                            && !presentIds.Contains(father.FileId)
                            && (existingObjs == null || !existingObjs.ContainsKey(father.FileId))
                            && (nonObjIds == null || !nonObjIds.Contains(father.FileId)))
                            return false;
                        foreach (var childRef in ObjectGraphBuilder.ChildReferences(doc.Body))
                        {
                            if (!childRef.IsNull && childRef.IsLocal
                                && !presentIds.Contains(childRef.FileId)
                                && (existingObjs == null || !existingObjs.ContainsKey(childRef.FileId))
                                && (nonObjIds == null || !nonObjIds.Contains(childRef.FileId)))
                                return false;
                        }
                    }
                }
                long buildStart = System.Diagnostics.Stopwatch.GetTimestamp();
                ObjectGraphBuilder.Build(docs, entry.File, guid, ObjectGraphBuilder.Kind.Bundle, null, f => MergeLoaded(entry, f, hasVfx), targetFile: entry.Loaded);
                buildTicks = System.Diagnostics.Stopwatch.GetTimestamp() - buildStart;
                if (prepared != null && Native.IsReady && Native.DocumentLoaderOverride == null
                    && entry.Bundle.m_NativeId != 0)
                {
                    // Only accepted documents advance the native incremental closure set.
                    var accepted = new List<long>(docs.Count);
                    foreach (var doc in docs) accepted.Add(doc.FileId);
                    Native.LoadDocuments(DocumentKey(entry, accepted, "accept"));
                }
                // Record any decoded documents that did not produce UnityEngine.Object instances
                // (e.g. missing-script MonoBehaviours, stripped/unsupported components) so later
                // incremental or concurrent speculative closures skip them instead of triggering
                // a false-negative LoadFull fallback.
                for (int i = 0; i < docs.Count; i++)
                {
                    long id = docs[i].FileId;
                    if (entry.Loaded == null || !entry.Loaded.Objects.ContainsKey(id))
                        (entry.NonObjectIds ??= new HashSet<long>()).Add(id);
                }
            }
            // Remember requested IDs that do not produce UnityEngine.Object instances (such as
            // MonoScript 115, AssetBundle 142, or missing scripts) so repeated lookups do not
            // re-decode them on every invocation.
            for (int i = 0; i < missing.Count; i++)
            {
                long id = missing[i];
                if (entry.Loaded == null || !entry.Loaded.Objects.ContainsKey(id))
                    (entry.NonObjectIds ??= new HashSet<long>()).Add(id);
            }
            long totalTicks = System.Diagnostics.Stopwatch.GetTimestamp() - startTicks;
            if (totalTicks >= SlowLoadWarnThresholdTicks)
                WarnSlowLoad(entry, "closure", docs.Count, nativeTicks, buildTicks, totalTicks);
            return true;
        }

        static void LoadFull(Entry entry, string guid)
        {
            if (entry.FullyLoaded) return;
            entry.FullyLoaded = true;
            long startTicks = System.Diagnostics.Stopwatch.GetTimestamp();
            var docs = Documents(entry.Bundle, entry.File);
            long nativeTicks = System.Diagnostics.Stopwatch.GetTimestamp() - startTicks;
            if (entry.Loaded != null && entry.Loaded.Objects.Count > 0)
            {
                var remaining = new List<YDocument>(docs.Count);
                foreach (var doc in docs)
                    if (!entry.Loaded.Objects.ContainsKey(doc.FileId))
                        remaining.Add(doc);
                docs = remaining;
            }
            long buildTicks = 0;
            if (docs.Count > 0)
            {
                // Named as soon as the file's objects exist, before any of them is read or a
                // script's callback can run an effect.
                bool hasVfx = HasVisualEffectDocument(docs);
                long buildStart = System.Diagnostics.Stopwatch.GetTimestamp();
                ObjectGraphBuilder.Build(docs, entry.File, guid, ObjectGraphBuilder.Kind.Bundle, null, f => MergeLoaded(entry, f, hasVfx), targetFile: entry.Loaded);
                buildTicks = System.Diagnostics.Stopwatch.GetTimestamp() - buildStart;
            }
            entry.UnloadedIds = null;
            s_Documents.Remove((entry.Bundle, entry.File));
            long totalTicks = System.Diagnostics.Stopwatch.GetTimestamp() - startTicks;
            if (totalTicks >= SlowLoadWarnThresholdTicks)
                WarnSlowLoad(entry, "full", docs.Count, nativeTicks, buildTicks, totalTicks);
        }

        /// <summary>Reloads leaf assets previously evicted from a still-open bundle by
        /// <see cref="UnityEngine.Resources.UnloadUnusedAssets"/> via <c>bundle:ids:</c> (bypassing
        /// native closure deduplication), falling back to full documents if the host does not
        /// support <c>bundle:ids:</c>.</summary>
        static void ReloadUnloadedIds(Entry entry, string guid, IReadOnlyList<long> ids, List<YDocument> prepared = null)
        {
            if (entry.UnloadedIds == null || entry.UnloadedIds.Count == 0 || ids == null || ids.Count == 0)
                return;
            List<long> toReload = null;
            for (int i = 0; i < ids.Count; i++)
            {
                long id = ids[i];
                if (id != 0
                    && entry.UnloadedIds.Contains(id)
                    && (entry.Loaded == null || !entry.Loaded.Objects.ContainsKey(id)))
                    (toReload ??= new List<long>()).Add(id);
            }
            if (toReload == null) return;
            List<YDocument> docs = prepared;
            if (docs != null && docs.Count != toReload.Count)
            {
                // A synchronous reader may have restored a subset during preparation.
                var wanted = new HashSet<long>(toReload);
                docs.RemoveAll(doc => !wanted.Contains(doc.FileId));
            }
            if (docs == null && !entry.ClosureUnsupported && entry.Bundle != null && entry.Bundle.m_NativeId != 0
                && !(s_Documents.TryGetValue((entry.Bundle, entry.File), out var weak) && weak.TryGetTarget(out _)))
            {
                try { docs = Native.LoadDocuments(DocumentKey(entry, toReload, "ids")); }
                catch (InvalidOperationException) { }
            }
            if (docs == null)
            {
                var allDocs = Documents(entry.Bundle, entry.File);
                var want = new HashSet<long>(toReload);
                docs = new List<YDocument>(toReload.Count);
                for (int i = 0; i < allDocs.Count; i++)
                    if (want.Contains(allDocs[i].FileId))
                        docs.Add(allDocs[i]);
            }
            if (docs.Count > 0)
            {
                bool hasVfx = HasVisualEffectDocument(docs);
                ObjectGraphBuilder.Build(docs, entry.File, guid, ObjectGraphBuilder.Kind.Bundle, null, f => MergeLoaded(entry, f, hasVfx), targetFile: entry.Loaded);
            }
            for (int i = 0; i < toReload.Count; i++)
                entry.UnloadedIds.Remove(toReload[i]);
            if (entry.UnloadedIds.Count == 0)
                entry.UnloadedIds = null;
        }

        /// <summary>Selectively decodes and builds only the requested local object IDs and their
        /// transitive local closure so <see cref="UnityEngine.AssetBundle.LoadAsset"/> avoids
        /// decoding every unrelated asset in a large bundle.</summary>
        internal static void LoadSubset(string guid, List<long> ids, List<YDocument> prepared = null, List<YDocument> reload = null)
        {
            if (ids == null || ids.Count == 0 || !s_Files.TryGetValue(guid, out var entry)) return;
            if (entry.UnloadedIds != null)
                ReloadUnloadedIds(entry, guid, ids, reload);
            if (entry.FullyLoaded) return;
            if (!LoadClosure(entry, guid, ids, prepared))
                LoadFull(entry, guid);
        }

        /// <summary>An object of a bundle file, loaded selectively by transitive local closure on
        /// first use (falling back to full-file decoding only for pre-populated test documents or
        /// hosts without closure support).</summary>
        internal static UnityEngine.Object Load(string guid, long fileId)
        {
            if (!s_Files.TryGetValue(guid, out var entry)) return null;
            if (entry.Loaded != null && entry.Loaded.Objects.TryGetValue(fileId, out var existing)) return existing;
            if (entry.UnloadedIds != null && entry.UnloadedIds.Contains(fileId))
            {
                ReloadUnloadedIds(entry, guid, new[] { fileId });
                if (entry.Loaded != null && entry.Loaded.Objects.TryGetValue(fileId, out var reloaded))
                    return reloaded;
            }
            if (entry.NonObjectIds != null && entry.NonObjectIds.Contains(fileId)) return null;
            if (!entry.FullyLoaded)
            {
                if (LoadClosure(entry, guid, new[] { fileId }))
                    return entry.Loaded != null && entry.Loaded.Objects.TryGetValue(fileId, out var selective) ? selective : null;
                LoadFull(entry, guid);
            }
            return entry.Loaded != null && entry.Loaded.Objects.TryGetValue(fileId, out var obj) ? obj : null;
        }

        /// <summary>A built VisualEffectAsset of a bundle's asset file learns the path its
        /// bundle's container lists it under (the project path it was built from), which tells
        /// it the project graph whose programs it runs with.</summary>
        static void NameBuiltGraphs(Entry entry)
        {
            var bundle = entry.Bundle;
            if (bundle == null || entry.File != bundle.m_AssetFile) return;
            foreach (var (name, _, _, asset) in bundle.m_Container)
                if (entry.Loaded.Objects.TryGetValue(asset, out var obj) && obj is UnityEngine.VFX.VisualEffectAsset graph) graph.NameBuiltPath(name);
        }

        static bool IsEvictableOpenBundleLeaf(UnityEngine.Object obj)
        {
            if (obj is null || obj.m_Destroyed) return false;
            if ((obj.HideFlagsNoThrow & UnityEngine.HideFlags.DontUnloadUnusedAsset) != 0) return false;
            return obj is UnityEngine.Texture2D
                || obj is UnityEngine.Cubemap
                || obj is UnityEngine.Texture2DArray
                || obj is UnityEngine.Texture3D
                || obj is UnityEngine.CubemapArray
                || obj is UnityEngine.Mesh
                || obj is UnityEngine.AudioClip
                || (obj is UnityEngine.TextAsset && obj.GetType() == typeof(UnityEngine.TextAsset));
        }

        static bool IsTrackableOrphan(UnityEngine.Object obj)
        {
            if (obj is null || obj.m_Destroyed) return false;
            return !(obj is UnityEngine.Shader
                || obj is UnityEngine.Component
                || obj is UnityEngine.GameObject
                || obj is UnityEngine.AssetBundle);
        }

        static void PruneDestroyedOrphans()
        {
            int write = 0;
            for (int read = 0; read < s_OrphanedAssets.Count; read++)
            {
                var obj = s_OrphanedAssets[read];
                if (obj is not null && !obj.m_Destroyed)
                    s_OrphanedAssets[write++] = obj;
            }
            if (write < s_OrphanedAssets.Count)
                s_OrphanedAssets.RemoveRange(write, s_OrphanedAssets.Count - write);
        }

        /// <summary>Asks the native host (Android, iOS, or desktop) to evict open-bundle
        /// serialized-file header indices, UnityFS decoded-block caches, and mobile decode/document
        /// caches after an unused-asset unload or boot/scene transition so transient native buffers
        /// do not inflate Peak PSS.</summary>
        internal static void TrimNativeCaches(bool force = false)
        {
            if (!force && !s_AnyBundleOpened && s_Files.Count == 0
                && !UnityEngine.ProjectInfo.IsAndroidPlayer && !UnityEngine.ProjectInfo.IsIosPlayer)
                return;
            if (!Native.HasCall && Native.CallOverride == null) return;
            try { Native.Call("bundle-trim-caches", "{}"); }
            catch (Exception) { }
        }

        /// <summary>Drops expired weak YAML document caches and destroyed orphan entries without
        /// forcing a GC pass.</summary>
        internal static void TrimCaches()
        {
            if (s_Documents.Count > 0)
            {
                List<(UnityEngine.AssetBundle, string)> deadDocs = null;
                foreach (var pair in s_Documents)
                {
                    bool live = pair.Value.TryGetTarget(out _);
                    if (!live || (s_Files.TryGetValue("bundle:" + pair.Key.Item2, out var entry) && entry.FullyLoaded))
                        (deadDocs ??= new List<(UnityEngine.AssetBundle, string)>()).Add(pair.Key);
                }
                if (deadDocs != null)
                    for (int i = 0; i < deadDocs.Count; i++) s_Documents.Remove(deadDocs[i]);
            }
            PruneDestroyedOrphans();
        }

        internal struct DetachedBundleAsset
        {
            internal Entry Entry;
            internal long FileId;
            internal string Name;
            internal Type Type;
            internal bool WasMain;
            internal bool WasInSourceObjects;
            internal WeakReference<UnityEngine.Object> Weak;
            internal Action ReleaseNative;
        }

        internal static bool HasUnloadCandidates()
        {
            PruneDestroyedOrphans();
            if (s_OrphanedAssets.Count > 0) return true;
            foreach (var entry in s_Files.Values)
            {
                if (entry.Loaded != null && entry.Loaded.Objects.Count > 0)
                    return true;
            }
            return false;
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
        static List<DetachedBundleAsset> DetachUnreachedCandidates()
        {
            if (!HasUnloadCandidates())
                return null;
            var reached = AssetDatabaseRuntime.Reachability.Walk();
            return DetachCandidates(reached);
        }

        internal static List<DetachedBundleAsset> DetachCandidates(HashSet<object> reached)
        {
            List<DetachedBundleAsset> detached = null;

            foreach (var entry in s_Files.Values)
            {
                if (entry.Loaded == null || entry.Loaded.Objects.Count == 0) continue;
                List<(long FileId, UnityEngine.Object Asset)> toDetach = null;
                foreach (var pair in entry.Loaded.Objects)
                {
                    var obj = pair.Value;
                    if (!IsEvictableOpenBundleLeaf(obj) || reached.Contains(obj)) continue;
                    (toDetach ??= new List<(long, UnityEngine.Object)>()).Add((pair.Key, obj));
                }
                if (toDetach == null) continue;
                for (int i = 0; i < toDetach.Count; i++)
                {
                    var (fileId, asset) = toDetach[i];
                    bool wasMain = ReferenceEquals(entry.Loaded.MainObject, asset);
                    bool wasInSource = entry.Loaded.SourceObjects != null && entry.Loaded.SourceObjects.Remove(asset);
                    if (wasMain)
                    {
                        entry.Loaded.MainFileId = fileId;
                        entry.Loaded.MainObject = null;
                    }
                    entry.Loaded.Objects.Remove(fileId);
                    (detached ??= new List<DetachedBundleAsset>()).Add(new DetachedBundleAsset
                    {
                        Entry = entry,
                        FileId = fileId,
                        Name = asset.m_Name ?? "",
                        Type = asset.GetType(),
                        WasMain = wasMain,
                        WasInSourceObjects = wasInSource,
                        Weak = new WeakReference<UnityEngine.Object>(asset),
                        ReleaseNative = asset.CreateDetachedNativeReleaser(),
                    });
                }
            }

            if (s_OrphanedAssets.Count > 0)
            {
                int keep = 0;
                for (int i = 0; i < s_OrphanedAssets.Count; i++)
                {
                    var obj = s_OrphanedAssets[i];
                    if (obj is null || obj.m_Destroyed) continue;
                    if ((obj.HideFlagsNoThrow & UnityEngine.HideFlags.DontUnloadUnusedAsset) != 0 || reached.Contains(obj))
                    {
                        s_OrphanedAssets[keep++] = obj;
                        continue;
                    }
                    (detached ??= new List<DetachedBundleAsset>()).Add(new DetachedBundleAsset
                    {
                        Entry = null,
                        FileId = 0,
                        Name = obj.m_Name ?? "",
                        Type = obj.GetType(),
                        Weak = new WeakReference<UnityEngine.Object>(obj),
                        ReleaseNative = obj.CreateDetachedNativeReleaser(),
                    });
                }
                if (keep < s_OrphanedAssets.Count)
                    s_OrphanedAssets.RemoveRange(keep, s_OrphanedAssets.Count - keep);
            }

            return detached;
        }

        /// <summary>Reclaims unreferenced leaf assets from still-open bundles (recording their file
        /// IDs so a subsequent <see cref="UnityEngine.AssetBundle.LoadAsset"/> reloads them) and
        /// unreferenced assets orphaned by <see cref="UnityEngine.AssetBundle.Unload(bool)"/> with
        /// <c>unloadAllLoadedObjects: false</c>, verifying heap unreachability via a weak-reference
        /// GC probe before releasing native GPU/audio handles.</summary>
        internal static int UnloadUnused()
        {
            if (s_Files.Count == 0 && s_OrphanedAssets.Count == 0) return 0;
            var detached = DetachUnreachedCandidates();
            if (detached == null || detached.Count == 0) return 0;

            UnityEngine.Resources.RunUnloadGcCollect();
            return FinalizeDetached(detached, compactRegistry: true);
        }

        internal static int FinalizeDetached(List<DetachedBundleAsset> detached, bool compactRegistry)
        {
            if (detached == null || detached.Count == 0) return 0;

            int unloaded = 0;
            for (int i = 0; i < detached.Count; i++)
            {
                var item = detached[i];
                if (item.Weak.TryGetTarget(out var stillHeld))
                {
                    if (item.Entry != null && item.Entry.Loaded != null)
                    {
                        item.Entry.Loaded.Objects[item.FileId] = stillHeld;
                        if (item.WasMain) item.Entry.Loaded.MainObject = stillHeld;
                        if (item.WasInSourceObjects)
                            (item.Entry.Loaded.SourceObjects ??= new HashSet<UnityEngine.Object>(ReferenceEqualityComparer.Instance)).Add(stillHeld);
                    }
                    else if (!stillHeld.m_Destroyed)
                    {
                        s_OrphanedAssets.Add(stillHeld);
                    }
                    continue;
                }

                try
                {
                    item.ReleaseNative?.Invoke();
                }
                catch (Exception e)
                {
                    UnityEngine.Debug.LogWarning($"Unbound: Resources.UnloadUnusedAssets releasing native resources for bundle asset '{item.Name}' ({item.Type.Name}): {e.Message}");
                }

                if (item.Entry != null)
                {
                    (item.Entry.UnloadedIds ??= new HashSet<long>()).Add(item.FileId);
                    item.Entry.UnloadEpoch++;
                }
                unloaded++;
            }

            if (compactRegistry && unloaded > 0)
                ObjectRegistry.Compact();
            return unloaded;
        }

        internal static void Unregister(string file, bool destroyObjects)
        {
            var guid = "bundle:" + file;
            if (!s_Files.TryGetValue(guid, out var entry)) return;
            if (!destroyObjects && entry.Loaded != null)
            {
                // Rehydrate any surviving dehydrated bundle meshes while this bundle is still open
                // so post-Unload(false) MeshCollider / ParticleSystem / StaticBatching / CloneObject
                // reads never lose their source geometry.
                foreach (var obj in entry.Loaded.Objects.Values)
                {
                    if (obj is UnityEngine.Mesh mesh
                        && !mesh.m_Destroyed
                        && mesh.m_DeferredModel
                        && string.Equals(mesh.m_SerializedGuid, guid, StringComparison.Ordinal))
                    {
                        mesh.EnsureModelLoaded();
                    }
                }
            }
            s_Files.Remove(guid);
            s_Documents.Remove((entry.Bundle, file));
            List<(string File, long Id)> scriptKeys = null;
            foreach (var key in s_Scripts.Keys)
                if (key.File == guid) (scriptKeys ??= new List<(string, long)>()).Add(key);
            if (scriptKeys != null)
                for (int i = 0; i < scriptKeys.Count; i++) s_Scripts.Remove(scriptKeys[i]);
            PruneDestroyedOrphans();
            if (entry.Loaded != null)
            {
                if (destroyObjects)
                {
                    foreach (var obj in entry.Loaded.Objects.Values)
                        if (obj != null && !(obj is UnityEngine.Shader) && !(obj is UnityEngine.Component))
                            UnityEngine.Object.DestroyImmediate(obj, true);
                    entry.Loaded.Objects.Clear();
                    entry.Loaded.MainObject = null;
                    entry.Loaded.SourceObjects?.Clear();
                }
                else
                {
                    foreach (var obj in entry.Loaded.Objects.Values)
                        if (IsTrackableOrphan(obj))
                            s_OrphanedAssets.Add(obj);
                }
                entry.Loaded = null;
            }
            entry.NonObjectIds = null;
            entry.UnloadedIds = null;
        }
    }
}

namespace UnityEngine
{
    public enum AssetBundleLoadResult
    {
        Success = 0,
        Cancelled = 1,
        NotMatchingCrc = 2,
        FailedCache = 3,
        NotValidAssetBundle = 4,
        NoSerializedData = 5,
        NotCompatible = 6,
        AlreadyLoaded = 7,
        FailedRead = 8,
        FailedDecompression = 9,
        FailedWrite = 10,
        FailedDeleteRecompressionTarget = 11,
        RecompressionTargetIsLoaded = 12,
        RecompressionTargetExistsButNotArchive = 13,
    }

    /// <summary>How a bundle is compressed (the recompression API's argument).</summary>
    [global::System.Serializable] public partial struct BuildCompression
    {
        CompressionType m_Compression;
        CompressionLevel m_Level;
        uint m_BlockSize;

        BuildCompression(CompressionType compression, CompressionLevel level, uint blockSize)
        {
            m_Compression = compression;
            m_Level = level;
            m_BlockSize = blockSize;
        }

        public static readonly BuildCompression Uncompressed = new BuildCompression(CompressionType.None, CompressionLevel.Maximum, 128 * 1024);
        public static readonly BuildCompression LZ4 = new BuildCompression(CompressionType.Lz4HC, CompressionLevel.Maximum, 128 * 1024);
        public static readonly BuildCompression LZMA = new BuildCompression(CompressionType.Lzma, CompressionLevel.Maximum, 128 * 1024);
        public static readonly BuildCompression UncompressedRuntime = Uncompressed;
        public static readonly BuildCompression LZ4Runtime = new BuildCompression(CompressionType.Lz4, CompressionLevel.Maximum, 128 * 1024);

        public CompressionType compression { get => m_Compression; private set => m_Compression = value; }
        public CompressionLevel level { get => m_Level; private set => m_Level = value; }
        public uint blockSize { get => m_BlockSize; private set => m_BlockSize = value; }
    }
}

namespace UnityEngine
{
    public enum CompressionType
    {
        None = 0,
        Lzma = 1,
        Lz4 = 2,
        Lz4HC = 3,
    }

    public enum CompressionLevel
    {
        None = 0,
        Fastest = 1,
        Fast = 2,
        Normal = 3,
        High = 4,
        Maximum = 5,
    }
}

namespace Unbound.Runtime
{
    using UnityEngine;

    internal sealed class AssetBundleCreateRequestState : AsyncOperationState
    {
        internal AssetBundle AssetBundle;
        internal bool Finalized;
    }

    internal sealed class AssetBundleRequestState : AsyncOperationState
    {
        internal Object Asset;
        internal Object[] AllAssets = Array.Empty<Object>();

        internal Object[] LiveAssets()
        {
            // Unload(true) destroys results after the completion event (assetasync).
            for (int i = 0; i < AllAssets.Length; i++)
                if (AllAssets[i] == null)
                {
                    AllAssets = Array.FindAll(AllAssets, static obj => obj != null);
                    Asset = AllAssets.Length > 0 ? AllAssets[0] : null;
                    break;
                }
            return AllAssets;
        }
    }

    internal sealed class AssetBundleRecompressState : AsyncOperationState
    {
        internal string InputPath;
        internal string OutputPath;
        internal AssetBundleLoadResult Result;
    }
}

