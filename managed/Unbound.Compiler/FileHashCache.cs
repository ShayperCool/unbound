using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;

namespace Unbound.Compiler;

/// <summary>
/// Persistent, stamp-validated SHA-256 content-hash cache stored under the compiler cache
/// directory (<c>file-hashes-v2.bin</c>) plus per-compile memoization of file identity strings.
///
/// Confirmed immutable runtime artifacts (e.g. CoreCLR/BCL assemblies under the .NET runtime
/// directory) reuse persisted digests when their <c>(LastWriteTimeUtc.Ticks, Length)</c> stamp
/// matches outside the 2-second racy-mtime guard. Mutable project sources, references, plugins,
/// analyzers, and additional files always verify content bytes once per compilation entry so
/// same-length, preserved-mtime edits can never serve stale outputs.
/// </summary>
internal sealed class FileHashCache
{
    const uint Magic = 0x31434855; // "UHC1"
    const int FormatVersion = 2;
    const int MaxEntries = 65536;
    const long RacyMtimeMarginTicks = TimeSpan.TicksPerSecond * 2;
    internal const string FileName = "file-hashes-v2.bin";

    static readonly StringComparison s_PathComparison =
        OperatingSystem.IsLinux() ? StringComparison.Ordinal : StringComparison.OrdinalIgnoreCase;
    static readonly string[] s_ImmutableRoots = BuildImmutableRoots();

    readonly string? _path;
    readonly long _openedAtTicks;
    long _recordedAtTicks;
    readonly ConcurrentDictionary<string, (long Ticks, long Length, string Hash)> _hashes =
        new(StringComparer.Ordinal);
    readonly ConcurrentDictionary<string, (long Ticks, long Length, string Hash)> _sessionHashes =
        new(StringComparer.Ordinal);
    readonly ConcurrentDictionary<string, string> _identities = new(StringComparer.Ordinal);
    volatile bool _dirty;

    internal bool HasPersistedEntries { get; private set; }

    FileHashCache(string? path, long? openedAtTicks = null)
    {
        _path = path;
        _openedAtTicks = openedAtTicks ?? DateTime.UtcNow.Ticks;
    }

    static string[] BuildImmutableRoots()
    {
        var roots = new List<string>(2);
        void AddRoot(string? dir)
        {
            if (string.IsNullOrEmpty(dir)) return;
            try
            {
                var full = Path.GetFullPath(dir);
                if (!full.EndsWith(Path.DirectorySeparatorChar))
                    full += Path.DirectorySeparatorChar;
                bool exists = false;
                for (int i = 0; i < roots.Count; i++)
                {
                    if (string.Equals(roots[i], full, s_PathComparison))
                    {
                        exists = true;
                        break;
                    }
                }
                if (!exists)
                    roots.Add(full);
            }
            catch (Exception) { }
        }
        AddRoot(RuntimeEnvironment.GetRuntimeDirectory());
        AddRoot(Path.GetDirectoryName(typeof(object).Assembly.Location));
        return roots.ToArray();
    }

    /// <summary>Returns whether <paramref name="resolvedPath"/> belongs to a confirmed immutable
    /// runtime distribution directory (where stamp-only cache reuse is sound).</summary>
    internal static bool IsImmutableArtifact(string resolvedPath)
    {
        if (string.IsNullOrEmpty(resolvedPath))
            return false;
        for (int i = 0; i < s_ImmutableRoots.Length; i++)
        {
            if (resolvedPath.StartsWith(s_ImmutableRoots[i], s_PathComparison))
                return true;
        }
        return false;
    }

    bool IsStampSafe(long ticks) =>
        _recordedAtTicks > ticks && (_recordedAtTicks - ticks) >= RacyMtimeMarginTicks;

    internal static FileHashCache Load(string? cacheDir, long? openedAtTicks = null)
    {
        if (string.IsNullOrEmpty(cacheDir))
            return new FileHashCache(null, openedAtTicks);
        var path = Path.Combine(cacheDir, FileName);
        var cache = new FileHashCache(path, openedAtTicks);
        if (!File.Exists(path))
            return cache;
        try
        {
            using var stream = File.OpenRead(path);
            using var reader = new BinaryReader(stream, Encoding.UTF8);
            if (reader.ReadUInt32() != Magic || reader.ReadInt32() != FormatVersion)
            {
                cache._dirty = true;
                return cache;
            }
            long recordedAtTicks = reader.ReadInt64();
            int count = reader.ReadInt32();
            if (count < 0 || count > MaxEntries)
            {
                cache._dirty = true;
                return cache;
            }
            for (int i = 0; i < count; i++)
            {
                string key = reader.ReadString();
                long ticks = reader.ReadInt64();
                long length = reader.ReadInt64();
                string hash = reader.ReadString();
                cache._hashes[key] = (ticks, length, hash);
            }
            if (stream.Position != stream.Length)
            {
                cache._hashes.Clear();
                cache._dirty = true;
                return cache;
            }
            cache._recordedAtTicks = recordedAtTicks;
            cache.HasPersistedEntries = !cache._hashes.IsEmpty;
        }
        catch (Exception e) when (e is IOException || e is UnauthorizedAccessException || e is EndOfStreamException || e is FormatException)
        {
            // Corrupt or truncated cache file: start fresh cleanly and rewrite on next save.
            cache._hashes.Clear();
            cache._recordedAtTicks = 0;
            cache.HasPersistedEntries = false;
            cache._dirty = true;
        }
        return cache;
    }

    internal static (string ResolvedPath, long Ticks, long Length, bool Exists) StatTarget(string path)
    {
        var info = new FileInfo(path);
        if (!info.Exists)
            return (info.FullName, 0, 0, false);
        if ((info.Attributes & FileAttributes.ReparsePoint) != 0)
        {
            try
            {
                if (info.ResolveLinkTarget(returnFinalTarget: true) is FileInfo target)
                    info = target;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
            }
            if (!info.Exists)
                return (info.FullName, 0, 0, false);
        }
        return (info.FullName, info.LastWriteTimeUtc.Ticks, info.Length, true);
    }

    /// <summary>Returns the memoized content-addressed <c>path=sha256</c> identity string for this
    /// compile run (verifying content bytes once per compile for mutable files, while allowing the
    /// stamp-validated fast path for confirmed immutable runtime artifacts).</summary>
    internal string GetFileIdentity(string path)
    {
        return _identities.GetOrAdd(path, p =>
        {
            var (resolved, ticks, length, exists) = StatTarget(p);
            if (!exists)
                return $"{p}:missing";
            try
            {
                var hash = GetHashWithStamp(resolved, p, ticks, length, out _);
                return $"{p}={hash}";
            }
            catch (Exception e) when (e is FileNotFoundException || e is DirectoryNotFoundException)
            {
                return $"{p}:missing";
            }
        });
    }

    /// <summary>Returns the SHA-256 hex digest of <paramref name="path"/>, verifying bytes on
    /// first access in this compile run for mutable files and reusing persisted stamps for
    /// confirmed immutable runtime artifacts.</summary>
    internal string GetHash(string path)
    {
        var (resolved, ticks, length, _) = StatTarget(path);
        return GetHashWithStamp(resolved, path, ticks, length, out _);
    }

    /// <summary>Same as <see cref="GetHash(string)"/> when the caller already has the file's
    /// resolved target stamp (avoiding a duplicate stat).</summary>
    internal string GetHashForPlainFile(string path, long ticks, long length)
    {
        return GetHashWithStamp(path, path, ticks, length, out _);
    }

    /// <summary>Like <see cref="GetHashForPlainFile"/>, returning the raw bytes in
    /// <paramref name="readBytes"/> when reading the file from disk was required so compiles can
    /// reuse the buffer for Roslyn parsing and source-store persistence without re-reading.</summary>
    internal string GetHashForPlainFile(string path, long ticks, long length, out byte[]? readBytes)
    {
        return GetHashWithStamp(path, path, ticks, length, out readBytes);
    }

    string GetHashWithStamp(string cacheKey, string readPath, long ticks, long length, out byte[]? readBytes)
    {
        readBytes = null;
        if (ticks != 0)
        {
            if (_sessionHashes.TryGetValue(cacheKey, out var sessionEntry)
                && sessionEntry.Ticks == ticks
                && sessionEntry.Length == length)
            {
                return sessionEntry.Hash;
            }
            if (IsImmutableArtifact(cacheKey)
                && _hashes.TryGetValue(cacheKey, out var cached)
                && cached.Ticks == ticks
                && cached.Length == length
                && IsStampSafe(cached.Ticks))
            {
                _sessionHashes[cacheKey] = (ticks, length, cached.Hash);
                return cached.Hash;
            }
        }
        var bytes = File.ReadAllBytes(readPath);
        readBytes = bytes;
        string hash = Convert.ToHexStringLower(SHA256.HashData(bytes));
        if (ticks != 0)
        {
            _sessionHashes[cacheKey] = (ticks, length, hash);
            if (_hashes.TryGetValue(cacheKey, out var existing))
            {
                bool sameEntry = existing.Ticks == ticks
                    && existing.Length == length
                    && string.Equals(existing.Hash, hash, StringComparison.Ordinal);
                bool needsStampCutoffRefresh = IsImmutableArtifact(cacheKey) && !IsStampSafe(existing.Ticks);
                if (!sameEntry || needsStampCutoffRefresh)
                {
                    _hashes[cacheKey] = (ticks, length, hash);
                    _dirty = true;
                }
            }
            else if (_hashes.Count < MaxEntries)
            {
                _hashes[cacheKey] = (ticks, length, hash);
                _dirty = true;
            }
        }
        return hash;
    }

    /// <summary>Invalidates in-memory and persisted cache entries for <paramref name="path"/>
    /// (and its resolved symlink target, if any) after an external or compiler write event.</summary>
    internal void Invalidate(string path)
    {
        if (string.IsNullOrEmpty(path)) return;
        _identities.TryRemove(path, out _);
        _sessionHashes.TryRemove(path, out _);
        string resolved;
        try
        {
            resolved = StatTarget(path).ResolvedPath;
        }
        catch (Exception)
        {
            resolved = Path.GetFullPath(path);
        }
        if (!string.Equals(resolved, path, StringComparison.Ordinal))
        {
            _identities.TryRemove(resolved, out _);
            _sessionHashes.TryRemove(resolved, out _);
        }
        if (_hashes.TryRemove(path, out _))
            _dirty = true;
        if (!string.Equals(resolved, path, StringComparison.Ordinal) && _hashes.TryRemove(resolved, out _))
            _dirty = true;
    }

    internal void RecordHash(string path, long ticks, long length, string hash)
    {
        if (ticks == 0 || string.IsNullOrEmpty(path)) return;
        _identities.TryRemove(path, out _);
        _sessionHashes[path] = (ticks, length, hash);
        if (_hashes.TryGetValue(path, out var existing))
        {
            bool sameEntry = existing.Ticks == ticks
                && existing.Length == length
                && string.Equals(existing.Hash, hash, StringComparison.Ordinal);
            bool needsStampCutoffRefresh = IsImmutableArtifact(path) && !IsStampSafe(existing.Ticks);
            if (!sameEntry || needsStampCutoffRefresh)
            {
                _hashes[path] = (ticks, length, hash);
                _dirty = true;
            }
        }
        else if (_hashes.Count < MaxEntries)
        {
            _hashes[path] = (ticks, length, hash);
            _dirty = true;
        }
    }

    internal void SaveIfDirty()
    {
        if (!_dirty || string.IsNullOrEmpty(_path)) return;
        string? temp = null;
        try
        {
            var dir = Path.GetDirectoryName(_path);
            if (!string.IsNullOrEmpty(dir))
                Directory.CreateDirectory(dir);
            // Anchor the racy-mtime cutoff to when this compile started (before any file was read)
            // rather than when SaveIfDirty runs, so a slow compile (>2s) can never falsely mark a
            // file that was racy at read time as safe.
            long recordedAtTicks = _openedAtTicks;
            temp = _path + "." + Environment.ProcessId + "." + Environment.CurrentManagedThreadId + "." + Guid.NewGuid().ToString("N") + ".tmp";
            using (var stream = File.Create(temp))
            using (var writer = new BinaryWriter(stream, Encoding.UTF8))
            {
                var snapshot = _hashes.ToArray();
                int count = Math.Min(snapshot.Length, MaxEntries);
                writer.Write(Magic);
                writer.Write(FormatVersion);
                writer.Write(recordedAtTicks);
                writer.Write(count);
                for (int i = 0; i < count; i++)
                {
                    var (key, val) = snapshot[i];
                    writer.Write(key);
                    writer.Write(val.Ticks);
                    writer.Write(val.Length);
                    writer.Write(val.Hash);
                }
            }
            File.Move(temp, _path, overwrite: true);
            _recordedAtTicks = recordedAtTicks;
            _dirty = false;
        }
        catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
        {
            if (temp != null)
            {
                try { File.Delete(temp); } catch { }
            }
        }
    }
}
