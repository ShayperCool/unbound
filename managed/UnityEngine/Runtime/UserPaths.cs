using System;
using System.IO;

namespace Unbound.Runtime
{
    /// <summary>Shared user-home and global cache-root lookup matching <c>crates/unbound-project</c>.</summary>
    internal static class UserPaths
    {
        internal static string HomeDirectory() =>
            Environment.GetEnvironmentVariable("HOME") is { Length: > 0 } home
                ? home
                : Environment.GetEnvironmentVariable("USERPROFILE") is { Length: > 0 } profile
                    ? profile
                    : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);

        internal static string GlobalCacheRoot()
        {
            var explicitCache = Environment.GetEnvironmentVariable("UNBOUND_CACHE");
            if (!string.IsNullOrEmpty(explicitCache)) return explicitCache;
            var cacheDir = Environment.GetEnvironmentVariable("UNBOUND_CACHE_DIR");
            if (!string.IsNullOrEmpty(cacheDir)) return cacheDir;
            var xdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
            if (!string.IsNullOrEmpty(xdg)) return Path.Combine(xdg, "unbound");
            if (OperatingSystem.IsWindows())
            {
                var local = Environment.GetEnvironmentVariable("LOCALAPPDATA");
                if (!string.IsNullOrEmpty(local)) return Path.Combine(local, "unbound");
            }
            return Path.Combine(HomeDirectory(), ".cache", "unbound");
        }
    }
}
