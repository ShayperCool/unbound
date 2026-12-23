using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using Microsoft.CodeAnalysis;
using Mono.Cecil;
using Unbound.Host;
using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class VirtualWallClockTests
    {
        static byte[] Compile(string source, string assemblyName = "VirtualWallClockProbe") =>
            WideFloatsTests.Emit(WideFloatsTests.Compilation(source, OptimizationLevel.Release, assemblyName)).Image;

        static void WithSavedTimeState(Action body)
        {
            var saved = new Dictionary<FieldInfo, object>();
            foreach (var field in typeof(Time).GetFields(BindingFlags.Static | BindingFlags.NonPublic))
                if (!field.IsInitOnly && !field.IsLiteral && field.FieldType.IsPrimitive)
                    saved[field] = field.GetValue(null);
            bool prevInteractive = EditorSession.InteractiveEditMode;
            try
            {
                body();
            }
            finally
            {
                foreach (var pair in saved) pair.Key.SetValue(null, pair.Value);
                EditorSession.InteractiveEditMode = prevInteractive;
                VirtualWallClock.Configure(false, hasStartUtcTicks: true, startUtcTicks: -1L, resetClock: true);
            }
        }

        [Fact]
        public void DisabledByDefaultPassesThroughRealWallClockAndLeavesStopwatchUntouched()
        {
            VirtualWallClock.Configure(false, hasStartUtcTicks: true, startUtcTicks: -1L, resetClock: true);
            try
            {
                Assert.False(VirtualWallClock.Enabled);
                var realBefore = DateTime.UtcNow;
                var vwcUtc = VirtualWallClock.get_UtcNow();
                var realAfter = DateTime.UtcNow;
                Assert.InRange(vwcUtc.Ticks, realBefore.Ticks - TimeSpan.TicksPerSecond, realAfter.Ticks + TimeSpan.TicksPerSecond);
                Assert.Equal(DateTimeKind.Utc, vwcUtc.Kind);

                var vwcNow = VirtualWallClock.get_Now();
                var vwcToday = VirtualWallClock.get_Today();
                var realAfterLocal = DateTime.Now;
                Assert.Equal(DateTimeKind.Local, vwcNow.Kind);
                Assert.True(
                    vwcToday == realBefore.ToLocalTime().Date || vwcToday == realAfterLocal.Date,
                    $"Expected disabled Today ({vwcToday:O}) to match host local date");

                var dtoUtc = VirtualWallClock.get_DateTimeOffsetUtcNow();
                Assert.Equal(TimeSpan.Zero, dtoUtc.Offset);
                var dtoNow = VirtualWallClock.get_DateTimeOffsetNow();
                Assert.Equal(TimeZoneInfo.Local.GetUtcOffset(dtoNow.UtcDateTime), dtoNow.Offset);
            }
            finally
            {
                VirtualWallClock.Configure(false, hasStartUtcTicks: true, startUtcTicks: -1L, resetClock: true);
            }
        }

        [Fact]
        public void AdvancesDeterministicallyWithMidnightRolloverAndTimeScaleZeroIndependence()
        {
            WithSavedTimeState(() =>
            {
                // Pick a UTC anchor exactly 5 seconds before the host local timezone's midnight on
                // 2026-06-15 so local DateTime.Today rollover works identically in every timezone.
                var localMidnight = new DateTime(2026, 6, 15, 0, 0, 0, DateTimeKind.Unspecified);
                TimeSpan localOffset = TimeZoneInfo.Local.GetUtcOffset(localMidnight);
                var anchorUtc = new DateTime(localMidnight.Ticks - localOffset.Ticks - 5 * TimeSpan.TicksPerSecond, DateTimeKind.Utc);

                Time.captureDeltaTime = 0f;
                Time.timeScale = 1f;
                VirtualWallClock.Configure(true, hasStartUtcTicks: true, startUtcTicks: anchorUtc.Ticks, resetClock: true);
                Time.ResetForPlayMode();
                Assert.Equal(0, Time.frameCount);

                var sw = Stopwatch.StartNew();
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());
                Assert.Equal(DateTimeKind.Utc, VirtualWallClock.get_UtcNow().Kind);
                Assert.Equal(DateTimeKind.Local, VirtualWallClock.get_Now().Kind);
                Assert.Equal(new DateTime(2026, 6, 14, 0, 0, 0, DateTimeKind.Local), VirtualWallClock.get_Today());
                Assert.Equal(new DateTimeOffset(anchorUtc, TimeSpan.Zero), VirtualWallClock.get_DateTimeOffsetUtcNow());

                // Frame 0 stays at +0.0s (matches Time.unscaledTime == 0).
                const double step = 1.0 / 60.0;
                Time.BeginFrame(realDelta: 0.001, fixedStep: step);
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());

                // Freeze Time.timeScale = 0 for 300 frames (5.0s) and verify VirtualWallClock still
                // advances strictly monotonically on unscaled virtual frame time.
                Time.timeScale = 0f;
                long prevTicks = VirtualWallClock.get_UtcNow().Ticks;
                for (int i = 0; i < 300; i++)
                {
                    Time.BeginFrame(realDelta: 0.0001, fixedStep: step);
                    long nowTicks = VirtualWallClock.get_UtcNow().Ticks;
                    Assert.True(nowTicks > prevTicks, $"Expected strictly monotonic ticks at frame {i + 1}");
                    prevTicks = nowTicks;
                }
                Assert.Equal(0f, Time.time);
                Assert.Equal(anchorUtc.AddSeconds(5.0), VirtualWallClock.get_UtcNow());
                // Exactly at local midnight -> Today rolled to 2026-06-15.
                Assert.Equal(new DateTime(2026, 6, 15, 0, 0, 0, DateTimeKind.Local), VirtualWallClock.get_Today());

                // Advance another 300 frames (total 600 frames = +10.0s) with normal timeScale = 1.
                Time.timeScale = 1f;
                for (int i = 0; i < 300; i++)
                    Time.BeginFrame(realDelta: 0.0001, fixedStep: step);

                var expectedUtc = anchorUtc.AddSeconds(10.0);
                Assert.Equal(expectedUtc, VirtualWallClock.get_UtcNow());
                Assert.Equal(new DateTimeOffset(expectedUtc, TimeSpan.Zero), VirtualWallClock.get_DateTimeOffsetUtcNow());

                var localNow = VirtualWallClock.get_Now();
                var localDtoNow = VirtualWallClock.get_DateTimeOffsetNow();
                Assert.Equal(expectedUtc.ToLocalTime(), localNow);
                Assert.Equal(expectedUtc, localDtoNow.UtcDateTime);
                Assert.Equal(TimeZoneInfo.Local.GetUtcOffset(expectedUtc), localDtoNow.Offset);
                Assert.Equal(new DateTime(2026, 6, 15, 0, 0, 0, DateTimeKind.Local), VirtualWallClock.get_Today());

                // Stopwatch must measure real elapsed time (< 2s), NOT 10.0s of virtual time.
                Assert.True(sw.Elapsed.TotalSeconds < 2.0, $"Stopwatch must stay on real time, got {sw.Elapsed.TotalSeconds:F3}s");

                // HostFrameOutsidePlay must NOT drift the virtual clock while in InteractiveEditMode
                // (e.g., idle PausedFrame spins between MCP play_step calls), but DOES advance outside
                // interactive edit mode.
                long ticksBeforeIdle = VirtualWallClock.get_UtcNow().Ticks;
                EditorSession.InteractiveEditMode = true;
                Time.HostFrameOutsidePlay(step);
                Time.HostFrameOutsidePlay(step);
                Assert.Equal(ticksBeforeIdle, VirtualWallClock.get_UtcNow().Ticks);

                EditorSession.InteractiveEditMode = false;
                Time.HostFrameOutsidePlay(step);
                Assert.True(VirtualWallClock.get_UtcNow().Ticks > ticksBeforeIdle);

                // ResetForPlayMode & ResetOnExitPlayMode re-anchor cleanly.
                VirtualWallClock.ResetOnExitPlayMode();
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());

                // Non-positive, NaN, and Infinite deltas are ignored.
                VirtualWallClock.Advance(0.0);
                VirtualWallClock.Advance(-5.0);
                VirtualWallClock.Advance(double.NaN);
                VirtualWallClock.Advance(double.PositiveInfinity);
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());

                // Boundary clamping: DateTime.MinValue and DateTime.MaxValue never throw or overflow.
                VirtualWallClock.Configure(true, hasStartUtcTicks: true, startUtcTicks: 0L, resetClock: true);
                Assert.Equal(DateTime.MinValue.Ticks, VirtualWallClock.get_UtcNow().Ticks);
                _ = VirtualWallClock.get_DateTimeOffsetNow();

                VirtualWallClock.Configure(true, hasStartUtcTicks: true, startUtcTicks: DateTime.MaxValue.Ticks - TimeSpan.TicksPerSecond, resetClock: true);
                VirtualWallClock.Advance(10.0);
                Assert.Equal(DateTime.MaxValue.Ticks, VirtualWallClock.get_UtcNow().Ticks);
                _ = VirtualWallClock.get_DateTimeOffsetNow();
            });
        }

        [Fact]
        public void ResetForPlayModeStartsFrameZeroAtAnchorEvenAfterPriorFramesRan()
        {
            WithSavedTimeState(() =>
            {
                const double step = 1.0 / 60.0;
                var anchorUtc = new DateTime(2026, 6, 14, 23, 59, 55, DateTimeKind.Utc);

                // Simulate a prior play session or Frames-collection test leaving Time.s_FrameCount > 0.
                Time.captureDeltaTime = 0f;
                Time.timeScale = 1f;
                VirtualWallClock.Configure(true, hasStartUtcTicks: true, startUtcTicks: anchorUtc.Ticks, resetClock: true);
                Time.s_FrameCount = 17;
                Time.BeginFrame(realDelta: 0.001, fixedStep: step);
                Assert.True(Time.frameCount > 0);
                Assert.True(VirtualWallClock.get_UtcNow() > anchorUtc);

                // Play mode entry via ResetForPlayMode resets both Time.s_FrameCount and VirtualWallClock.
                Time.ResetForPlayMode();
                Assert.Equal(0, Time.frameCount);
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());

                // Frame 0 stays at anchor (+0.0s); Frame 1 advances by one fixed step (+1/60s).
                Time.BeginFrame(realDelta: 0.001, fixedStep: step);
                Assert.Equal(1, Time.frameCount);
                Assert.Equal(anchorUtc, VirtualWallClock.get_UtcNow());

                Time.BeginFrame(realDelta: 0.001, fixedStep: step);
                Assert.Equal(2, Time.frameCount);
                long expectedStepTicks = (long)Math.Round(step * TimeSpan.TicksPerSecond, MidpointRounding.AwayFromZero);
                Assert.Equal(anchorUtc.AddTicks(expectedStepTicks), VirtualWallClock.get_UtcNow());
            });
        }

        [Fact]
        public void FrameworkShimsRedirectsDateTimeAndDateTimeOffsetButNeverStopwatchOrPlayerBuilds()
        {
            var image = Compile("""
                using System;
                using System.Diagnostics;

                public static class ClockProbe
                {
                    public static (DateTime Utc, DateTime Now, DateTime Today, DateTimeOffset DtoUtc, DateTimeOffset DtoNow, DateTime DelegateUtc, double SwMs) Sample()
                    {
                        var sw = Stopwatch.StartNew();
                        Func<DateTime> utcGetter = () => DateTime.UtcNow;
                        var utc = DateTime.UtcNow;
                        var now = DateTime.Now;
                        var today = DateTime.Today;
                        var dtoUtc = DateTimeOffset.UtcNow;
                        var dtoNow = DateTimeOffset.Now;
                        var delUtc = utcGetter();
                        sw.Stop();
                        return (utc, now, today, dtoUtc, dtoNow, delUtc, sw.Elapsed.TotalMilliseconds);
                    }
                }
                """);

            // Standalone player builds must NOT redirect DateTime/DateTimeOffset.
            var playerRedirected = FrameworkShims.RedirectForPlayer(image);
            Assert.Same(image, playerRedirected);

            // Runtime/Editor redirect rewrites all 5 DateTime/DateTimeOffset getters to VirtualWallClock
            // and leaves System.Diagnostics.Stopwatch untouched.
            var redirected = FrameworkShims.Redirect(image);
            Assert.NotSame(image, redirected);

            using (var ms = new MemoryStream(redirected))
            using (var module = ModuleDefinition.ReadModule(ms))
            {
                var probe = module.GetType("ClockProbe");
                var allRefs = probe.Methods
                    .Concat(probe.NestedTypes.SelectMany(t => t.Methods))
                    .Where(m => m.HasBody)
                    .SelectMany(m => m.Body.Instructions)
                    .Select(i => i.Operand as MethodReference)
                    .Where(r => r != null)
                    .ToList();

                var vwcRefs = allRefs
                    .Where(r => r.DeclaringType.FullName == typeof(VirtualWallClock).FullName)
                    .Select(r => r.Name)
                    .ToList();
                Assert.Contains(nameof(VirtualWallClock.get_UtcNow), vwcRefs);
                Assert.Contains(nameof(VirtualWallClock.get_Now), vwcRefs);
                Assert.Contains(nameof(VirtualWallClock.get_Today), vwcRefs);
                Assert.Contains(nameof(VirtualWallClock.get_DateTimeOffsetUtcNow), vwcRefs);
                Assert.Contains(nameof(VirtualWallClock.get_DateTimeOffsetNow), vwcRefs);

                // Stopwatch must NOT be redirected to VirtualWallClock.
                Assert.DoesNotContain(allRefs, r =>
                    r.DeclaringType.FullName == typeof(VirtualWallClock).FullName &&
                    r.Name.Contains("Stopwatch", StringComparison.OrdinalIgnoreCase));
                Assert.Contains(allRefs, r =>
                    r.DeclaringType.FullName == typeof(Stopwatch).FullName && r.Name == nameof(Stopwatch.StartNew));
            }

            try
            {
                CollectibleContexts.Use(nameof(FrameworkShimsRedirectsDateTimeAndDateTimeOffsetButNeverStopwatchOrPlayerBuilds), context =>
                {
                    var asm = context.LoadFromStream(new MemoryStream(redirected));
                    var sampleMethod = asm.GetType("ClockProbe").GetMethod("Sample");

                    // Control 1: Disabled -> returns real host UTC time.
                    VirtualWallClock.Configure(false, hasStartUtcTicks: true, startUtcTicks: -1L, resetClock: true);
                    var realBefore = DateTime.UtcNow;
                    var disabled = ((DateTime Utc, DateTime Now, DateTime Today, DateTimeOffset DtoUtc, DateTimeOffset DtoNow, DateTime DelegateUtc, double SwMs))
                        sampleMethod.Invoke(null, null);
                    var realAfter = DateTime.UtcNow;
                    Assert.InRange(disabled.Utc.Ticks, realBefore.Ticks - TimeSpan.TicksPerSecond, realAfter.Ticks + TimeSpan.TicksPerSecond);
                    Assert.True(
                        disabled.Today == realBefore.ToLocalTime().Date || disabled.Today == realAfter.ToLocalTime().Date,
                        $"Expected disabled Today ({disabled.Today:O}) to match host local date");

                    // Control 2: Enabled with explicit UTC anchor + 10s virtual advance -> all 5 getters
                    // observe virtual time while Stopwatch remains on real time.
                    var anchor = new DateTime(2026, 1, 1, 23, 59, 55, DateTimeKind.Utc);
                    VirtualWallClock.Configure(true, hasStartUtcTicks: true, startUtcTicks: anchor.Ticks, resetClock: true);
                    VirtualWallClock.Advance(10.0);

                    var enabled = ((DateTime Utc, DateTime Now, DateTime Today, DateTimeOffset DtoUtc, DateTimeOffset DtoNow, DateTime DelegateUtc, double SwMs))
                        sampleMethod.Invoke(null, null);
                    var expectedUtc = new DateTime(2026, 1, 2, 0, 0, 5, DateTimeKind.Utc);
                    Assert.Equal(expectedUtc, enabled.Utc);
                    Assert.Equal(expectedUtc, enabled.DelegateUtc);
                    Assert.Equal(expectedUtc.ToLocalTime(), enabled.Now);
                    Assert.Equal(expectedUtc.ToLocalTime().Date, enabled.Today);
                    Assert.Equal(new DateTimeOffset(expectedUtc, TimeSpan.Zero), enabled.DtoUtc);
                    Assert.Equal(expectedUtc, enabled.DtoNow.UtcDateTime);
                    Assert.True(enabled.SwMs < 2000.0, $"Expected Stopwatch real ms < 2000, got {enabled.SwMs}");
                });
            }
            finally
            {
                VirtualWallClock.Configure(false, hasStartUtcTicks: true, startUtcTicks: -1L, resetClock: true);
            }
        }
    }
}
