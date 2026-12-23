using System;
using System.Runtime.CompilerServices;
using System.Threading;

namespace Unbound.Runtime
{
    /// <summary>
    /// Opt-in deterministic virtual wall clock synchronized with Unbound's unscaled frame clock
    /// (<see cref="UnityEngine.Time.BeginFrame"/> / <see cref="UnityEngine.Time.HostFrameOutsidePlay"/>).
    ///
    /// Disabled by default: when <see cref="Enabled"/> is <c>false</c>, every getter delegates
    /// directly to CoreCLR's real <see cref="DateTime"/> / <see cref="DateTimeOffset"/> with zero
    /// allocations and zero behavioral change. Explicitly does not affect
    /// <see cref="System.Diagnostics.Stopwatch"/>, which always measures real elapsed time.
    /// </summary>
    public static class VirtualWallClock
    {
        static readonly object s_WriteLock = new object();
        static volatile bool s_Enabled;
        // Explicit UTC anchor ticks configured via CLI/MCP; -1 means anchor dynamically to real
        // DateTime.UtcNow whenever virtual wall clock activates or resets for Play mode.
        static long s_ConfiguredStartUtcTicks = -1L;
        static long s_AnchorUtcTicks;
        static double s_ElapsedSeconds;
        static long s_CurrentUtcTicks;

        /// <summary>True when opt-in virtual wall clock emulation is active.</summary>
        public static bool Enabled => s_Enabled;

        /// <summary>Configured explicit UTC start ticks, or <c>-1</c> when anchored dynamically.</summary>
        internal static long ConfiguredStartUtcTicks => Volatile.Read(ref s_ConfiguredStartUtcTicks);

        /// <summary>Current UTC ticks (virtual when <see cref="Enabled"/>, else real UTC now).</summary>
        internal static long CurrentUtcTicks =>
            s_Enabled ? Volatile.Read(ref s_CurrentUtcTicks) : DateTime.UtcNow.Ticks;

        /// <summary>Virtual or real <see cref="DateTime.UtcNow"/> (<see cref="DateTimeKind.Utc"/>).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static DateTime get_UtcNow() =>
            s_Enabled ? new DateTime(Volatile.Read(ref s_CurrentUtcTicks), DateTimeKind.Utc) : DateTime.UtcNow;

        /// <summary>Virtual or real <see cref="DateTime.Now"/> (<see cref="DateTimeKind.Local"/>).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static DateTime get_Now() =>
            s_Enabled ? CurrentLocalDateTime() : DateTime.Now;

        /// <summary>Virtual or real <see cref="DateTime.Today"/> (<see cref="DateTimeKind.Local"/> midnight).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static DateTime get_Today() =>
            s_Enabled ? CurrentLocalDateTime().Date : DateTime.Today;

        /// <summary>Virtual or real <see cref="DateTimeOffset.UtcNow"/> (UTC offset 0).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static DateTimeOffset get_DateTimeOffsetUtcNow() =>
            s_Enabled ? new DateTimeOffset(Volatile.Read(ref s_CurrentUtcTicks), TimeSpan.Zero) : DateTimeOffset.UtcNow;

        /// <summary>Virtual or real <see cref="DateTimeOffset.Now"/> (local timezone offset).</summary>
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        public static DateTimeOffset get_DateTimeOffsetNow() =>
            s_Enabled ? CurrentLocalDateTimeOffset() : DateTimeOffset.Now;

        /// <summary>
        /// Configures opt-in virtual wall clock state.
        /// When <paramref name="hasStartUtcTicks"/> is <c>true</c>, <paramref name="startUtcTicks"/>
        /// updates the configured start anchor (pass <c>-1</c> to clear an explicit anchor back to
        /// real UTC now). When enabling from a disabled state, changing the explicit start anchor, or
        /// passing <paramref name="resetClock"/> = <c>true</c>, the clock re-anchors with 0 elapsed.
        /// </summary>
        internal static void Configure(bool enabled, bool hasStartUtcTicks = false, long startUtcTicks = -1L, bool resetClock = false)
        {
            lock (s_WriteLock)
            {
                bool wasEnabled = s_Enabled;
                if (hasStartUtcTicks)
                {
                    long sanitized = startUtcTicks < 0L ? -1L : ClampTicks(startUtcTicks);
                    Volatile.Write(ref s_ConfiguredStartUtcTicks, sanitized);
                }
                if (enabled && (!wasEnabled || resetClock || hasStartUtcTicks))
                {
                    ReanchorLocked();
                }
                s_Enabled = enabled;
            }
        }

        /// <summary>Advances the virtual wall clock by <paramref name="deltaSeconds"/> of unscaled
        /// virtual frame time. Strictly monotonic; non-positive, NaN, and infinite deltas are ignored.</summary>
        internal static void Advance(double deltaSeconds)
        {
            if (!s_Enabled) return;
            if (!(deltaSeconds > 0.0) || double.IsInfinity(deltaSeconds)) return;
            lock (s_WriteLock)
            {
                if (!s_Enabled) return;
                s_ElapsedSeconds += deltaSeconds;
                double rawTicks = s_ElapsedSeconds * TimeSpan.TicksPerSecond;
                long anchor = s_AnchorUtcTicks;
                long maxDelta = DateTime.MaxValue.Ticks - anchor;
                long nextTicks;
                if (double.IsNaN(rawTicks) || double.IsInfinity(rawTicks) || rawTicks >= maxDelta)
                    nextTicks = DateTime.MaxValue.Ticks;
                else
                    nextTicks = anchor + (long)Math.Round(rawTicks, MidpointRounding.AwayFromZero);

                long prev = Volatile.Read(ref s_CurrentUtcTicks);
                if (nextTicks > prev)
                    Volatile.Write(ref s_CurrentUtcTicks, nextTicks);
            }
        }

        /// <summary>Re-anchors the virtual wall clock cleanly when Play mode starts.</summary>
        internal static void ResetForPlayMode()
        {
            if (!s_Enabled) return;
            lock (s_WriteLock)
            {
                if (!s_Enabled) return;
                ReanchorLocked();
            }
        }

        /// <summary>Re-anchors the virtual wall clock cleanly when Play mode stops.</summary>
        internal static void ResetOnExitPlayMode()
        {
            if (!s_Enabled) return;
            lock (s_WriteLock)
            {
                if (!s_Enabled) return;
                ReanchorLocked();
            }
        }

        static void ReanchorLocked()
        {
            long configured = Volatile.Read(ref s_ConfiguredStartUtcTicks);
            long anchor = configured >= 0L ? ClampTicks(configured) : DateTime.UtcNow.Ticks;
            s_AnchorUtcTicks = anchor;
            s_ElapsedSeconds = 0.0;
            Volatile.Write(ref s_CurrentUtcTicks, anchor);
        }

        static long ClampTicks(long ticks)
        {
            if (ticks < 0L) return 0L;
            if (ticks > DateTime.MaxValue.Ticks) return DateTime.MaxValue.Ticks;
            return ticks;
        }

        static DateTime CurrentLocalDateTime()
        {
            long utcTicks = Volatile.Read(ref s_CurrentUtcTicks);
            return new DateTime(utcTicks, DateTimeKind.Utc).ToLocalTime();
        }

        static DateTimeOffset CurrentLocalDateTimeOffset()
        {
            long utcTicks = Volatile.Read(ref s_CurrentUtcTicks);
            var utc = new DateTime(utcTicks, DateTimeKind.Utc);
            TimeSpan offset = TimeZoneInfo.Local.GetUtcOffset(utc);
            long localTicks = utcTicks + offset.Ticks;
            if ((ulong)localTicks > (ulong)DateTime.MaxValue.Ticks)
            {
                localTicks = localTicks < 0L ? 0L : DateTime.MaxValue.Ticks;
                offset = TimeSpan.Zero;
            }
            return new DateTimeOffset(localTicks, offset);
        }
    }
}
