using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Collections.Immutable;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Diagnostics;
using Microsoft.CodeAnalysis.Text;

namespace Unbound.Compiler;

/// <summary>
/// Captured file bytes, content hash, and PE assembly metadata for one analyzer or dependency DLL,
/// reusable within a single <see cref="CompilerService.Compile"/> batch so shared generator DLLs
/// are read and hashed at most once per compilation entry.
/// </summary>
internal sealed class CapturedAnalyzerFile
{
    public required string FullPath { get; init; }
    public required string ResolvedPath { get; init; }
    public required string AssemblyName { get; init; }
    public required string ContentHash { get; init; }
    public required byte[] Bytes { get; init; }
    public required ImmutableArray<string> ReferencedAssemblyNames { get; init; }
}

/// <summary>
/// One entry in a <see cref="GeneratorSnapshot"/>: either an explicitly requested generator/analyzer
/// DLL (<see cref="IsPrimary"/> = true) or a transitively resolved non-system dependency DLL.
/// </summary>
internal sealed class GeneratorSnapshotEntry
{
    public required string RequestedPath { get; init; }
    public required string FullPath { get; init; }
    public required string ResolvedPath { get; init; }
    public required string AssemblyName { get; init; }
    public required string ContentHash { get; init; }
    public required bool IsPrimary { get; init; }
    public required bool Exists { get; init; }
    public byte[]? Bytes { get; init; }
    public ImmutableArray<string> ReferencedAssemblyNames { get; init; } = ImmutableArray<string>.Empty;
}

/// <summary>
/// Unified content-hashed snapshot of all generator DLLs and their resolved local dependencies,
/// shared by compiler cache keys, the isolated collectible loader, and the Roslyn generator driver.
/// </summary>
internal sealed class GeneratorSnapshot
{
    /// <summary>Bump whenever generator snapshot hashing, dependency discovery, or loading semantics change.</summary>
    internal const string PolicyVersion = "unbound-sg-policy-2";

    internal static readonly GeneratorSnapshot Empty = new()
    {
        Entries = ImmutableArray<GeneratorSnapshotEntry>.Empty,
        PrimaryEntries = ImmutableArray<GeneratorSnapshotEntry>.Empty,
        SnapshotHash = ComputeHash($"sg-policy {PolicyVersion}\n"),
        CacheKeyBlock = $"sg-policy {PolicyVersion}\n",
        HasExistingPrimary = false,
        HasPropertyBagGenerator = false,
        HasUxmlGenerator = false,
    };

    public required ImmutableArray<GeneratorSnapshotEntry> Entries { get; init; }
    public required ImmutableArray<GeneratorSnapshotEntry> PrimaryEntries { get; init; }
    public required string SnapshotHash { get; init; }
    public required string CacheKeyBlock { get; init; }
    public required bool HasExistingPrimary { get; init; }
    public required bool HasPropertyBagGenerator { get; init; }
    public required bool HasUxmlGenerator { get; init; }

    /// <summary>Derives a sub-snapshot containing only the primary entries accepted by
    /// <paramref name="keepPrimary"/> and their transitively reachable dependencies, reusing the
    /// already-captured bytes and hashes with zero disk I/O.</summary>
    internal GeneratorSnapshot FilterPrimary(Func<GeneratorSnapshotEntry, bool> keepPrimary)
    {
        var keptPrimaries = new List<GeneratorSnapshotEntry>(PrimaryEntries.Length);
        foreach (var entry in PrimaryEntries)
        {
            if (entry.Exists && keepPrimary(entry))
                keptPrimaries.Add(entry);
        }
        if (keptPrimaries.Count == 0)
            return Empty;
        if (keptPrimaries.Count == PrimaryEntries.Length && PrimaryEntries.All(e => e.Exists))
            return this;

        var bySimpleName = new Dictionary<string, GeneratorSnapshotEntry>(StringComparer.OrdinalIgnoreCase);
        foreach (var entry in Entries)
        {
            if (!entry.Exists) continue;
            bySimpleName.TryAdd(entry.AssemblyName, entry);
            var stem = Path.GetFileNameWithoutExtension(entry.FullPath);
            if (!string.IsNullOrEmpty(stem))
                bySimpleName.TryAdd(stem, entry);
        }

        var included = new Dictionary<string, GeneratorSnapshotEntry>(StringComparer.Ordinal);
        var queue = new Queue<GeneratorSnapshotEntry>();
        foreach (var primary in keptPrimaries)
        {
            if (included.TryAdd(primary.FullPath, primary))
                queue.Enqueue(primary);
        }

        while (queue.Count > 0)
        {
            var current = queue.Dequeue();
            foreach (var refName in current.ReferencedAssemblyNames)
            {
                if (bySimpleName.TryGetValue(refName, out var dep) && included.TryAdd(dep.FullPath, dep))
                    queue.Enqueue(dep);
            }
        }

        return Build(keptPrimaries, included.Values);
    }

    /// <summary>Verifies that every existing generator and dependency executed in this snapshot
    /// matches the exact path and content hash recorded in <paramref name="planned"/>.</summary>
    internal bool IsConsistentWith(GeneratorSnapshot planned)
    {
        if (ReferenceEquals(this, planned) || !HasExistingPrimary)
            return true;
        var plannedByPath = new Dictionary<string, string>(planned.Entries.Length, StringComparer.Ordinal);
        foreach (var entry in planned.Entries)
        {
            if (entry.Exists)
                plannedByPath[entry.FullPath] = entry.ContentHash;
        }
        foreach (var entry in Entries)
        {
            if (!entry.Exists) continue;
            if (!plannedByPath.TryGetValue(entry.FullPath, out var plannedHash)
                || !string.Equals(plannedHash, entry.ContentHash, StringComparison.Ordinal))
            {
                return false;
            }
        }
        return true;
    }

    internal static GeneratorSnapshot Build(
        IReadOnlyList<GeneratorSnapshotEntry> primaryEntries,
        IEnumerable<GeneratorSnapshotEntry> allEntries)
    {
        var primarySet = new HashSet<string>(StringComparer.Ordinal);
        bool hasExistingPrimary = false;
        bool hasPropBag = false;
        bool hasUxml = false;
        foreach (var entry in primaryEntries)
        {
            if (entry.Exists)
            {
                primarySet.Add(entry.FullPath);
                hasExistingPrimary = true;
                var fileName = Path.GetFileName(entry.FullPath);
                if (string.Equals(fileName, "Unity.Properties.SourceGenerator.dll", StringComparison.OrdinalIgnoreCase))
                    hasPropBag = true;
                else if (string.Equals(fileName, "Unity.UIToolkit.SourceGenerator.dll", StringComparison.OrdinalIgnoreCase))
                    hasUxml = true;
            }
        }

        var depEntries = allEntries
            .Where(e => e.Exists && !primarySet.Contains(e.FullPath))
            .OrderBy(e => e.FullPath, StringComparer.Ordinal)
            .ToList();

        var orderedAll = ImmutableArray.CreateBuilder<GeneratorSnapshotEntry>(primaryEntries.Count + depEntries.Count);
        orderedAll.AddRange(primaryEntries);
        orderedAll.AddRange(depEntries);

        var keyBuilder = new StringBuilder(256);
        keyBuilder.Append("sg-policy ").Append(PolicyVersion).Append('\n');
        foreach (var entry in primaryEntries)
        {
            if (entry.Exists)
                keyBuilder.Append("analyzer ").Append(entry.RequestedPath).Append('=').Append(entry.ContentHash).Append('\n');
            else
                keyBuilder.Append("analyzer ").Append(entry.RequestedPath).Append(":missing\n");
        }
        foreach (var dep in depEntries)
        {
            keyBuilder.Append("analyzer-dep ")
                .Append(dep.FullPath).Append('|')
                .Append(dep.AssemblyName).Append('=')
                .Append(dep.ContentHash).Append('\n');
        }

        var hashBuilder = new StringBuilder(256);
        hashBuilder.Append(PolicyVersion).Append('\n');
        foreach (var entry in primaryEntries)
        {
            hashBuilder.Append(entry.Exists ? "P:" : "M:")
                .Append(entry.FullPath).Append('|')
                .Append(entry.AssemblyName).Append('|')
                .Append(entry.ContentHash).Append('\n');
        }
        foreach (var dep in depEntries)
        {
            hashBuilder.Append("D:")
                .Append(dep.FullPath).Append('|')
                .Append(dep.AssemblyName).Append('|')
                .Append(dep.ContentHash).Append('\n');
        }

        return new GeneratorSnapshot
        {
            Entries = orderedAll.ToImmutable(),
            PrimaryEntries = primaryEntries.ToImmutableArray(),
            SnapshotHash = ComputeHash(hashBuilder.ToString()),
            CacheKeyBlock = keyBuilder.ToString(),
            HasExistingPrimary = hasExistingPrimary,
            HasPropertyBagGenerator = hasPropBag,
            HasUxmlGenerator = hasUxml,
        };
    }

    static string ComputeHash(string text) =>
        Convert.ToHexStringLower(SHA256.HashData(Encoding.UTF8.GetBytes(text)));
}

/// <summary>
/// The Roslyn source generators the Editor runs on every script assembly (UI Toolkit's
/// UxmlElement code, Unity.Properties, ...), with the additional files the Editor gives them: a
/// <c>&lt;assembly&gt;.UnityAdditionalFile.txt</c> holding the project directory, and the
/// project's <c>*.&lt;Analyzer&gt;.additionalfile</c> assets meant for the assembly's analyzers.
///
/// Generator assemblies and their non-system dependencies load into isolated collectible
/// <see cref="AssemblyLoadContext"/> instances keyed by <see cref="GeneratorSnapshot.SnapshotHash"/>
/// (while Roslyn and runtime assemblies retain shared identity from
/// <see cref="AssemblyLoadContext.Default"/>). Replacing a generator DLL or any of its local
/// dependencies computes a new snapshot hash, supersedes and unloads the old load context, and
/// executes fresh code without ever reusing stale types or poisoning the disk cache.
/// </summary>
static class SourceGenerators
{
    static readonly HashSet<string> s_DefaultSharedAssemblies = BuildDefaultSharedAssemblies();
    static readonly object s_CacheLock = new();
    static readonly object s_EntryLock = new();
    static readonly Dictionary<string, CachedGeneratorContext> s_BySnapshotHash = new(StringComparer.Ordinal);
    static readonly List<WeakReference> s_SupersededContexts = new();
    static int s_TotalContextLoads;

    /// <summary>Diagnostic counter of isolated collectible generator load contexts created in this process.</summary>
    internal static int TotalContextLoads => Volatile.Read(ref s_TotalContextLoads);

    /// <summary>Diagnostic count of currently cached live generator load contexts.</summary>
    internal static int CachedContextCount
    {
        get
        {
            lock (s_CacheLock)
                return s_BySnapshotHash.Count;
        }
    }

    /// <summary>Returns a weak reference to the collectible <see cref="AssemblyLoadContext"/>
    /// currently cached for <paramref name="snapshotHash"/>, if present (for unloading tests).</summary>
    internal static WeakReference? TryGetContextWeakReference(string snapshotHash)
    {
        lock (s_CacheLock)
        {
            return s_BySnapshotHash.TryGetValue(snapshotHash, out var entry)
                ? new WeakReference(entry.Context, trackResurrection: true)
                : null;
        }
    }

    /// <summary>Returns weak references to contexts that have been superseded and scheduled for
    /// unload since the last call to <see cref="ClearSupersededWeakReferences"/>.</summary>
    internal static WeakReference[] SnapshotSupersededWeakReferences()
    {
        lock (s_CacheLock)
            return s_SupersededContexts.ToArray();
    }

    internal static void ClearSupersededWeakReferences()
    {
        lock (s_CacheLock)
            s_SupersededContexts.Clear();
    }

    /// <summary>Evicts and initiates unload on every cached generator context (used in tests or
    /// shutdown to reclaim collectible generator contexts).</summary>
    internal static void UnloadAll()
    {
        List<GeneratorLoadContext> toUnload;
        lock (s_CacheLock)
        {
            toUnload = new List<GeneratorLoadContext>(s_BySnapshotHash.Count);
            foreach (var entry in s_BySnapshotHash.Values)
            {
                entry.PendingUnload = true;
                s_SupersededContexts.Add(new WeakReference(entry.Context, trackResurrection: true));
                if (entry.ActiveUsers == 0)
                    toUnload.Add(entry.Context);
            }
            s_BySnapshotHash.Clear();
        }
        foreach (var ctx in toUnload)
            ctx.BeginUnload();
    }

    static HashSet<string> BuildDefaultSharedAssemblies()
    {
        var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "mscorlib",
            "netstandard",
            "System",
            "System.Private.CoreLib",
            "Microsoft.CodeAnalysis",
            "Microsoft.CodeAnalysis.CSharp",
            "Microsoft.CodeAnalysis.Workspaces",
        };
        try
        {
            var runtimeDir = RuntimeEnvironment.GetRuntimeDirectory();
            if (Directory.Exists(runtimeDir))
            {
                foreach (var dll in Directory.GetFiles(runtimeDir, "*.dll"))
                {
                    var stem = Path.GetFileNameWithoutExtension(dll);
                    if (!string.IsNullOrEmpty(stem))
                        names.Add(stem);
                }
            }
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }

        // Keep Roslyn and every assembly it binds against in Default so generator types implement
        // the exact ISourceGenerator/IIncrementalGenerator/Compilation identities of this compiler.
        void AddAssemblyGraph(Assembly root)
        {
            var queue = new Queue<Assembly>();
            var visited = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            queue.Enqueue(root);
            while (queue.Count > 0)
            {
                var asm = queue.Dequeue();
                var name = asm.GetName().Name;
                if (string.IsNullOrEmpty(name) || !visited.Add(name))
                    continue;
                names.Add(name);
                foreach (var reference in asm.GetReferencedAssemblies())
                {
                    if (!string.IsNullOrEmpty(reference.Name))
                    {
                        names.Add(reference.Name);
                        if (!visited.Contains(reference.Name))
                        {
                            try
                            {
                                var loaded = AssemblyLoadContext.Default.LoadFromAssemblyName(reference);
                                queue.Enqueue(loaded);
                            }
                            catch
                            {
                                // Optional or platform-specific reference not loaded in Default.
                            }
                        }
                    }
                }
            }
        }
        AddAssemblyGraph(typeof(Compilation).Assembly);
        AddAssemblyGraph(typeof(CSharpCompilation).Assembly);
        return names;
    }

    internal static bool IsSharedDefaultAssembly(string? simpleName) =>
        !string.IsNullOrEmpty(simpleName) && s_DefaultSharedAssemblies.Contains(simpleName);

    /// <summary>Captures a unified, content-hashed snapshot of all requested analyzer paths and
    /// their transitively resolved local dependencies. Always reads and hashes file bytes once per
    /// batch (via <paramref name="batchMemo"/>), never trusting mtime/size stamps.</summary>
    internal static GeneratorSnapshot CaptureSnapshot(
        IEnumerable<string> paths,
        ConcurrentDictionary<string, CapturedAnalyzerFile?>? batchMemo = null)
    {
        var requested = new List<string>();
        var seenRequested = new HashSet<string>(StringComparer.Ordinal);
        foreach (var raw in paths)
        {
            if (string.IsNullOrEmpty(raw) || !seenRequested.Add(raw))
                continue;
            requested.Add(raw);
        }
        if (requested.Count == 0)
            return GeneratorSnapshot.Empty;

        var primaryEntries = new List<GeneratorSnapshotEntry>(requested.Count);
        var entriesByFullPath = new Dictionary<string, GeneratorSnapshotEntry>(StringComparer.Ordinal);
        var pathBySimpleName = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var primaryDirs = new List<string>();
        var seenDirs = new HashSet<string>(StringComparer.Ordinal);
        var queue = new Queue<GeneratorSnapshotEntry>();

        void TrackDir(string filePath)
        {
            var dir = Path.GetDirectoryName(filePath);
            if (!string.IsNullOrEmpty(dir) && seenDirs.Add(dir))
                primaryDirs.Add(dir);
        }

        foreach (var raw in requested)
        {
            var fullPath = Path.GetFullPath(raw);
            var captured = ReadAnalyzerFile(fullPath, batchMemo);
            if (captured == null)
            {
                primaryEntries.Add(new GeneratorSnapshotEntry
                {
                    RequestedPath = raw,
                    FullPath = fullPath,
                    ResolvedPath = fullPath,
                    AssemblyName = Path.GetFileNameWithoutExtension(fullPath),
                    ContentHash = "missing",
                    IsPrimary = true,
                    Exists = false,
                });
                continue;
            }

            if (entriesByFullPath.TryGetValue(captured.FullPath, out var already))
            {
                primaryEntries.Add(already);
                continue;
            }

            var entry = new GeneratorSnapshotEntry
            {
                RequestedPath = raw,
                FullPath = captured.FullPath,
                ResolvedPath = captured.ResolvedPath,
                AssemblyName = captured.AssemblyName,
                ContentHash = captured.ContentHash,
                IsPrimary = true,
                Exists = true,
                Bytes = captured.Bytes,
                ReferencedAssemblyNames = captured.ReferencedAssemblyNames,
            };
            primaryEntries.Add(entry);
            entriesByFullPath[entry.FullPath] = entry;
            pathBySimpleName.TryAdd(entry.AssemblyName, entry.FullPath);
            var stem = Path.GetFileNameWithoutExtension(entry.FullPath);
            if (!string.IsNullOrEmpty(stem))
                pathBySimpleName.TryAdd(stem, entry.FullPath);
            TrackDir(entry.FullPath);
            TrackDir(entry.ResolvedPath);
            queue.Enqueue(entry);
        }

        while (queue.Count > 0)
        {
            var current = queue.Dequeue();
            foreach (var refName in current.ReferencedAssemblyNames)
            {
                if (IsSharedDefaultAssembly(refName) || pathBySimpleName.ContainsKey(refName))
                    continue;

                var candidate = ResolveDependencyCandidate(refName, current, primaryDirs);
                if (candidate == null)
                    continue;

                var capturedDep = ReadAnalyzerFile(candidate, batchMemo);
                if (capturedDep == null)
                    continue;

                if (entriesByFullPath.ContainsKey(capturedDep.FullPath))
                {
                    pathBySimpleName.TryAdd(refName, capturedDep.FullPath);
                    continue;
                }

                var depEntry = new GeneratorSnapshotEntry
                {
                    RequestedPath = capturedDep.FullPath,
                    FullPath = capturedDep.FullPath,
                    ResolvedPath = capturedDep.ResolvedPath,
                    AssemblyName = capturedDep.AssemblyName,
                    ContentHash = capturedDep.ContentHash,
                    IsPrimary = false,
                    Exists = true,
                    Bytes = capturedDep.Bytes,
                    ReferencedAssemblyNames = capturedDep.ReferencedAssemblyNames,
                };
                entriesByFullPath[depEntry.FullPath] = depEntry;
                pathBySimpleName.TryAdd(refName, depEntry.FullPath);
                pathBySimpleName.TryAdd(depEntry.AssemblyName, depEntry.FullPath);
                var stem = Path.GetFileNameWithoutExtension(depEntry.FullPath);
                if (!string.IsNullOrEmpty(stem))
                    pathBySimpleName.TryAdd(stem, depEntry.FullPath);
                queue.Enqueue(depEntry);
            }
        }

        return GeneratorSnapshot.Build(primaryEntries, entriesByFullPath.Values);
    }

    static string? ResolveDependencyCandidate(
        string refName,
        GeneratorSnapshotEntry referrer,
        List<string> primaryDirs)
    {
        var dllName = refName + ".dll";
        var referrerDir = Path.GetDirectoryName(referrer.FullPath);
        if (!string.IsNullOrEmpty(referrerDir))
        {
            var sibling = Path.Combine(referrerDir, dllName);
            if (File.Exists(sibling))
                return Path.GetFullPath(sibling);
        }
        var resolvedDir = Path.GetDirectoryName(referrer.ResolvedPath);
        if (!string.IsNullOrEmpty(resolvedDir) && !string.Equals(resolvedDir, referrerDir, StringComparison.Ordinal))
        {
            var sibling = Path.Combine(resolvedDir, dllName);
            if (File.Exists(sibling))
                return Path.GetFullPath(sibling);
        }
        foreach (var dir in primaryDirs)
        {
            if (string.Equals(dir, referrerDir, StringComparison.Ordinal)
                || string.Equals(dir, resolvedDir, StringComparison.Ordinal))
                continue;
            var candidate = Path.Combine(dir, dllName);
            if (File.Exists(candidate))
                return Path.GetFullPath(candidate);
        }
        return null;
    }

    static CapturedAnalyzerFile? ReadAnalyzerFile(
        string fullPath,
        ConcurrentDictionary<string, CapturedAnalyzerFile?>? batchMemo)
    {
        if (batchMemo != null)
            return batchMemo.GetOrAdd(fullPath, static p => ReadAnalyzerFileUncached(p));
        return ReadAnalyzerFileUncached(fullPath);
    }

    static CapturedAnalyzerFile? ReadAnalyzerFileUncached(string fullPath)
    {
        var (resolved, _, _, exists) = FileHashCache.StatTarget(fullPath);
        if (!exists)
            return null;
        byte[] bytes;
        try
        {
            bytes = File.ReadAllBytes(resolved);
        }
        catch (Exception e) when (e is FileNotFoundException || e is DirectoryNotFoundException)
        {
            return null;
        }
        var contentHash = Convert.ToHexStringLower(SHA256.HashData(bytes));
        var (assemblyName, references) = InspectPeMetadata(bytes, fullPath);
        return new CapturedAnalyzerFile
        {
            FullPath = fullPath,
            ResolvedPath = resolved,
            AssemblyName = assemblyName,
            ContentHash = contentHash,
            Bytes = bytes,
            ReferencedAssemblyNames = references,
        };
    }

    static (string AssemblyName, ImmutableArray<string> References) InspectPeMetadata(byte[] bytes, string fullPath)
    {
        var fallbackName = Path.GetFileNameWithoutExtension(fullPath);
        try
        {
            using var peReader = new PEReader(ImmutableArray.Create(bytes));
            if (!peReader.HasMetadata)
                return (fallbackName, ImmutableArray<string>.Empty);
            var reader = peReader.GetMetadataReader();
            string assemblyName = fallbackName;
            if (reader.IsAssembly)
            {
                var defName = reader.GetString(reader.GetAssemblyDefinition().Name);
                if (!string.IsNullOrEmpty(defName))
                    assemblyName = defName;
            }
            var refs = ImmutableArray.CreateBuilder<string>();
            HashSet<string>? seen = null;
            foreach (var handle in reader.AssemblyReferences)
            {
                var refName = reader.GetString(reader.GetAssemblyReference(handle).Name);
                if (string.IsNullOrEmpty(refName) || IsSharedDefaultAssembly(refName))
                    continue;
                seen ??= new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                if (seen.Add(refName))
                    refs.Add(refName);
            }
            return (assemblyName, refs.ToImmutable());
        }
        catch (BadImageFormatException)
        {
            return (fallbackName, ImmutableArray<string>.Empty);
        }
    }

    /// <summary>Acquires a lease on the isolated collectible context for <paramref name="snapshot"/>,
    /// superseding and unloading any previously cached context that loaded any overlapping file path
    /// with a different content hash.</summary>
    internal static GeneratorLease Acquire(GeneratorSnapshot snapshot)
    {
        List<GeneratorLoadContext>? toUnload = null;
        CachedGeneratorContext? existing;

        lock (s_CacheLock)
        {
            toUnload = EvictSupersededLocked(snapshot);
            if (s_BySnapshotHash.TryGetValue(snapshot.SnapshotHash, out existing))
            {
                existing.ActiveUsers++;
                ReleaseUnloads(toUnload);
                return new GeneratorLease(existing, snapshot);
            }
        }
        ReleaseUnloads(toUnload);

        // Load under s_EntryLock because Unity's source generators inspect Assembly.GetEntryAssembly()
        // once inside their static constructors, which is process-global state.
        lock (s_EntryLock)
        {
            lock (s_CacheLock)
            {
                toUnload = EvictSupersededLocked(snapshot);
                if (s_BySnapshotHash.TryGetValue(snapshot.SnapshotHash, out existing))
                {
                    existing.ActiveUsers++;
                    ReleaseUnloads(toUnload);
                    return new GeneratorLease(existing, snapshot);
                }
            }
            ReleaseUnloads(toUnload);

            var context = new GeneratorLoadContext(snapshot);
            ImmutableArray<ISourceGenerator> generators;
            try
            {
                generators = LoadGeneratorsIntoContext(snapshot, context);
            }
            catch
            {
                context.BeginUnload();
                throw;
            }

            var pathHashes = ImmutableDictionary.CreateBuilder<string, string>(StringComparer.Ordinal);
            foreach (var entry in snapshot.Entries)
            {
                if (entry.Exists)
                    pathHashes[entry.FullPath] = entry.ContentHash;
            }

            var created = new CachedGeneratorContext
            {
                SnapshotHash = snapshot.SnapshotHash,
                PathHashes = pathHashes.ToImmutable(),
                Context = context,
                Generators = generators,
                ActiveUsers = 1,
            };

            lock (s_CacheLock)
            {
                toUnload = EvictSupersededLocked(snapshot);
                if (s_BySnapshotHash.TryGetValue(snapshot.SnapshotHash, out existing))
                {
                    existing.ActiveUsers++;
                    toUnload ??= new List<GeneratorLoadContext>();
                    toUnload.Add(context);
                    ReleaseUnloads(toUnload);
                    return new GeneratorLease(existing, snapshot);
                }
                s_BySnapshotHash[snapshot.SnapshotHash] = created;
                Interlocked.Increment(ref s_TotalContextLoads);
            }
            ReleaseUnloads(toUnload);
            return new GeneratorLease(created, snapshot);
        }
    }

    static List<GeneratorLoadContext>? EvictSupersededLocked(GeneratorSnapshot snapshot)
    {
        if (s_BySnapshotHash.Count == 0)
            return null;

        List<string>? supersededKeys = null;
        foreach (var (cachedHash, cached) in s_BySnapshotHash)
        {
            if (string.Equals(cachedHash, snapshot.SnapshotHash, StringComparison.Ordinal))
                continue;
            bool overlapsWithDifferentHash = false;
            foreach (var entry in snapshot.Entries)
            {
                if (!entry.Exists) continue;
                if (cached.PathHashes.TryGetValue(entry.FullPath, out var oldHash)
                    && !string.Equals(oldHash, entry.ContentHash, StringComparison.Ordinal))
                {
                    overlapsWithDifferentHash = true;
                    break;
                }
            }
            if (overlapsWithDifferentHash)
            {
                supersededKeys ??= new List<string>();
                supersededKeys.Add(cachedHash);
            }
        }

        if (supersededKeys == null)
            return null;

        var toUnload = new List<GeneratorLoadContext>(supersededKeys.Count);
        foreach (var key in supersededKeys)
        {
            if (s_BySnapshotHash.Remove(key, out var entry))
            {
                entry.PendingUnload = true;
                s_SupersededContexts.Add(new WeakReference(entry.Context, trackResurrection: true));
                if (entry.ActiveUsers == 0)
                    toUnload.Add(entry.Context);
            }
        }
        return toUnload;
    }

    static void ReleaseUnloads(List<GeneratorLoadContext>? contexts)
    {
        if (contexts == null) return;
        foreach (var ctx in contexts)
            ctx.BeginUnload();
    }

    /// <summary>
    /// Unity's generators run only when <c>Assembly.GetEntryAssembly()</c> is set (they stay off
    /// inside IDEs), and read it once, in their static initializers. A natively hosted runtime has
    /// no entry assembly, and game code expects none (as in the Editor), so one is set only while
    /// the generators' types initialize.
    /// </summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    static ImmutableArray<ISourceGenerator> LoadGeneratorsIntoContext(
        GeneratorSnapshot snapshot,
        GeneratorLoadContext context)
    {
        var previous = Assembly.GetEntryAssembly();
        Assembly.SetEntryAssembly(typeof(SourceGenerators).Assembly);
        try
        {
            var loader = new SnapshotAnalyzerLoader(context);
            var all = ImmutableArray.CreateBuilder<ISourceGenerator>();
            using (context.EnterContextualReflection())
            {
                foreach (var entry in snapshot.PrimaryEntries)
                {
                    if (!entry.Exists) continue;
                    var generators = new AnalyzerFileReference(entry.FullPath, loader)
                        .GetGenerators(LanguageNames.CSharp)
                        .ToImmutableArray();
                    foreach (var generator in generators)
                    {
                        var type = generator.GetGeneratorType();
                        for (var t = type; t != null && t != typeof(object); t = t.BaseType)
                            RuntimeHelpers.RunClassConstructor(t.TypeHandle);
                    }
                    all.AddRange(generators);
                }
            }
            return all.ToImmutable();
        }
        finally
        {
            Assembly.SetEntryAssembly(previous);
        }
    }

    internal static AdditionalText AdditionalFile(string assemblyName, string projectPath) =>
        new InMemoryAdditionalText(assemblyName + ".UnityAdditionalFile.txt", projectPath);

    /// <summary>A driver for one assembly: reused across compiles, it reruns only what changed.</summary>
    internal static GeneratorDriver Driver(
        GeneratorLease lease,
        string assemblyName,
        string projectPath,
        IReadOnlyList<string> additionalFiles,
        CSharpParseOptions options)
    {
        var texts = new List<AdditionalText>(1 + additionalFiles.Count) { AdditionalFile(assemblyName, projectPath) };
        foreach (var file in additionalFiles)
            texts.Add(new FileAdditionalText(file));
        return CSharpGeneratorDriver.Create(lease.Generators, additionalTexts: texts, parseOptions: options);
    }

    /// <summary>What decides whether a warm driver still sees the current additional files: each
    /// file's path and content identity (so same-mtime, same-size edits still invalidate).</summary>
    internal static string AdditionalFilesKey(IReadOnlyList<string> additionalFiles, FileHashCache? hashCache = null)
    {
        if (additionalFiles.Count == 0) return "";
        var builder = new StringBuilder();
        foreach (var file in additionalFiles)
        {
            builder.Append('\n');
            if (hashCache != null)
            {
                builder.Append(hashCache.GetFileIdentity(file));
            }
            else if (File.Exists(file))
            {
                var hash = Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(file)));
                builder.Append(file).Append('=').Append(hash);
            }
            else
            {
                builder.Append(file).Append(":missing");
            }
        }
        return builder.ToString();
    }

    /// <summary>The compilation with the generators' sources added.</summary>
    [MethodImpl(MethodImplOptions.NoInlining)]
    internal static CSharpCompilation Run(
        GeneratorLease lease,
        ref GeneratorDriver driver,
        CSharpCompilation compilation,
        List<Diagnostic> diagnostics)
    {
        using (lease.EnterContextualReflection())
        {
            driver = driver.RunGeneratorsAndUpdateCompilation(compilation, out var updated, out var generatorDiagnostics, CancellationToken.None);
            diagnostics.AddRange(generatorDiagnostics);
            return (CSharpCompilation)updated;
        }
    }

    internal sealed class GeneratorLease : IDisposable
    {
        CachedGeneratorContext? _entry;

        internal GeneratorLease(CachedGeneratorContext entry, GeneratorSnapshot snapshot)
        {
            _entry = entry;
            Snapshot = snapshot;
        }

        internal GeneratorSnapshot Snapshot { get; }
        internal string SnapshotHash => Snapshot.SnapshotHash;
        internal ImmutableArray<ISourceGenerator> Generators =>
            (_entry ?? throw new ObjectDisposedException(nameof(GeneratorLease))).Generators;

        internal AssemblyLoadContext.ContextualReflectionScope EnterContextualReflection() =>
            (_entry ?? throw new ObjectDisposedException(nameof(GeneratorLease))).Context.EnterContextualReflection();

        public void Dispose()
        {
            var entry = Interlocked.Exchange(ref _entry, null);
            if (entry == null) return;
            GeneratorLoadContext? toUnload = null;
            lock (s_CacheLock)
            {
                entry.ActiveUsers--;
                if (entry.ActiveUsers == 0 && entry.PendingUnload)
                    toUnload = entry.Context;
            }
            toUnload?.BeginUnload();
        }
    }

    internal sealed class CachedGeneratorContext
    {
        public required string SnapshotHash { get; init; }
        public required ImmutableDictionary<string, string> PathHashes { get; init; }
        public required GeneratorLoadContext Context { get; init; }
        public required ImmutableArray<ISourceGenerator> Generators { get; init; }
        public int ActiveUsers;
        public bool PendingUnload;
    }

    sealed class InMemoryAdditionalText : AdditionalText
    {
        readonly SourceText m_Text;

        internal InMemoryAdditionalText(string path, string text)
        {
            Path = path;
            m_Text = SourceText.From(text, Encoding.UTF8);
        }

        public override string Path { get; }

        public override SourceText GetText(CancellationToken cancellationToken = default) => m_Text;
    }

    /// <summary>A project file given as an additional file, read as csc reads one
    /// (<c>/additionalfile</c>): its encoding detected from a byte order mark, UTF-8 otherwise.</summary>
    sealed class FileAdditionalText : AdditionalText
    {
        SourceText? m_Text;

        internal FileAdditionalText(string path) => Path = path;

        public override string Path { get; }

        public override SourceText? GetText(CancellationToken cancellationToken = default)
        {
            if (m_Text != null) return m_Text;
            try
            {
                using var stream = File.OpenRead(Path);
                return m_Text = SourceText.From(stream, Encoding.UTF8);
            }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
        }
    }

    sealed class SnapshotAnalyzerLoader : IAnalyzerAssemblyLoader
    {
        readonly GeneratorLoadContext _context;

        internal SnapshotAnalyzerLoader(GeneratorLoadContext context) => _context = context;

        public void AddDependencyLocation(string fullPath) { }

        public Assembly LoadFromPath(string fullPath) => _context.LoadSnapshotAssembly(fullPath);
    }

    /// <summary>Collectible load context for a single <see cref="GeneratorSnapshot"/>: loads
    /// generator DLLs and their non-system dependencies from the snapshot's in-memory bytes while
    /// delegating Roslyn and BCL assemblies to <see cref="AssemblyLoadContext.Default"/>.</summary>
    internal sealed class GeneratorLoadContext : AssemblyLoadContext
    {
        static int s_NextId;
        readonly Dictionary<string, byte[]> _bytesByFullPath = new(StringComparer.Ordinal);
        readonly Dictionary<string, string> _fullPathBySimpleName = new(StringComparer.OrdinalIgnoreCase);
        readonly Dictionary<string, Assembly> _loadedByFullPath = new(StringComparer.Ordinal);
        readonly object _loadLock = new();
        volatile bool _unloading;

        internal GeneratorLoadContext(GeneratorSnapshot snapshot)
            : base($"SourceGenerator context {Interlocked.Increment(ref s_NextId)}", isCollectible: true)
        {
            foreach (var entry in snapshot.Entries)
            {
                if (!entry.Exists || entry.Bytes == null)
                    continue;
                _bytesByFullPath[entry.FullPath] = entry.Bytes;
                _fullPathBySimpleName.TryAdd(entry.AssemblyName, entry.FullPath);
                var stem = Path.GetFileNameWithoutExtension(entry.FullPath);
                if (!string.IsNullOrEmpty(stem))
                    _fullPathBySimpleName.TryAdd(stem, entry.FullPath);
            }
        }

        internal Assembly LoadSnapshotAssembly(string fullPath)
        {
            var normalized = Path.GetFullPath(fullPath);
            lock (_loadLock)
            {
                if (_unloading)
                    throw new ObjectDisposedException(Name);
                if (_loadedByFullPath.TryGetValue(normalized, out var existing))
                    return existing;
                if (!_bytesByFullPath.TryGetValue(normalized, out var bytes))
                    throw new FileNotFoundException($"Generator assembly not present in snapshot: {normalized}", normalized);
                using var stream = new MemoryStream(bytes, writable: false);
                var loaded = LoadFromStream(stream);
                _loadedByFullPath[normalized] = loaded;
                _bytesByFullPath.Remove(normalized);
                return loaded;
            }
        }

        protected override Assembly? Load(AssemblyName assemblyName)
        {
            var name = assemblyName.Name;
            if (_unloading || string.IsNullOrEmpty(name))
                return null;
            if (IsSharedDefaultAssembly(name))
                return null;
            lock (_loadLock)
            {
                if (_unloading)
                    return null;
                if (_fullPathBySimpleName.TryGetValue(name, out var fullPath))
                    return LoadSnapshotAssembly(fullPath);
                return null;
            }
        }

        internal void BeginUnload()
        {
            lock (_loadLock)
            {
                if (_unloading)
                    return;
                _unloading = true;
                _loadedByFullPath.Clear();
                _bytesByFullPath.Clear();
                _fullPathBySimpleName.Clear();
            }
            Unload();
        }
    }
}
