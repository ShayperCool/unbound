using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.CompilerServices;

namespace Unbound.Runtime
{
    /// <summary>
    /// Opt-in, zero-overhead-when-disabled managed stage profiler emitting
    /// <c>[UNBOUND_STAGE]</c> lines aligned with the native Rust stage profiler.
    /// </summary>
    internal static class StageProfile
    {
        internal const string EnvVar = "UNBOUND_STAGE_PROFILE";
        internal const string CliFlag = "--unbound-stage-profile";

        static readonly bool s_DefaultEnabled = DetectEnabled();
        static readonly long s_LocalEpochTicks = Stopwatch.GetTimestamp();
        static readonly double s_TicksToMs = 1000.0 / Stopwatch.Frequency;

        static bool s_Enabled = s_DefaultEnabled;
        static Action<string> s_TestSink;

        // Monotonic atomic sub-phase tick accumulators for scene_load breakdown (only updated
        // when s_Enabled is true; thread-safe for background prefetch / off-main decode).
        static long s_TotalScenePrefetchTicks;
        static long s_TotalSceneReadDocsTicks;
        static long s_TotalYBinDecodeTicks;
        static long s_TotalSceneGraphBuildTicks;
        static long s_TotalSceneActivateTicks;

        internal readonly struct SceneSubphaseSnapshot
        {
            internal readonly long PrefetchTicks;
            internal readonly long ReadDocsTicks;
            internal readonly long YBinDecodeTicks;
            internal readonly long GraphBuildTicks;
            internal readonly long ActivateTicks;

            internal SceneSubphaseSnapshot(
                long prefetchTicks,
                long readDocsTicks,
                long ybinDecodeTicks,
                long graphBuildTicks,
                long activateTicks)
            {
                PrefetchTicks = prefetchTicks;
                ReadDocsTicks = readDocsTicks;
                YBinDecodeTicks = ybinDecodeTicks;
                GraphBuildTicks = graphBuildTicks;
                ActivateTicks = activateTicks;
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddScenePrefetchTicks(long ticks)
        {
            if (ticks > 0) System.Threading.Interlocked.Add(ref s_TotalScenePrefetchTicks, ticks);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddSceneReadDocsTicks(long ticks)
        {
            if (ticks > 0) System.Threading.Interlocked.Add(ref s_TotalSceneReadDocsTicks, ticks);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddYBinDecodeTicks(long ticks)
        {
            if (ticks > 0) System.Threading.Interlocked.Add(ref s_TotalYBinDecodeTicks, ticks);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddSceneGraphBuildTicks(long ticks)
        {
            if (ticks > 0) System.Threading.Interlocked.Add(ref s_TotalSceneGraphBuildTicks, ticks);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddSceneActivateTicks(long ticks)
        {
            if (ticks > 0) System.Threading.Interlocked.Add(ref s_TotalSceneActivateTicks, ticks);
        }

        internal static SceneSubphaseSnapshot SnapshotSceneSubphases()
        {
            if (!s_Enabled) return default;
            return new SceneSubphaseSnapshot(
                System.Threading.Volatile.Read(ref s_TotalScenePrefetchTicks),
                System.Threading.Volatile.Read(ref s_TotalSceneReadDocsTicks),
                System.Threading.Volatile.Read(ref s_TotalYBinDecodeTicks),
                System.Threading.Volatile.Read(ref s_TotalSceneGraphBuildTicks),
                System.Threading.Volatile.Read(ref s_TotalSceneActivateTicks));
        }

        // Per-window frame breakdown accumulators (only updated when s_Enabled is true).
        static int s_FrameWindowCount;
        static long s_WindowTickTicks;
        static long s_WindowNativeSubmitTicks;
        static long s_CurrentFrameNativeSubmitTicks;
        static long s_WindowSrpTicks;
        static long s_WindowCamTicks;
        static long s_WindowOverlayTicks;
        static long s_WindowOverlayCollectTicks;
        static long s_WindowOverlaySpriteBatchTicks;
        static long s_WindowImguiTicks;
        static long s_WindowMeshUpTicks;
        static long s_WindowDeformUpTicks;
        static long s_WindowCanvasPrepTicks;
        static long s_CurSrpTicks;
        static long s_CurCamTicks;
        static long s_CurOverlayTicks;
        static long s_CurOverlayCollectTicks;
        static long s_CurOverlaySpriteBatchTicks;
        static long s_CurImguiTicks;
        static long s_CurMeshUpTicks;
        static long s_CurDeformUpTicks;
        static long s_CurCanvasPrepTicks;
        static double s_WindowScriptsMs;
        static double s_WindowPhysicsMs;
        static double s_WindowRenderMs;
        static double s_WindowAnimMs;
        static double s_WindowAudioMs;
        static double s_WindowUiMs;
        static double s_WindowWaitMs;
        static double s_WindowParticlesMs;
        static double s_WindowSkinningMs;
        static long s_WindowGcAllocBytes;
        static long s_WindowDraws;
        static long s_WindowSetPasses;
        static long s_WindowTris;
        static int s_LastGc0;
        static int s_LastGc1;
        static int s_LastGc2;
        static bool s_GcBaselineSet;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddNativeSubmitTicks(long ticks)
        {
            if (ticks > 0) s_CurrentFrameNativeSubmitTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddRenderPipelineTicks(long ticks, bool srp)
        {
            if (ticks <= 0) return;
            if (srp) s_CurSrpTicks += ticks;
            else s_CurCamTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddOverlayTicks(long ticks)
        {
            if (ticks > 0) s_CurOverlayTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddOverlayCollectTicks(long ticks)
        {
            if (ticks > 0) s_CurOverlayCollectTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddOverlaySpriteBatchTicks(long ticks)
        {
            if (ticks > 0) s_CurOverlaySpriteBatchTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddImguiTicks(long ticks)
        {
            if (ticks > 0) s_CurImguiTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddMeshUploadTicks(long ticks, bool deformNative)
        {
            if (ticks <= 0) return;
            if (deformNative) s_CurDeformUpTicks += ticks;
            else s_CurMeshUpTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddCanvasPrepTicks(long ticks)
        {
            if (ticks > 0) s_CurCanvasPrepTicks += ticks;
        }

        internal static void RecordFrameEnd(long tickTicks)
        {
            if (!s_Enabled) return;
            if (!s_GcBaselineSet)
            {
                s_LastGc0 = GC.CollectionCount(0);
                s_LastGc1 = GC.CollectionCount(1);
                s_LastGc2 = GC.CollectionCount(2);
                s_GcBaselineSet = true;
            }
            s_FrameWindowCount++;
            s_WindowTickTicks += tickTicks;
            s_WindowNativeSubmitTicks += s_CurrentFrameNativeSubmitTicks;
            s_CurrentFrameNativeSubmitTicks = 0;
            s_WindowSrpTicks += s_CurSrpTicks;
            s_CurSrpTicks = 0;
            s_WindowCamTicks += s_CurCamTicks;
            s_CurCamTicks = 0;
            s_WindowOverlayTicks += s_CurOverlayTicks;
            s_CurOverlayTicks = 0;
            s_WindowOverlayCollectTicks += s_CurOverlayCollectTicks;
            s_CurOverlayCollectTicks = 0;
            s_WindowOverlaySpriteBatchTicks += s_CurOverlaySpriteBatchTicks;
            s_CurOverlaySpriteBatchTicks = 0;
            s_WindowImguiTicks += s_CurImguiTicks;
            s_CurImguiTicks = 0;
            s_WindowMeshUpTicks += s_CurMeshUpTicks;
            s_CurMeshUpTicks = 0;
            s_WindowDeformUpTicks += s_CurDeformUpTicks;
            s_CurDeformUpTicks = 0;
            s_WindowCanvasPrepTicks += s_CurCanvasPrepTicks;
            s_CurCanvasPrepTicks = 0;
            s_WindowScriptsMs += Profiling.ProfilerCore.LastScriptsMs;
            s_WindowPhysicsMs += Profiling.ProfilerCore.LastPhysicsMs;
            s_WindowRenderMs += Profiling.ProfilerCore.LastRenderingMs;
            s_WindowAnimMs += Profiling.ProfilerCore.LastAnimationMs;
            s_WindowAudioMs += Profiling.ProfilerCore.LastAudioMs;
            s_WindowUiMs += Profiling.ProfilerCore.LastUiMs;
            s_WindowWaitMs += Profiling.ProfilerCore.LastWaitMs;
            s_WindowParticlesMs += Profiling.ProfilerCore.LastParticlesMs;
            s_WindowSkinningMs += Profiling.ProfilerCore.LastSkinningMs;
            s_WindowGcAllocBytes += Profiling.ProfilerCore.LastGcAllocBytes;
            s_WindowDraws += Profiling.RenderStats.LastDraws;
            s_WindowSetPasses += Profiling.RenderStats.LastSetPasses;
            s_WindowTris += Profiling.RenderStats.LastTriangles;

            double totalMs = s_WindowTickTicks * s_TicksToMs;
            if (s_FrameWindowCount < 60 && (s_FrameWindowCount < 15 || totalMs < 2000.0))
                return;

            double n = s_FrameWindowCount;
            double avgTickMs = totalMs / n;
            double avgScripts = s_WindowScriptsMs / n;
            double avgPhysics = s_WindowPhysicsMs / n;
            double avgRenderTotal = s_WindowRenderMs / n;
            double avgPart = s_WindowParticlesMs / n;
            double avgSkin = s_WindowSkinningMs / n;
            double avgNativeSub = (s_WindowNativeSubmitTicks * s_TicksToMs) / n;
            double avgRenderCs = Math.Max(0.0, avgRenderTotal - avgPart - avgSkin - avgNativeSub);
            double avgAnim = s_WindowAnimMs / n;
            double avgUi = s_WindowUiMs / n;
            double avgAudio = s_WindowAudioMs / n;
            double avgWait = s_WindowWaitMs / n;
            double avgOther = Math.Max(0.0, avgTickMs - (avgScripts + avgPhysics + avgRenderTotal + avgAnim + avgUi + avgAudio + avgWait));
            double avgGcKb = (s_WindowGcAllocBytes / 1024.0) / n;
            double avgDraws = s_WindowDraws / n;
            double avgSetPass = s_WindowSetPasses / n;
            double avgTris = s_WindowTris / n;
            int gc0 = GC.CollectionCount(0);
            int gc1 = GC.CollectionCount(1);
            int gc2 = GC.CollectionCount(2);
            int dGc0 = gc0 - s_LastGc0;
            int dGc1 = gc1 - s_LastGc1;
            int dGc2 = gc2 - s_LastGc2;
            s_LastGc0 = gc0;
            s_LastGc1 = gc1;
            s_LastGc2 = gc2;

            double avgSrp = (s_WindowSrpTicks * s_TicksToMs) / n;
            double avgCam = (s_WindowCamTicks * s_TicksToMs) / n;
            double avgOv = (s_WindowOverlayTicks * s_TicksToMs) / n;
            double avgOvCol = (s_WindowOverlayCollectTicks * s_TicksToMs) / n;
            double avgOvSb = (s_WindowOverlaySpriteBatchTicks * s_TicksToMs) / n;
            double avgGui = (s_WindowImguiTicks * s_TicksToMs) / n;
            double avgMup = (s_WindowMeshUpTicks * s_TicksToMs) / n;
            double avgDup = (s_WindowDeformUpTicks * s_TicksToMs) / n;
            double avgCprep = (s_WindowCanvasPrepTicks * s_TicksToMs) / n;

            string extra = string.Create(
                CultureInfo.InvariantCulture,
                $"frames={s_FrameWindowCount} scripts_ms={avgScripts:F2} physics_ms={avgPhysics:F2} anim_ms={avgAnim:F2} part_ms={avgPart:F2} skin_ms={avgSkin:F2} ui_ms={avgUi:F2} audio_ms={avgAudio:F2} render_cs_ms={avgRenderCs:F2} render_rs_ms={avgNativeSub:F2} other_ms={avgOther:F2} srp_ms={avgSrp:F2} cam_ms={avgCam:F2} ov_ms={avgOv:F2} ov_col_ms={avgOvCol:F2} ov_sb_ms={avgOvSb:F2} gui_ms={avgGui:F2} mup_ms={avgMup:F2} dup_ms={avgDup:F2} cprep_ms={avgCprep:F2} gc_kb={avgGcKb:F1} gc0={dGc0} gc1={dGc1} gc2={dGc2} draws={avgDraws:F0} setpass={avgSetPass:F0} tris={avgTris:F0}");

            s_FrameWindowCount = 0;
            s_WindowTickTicks = 0;
            s_WindowNativeSubmitTicks = 0;
            s_WindowSrpTicks = 0;
            s_WindowCamTicks = 0;
            s_WindowOverlayTicks = 0;
            s_WindowOverlayCollectTicks = 0;
            s_WindowOverlaySpriteBatchTicks = 0;
            s_WindowImguiTicks = 0;
            s_WindowMeshUpTicks = 0;
            s_WindowDeformUpTicks = 0;
            s_WindowCanvasPrepTicks = 0;
            s_WindowScriptsMs = 0;
            s_WindowPhysicsMs = 0;
            s_WindowRenderMs = 0;
            s_WindowAnimMs = 0;
            s_WindowAudioMs = 0;
            s_WindowUiMs = 0;
            s_WindowWaitMs = 0;
            s_WindowParticlesMs = 0;
            s_WindowSkinningMs = 0;
            s_WindowGcAllocBytes = 0;
            s_WindowDraws = 0;
            s_WindowSetPasses = 0;
            s_WindowTris = 0;

            EmitLine("frame_perf", LocalElapsedMs(), avgTickMs, extra);
        }

        /// <summary>Whether stage profiling is active for this run.</summary>
        internal static bool IsEnabled
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => s_Enabled;
        }

        internal static bool ParseFlagValue(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) return false;
            var trimmed = value.Trim();
            return trimmed == "1"
                || string.Equals(trimmed, "true", StringComparison.OrdinalIgnoreCase)
                || string.Equals(trimmed, "yes", StringComparison.OrdinalIgnoreCase)
                || string.Equals(trimmed, "on", StringComparison.OrdinalIgnoreCase);
        }

        static bool DetectEnabled()
        {
            try
            {
                if (ParseFlagValue(Environment.GetEnvironmentVariable(EnvVar)))
                    return true;
                var args = Environment.GetCommandLineArgs();
                if (args != null)
                {
                    for (int i = 0; i < args.Length; i++)
                    {
                        if (string.Equals(args[i], CliFlag, StringComparison.Ordinal))
                            return true;
                    }
                }
            }
            catch
            {
                // Ignore restricted environment/CLI access.
            }
            return false;
        }

        internal readonly struct CounterSnapshot
        {
            internal readonly ulong PsoCount;
            internal readonly ulong PsoUs;
            internal readonly ulong TexCount;
            internal readonly ulong TexUs;
            internal readonly ulong MeshCount;
            internal readonly ulong MeshUs;
            internal readonly ulong UdocReads;
            internal readonly ulong UdocHits;
            internal readonly ulong UdocMisses;
            internal readonly ulong UdocUncached;
            internal readonly ulong UdocDecompressUs;
            internal readonly ulong UdocBytes;
            internal readonly double NativeTimeMs;
            internal readonly bool HasNativeTime;

            internal CounterSnapshot(
                ulong psoCount,
                ulong psoUs,
                ulong texCount,
                ulong texUs,
                ulong meshCount,
                ulong meshUs,
                double nativeTimeMs,
                bool hasNativeTime,
                ulong udocReads = 0,
                ulong udocHits = 0,
                ulong udocMisses = 0,
                ulong udocUncached = 0,
                ulong udocDecompressUs = 0,
                ulong udocBytes = 0)
            {
                PsoCount = psoCount;
                PsoUs = psoUs;
                TexCount = texCount;
                TexUs = texUs;
                MeshCount = meshCount;
                MeshUs = meshUs;
                UdocReads = udocReads;
                UdocHits = udocHits;
                UdocMisses = udocMisses;
                UdocUncached = udocUncached;
                UdocDecompressUs = udocDecompressUs;
                UdocBytes = udocBytes;
                NativeTimeMs = nativeTimeMs;
                HasNativeTime = hasNativeTime;
            }
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static long BeginTimestamp() => s_Enabled ? Stopwatch.GetTimestamp() : 0L;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static double ElapsedMsSince(long startTicks)
        {
            if (startTicks == 0L) return 0.0;
            long delta = Stopwatch.GetTimestamp() - startTicks;
            return delta > 0 ? delta * s_TicksToMs : 0.0;
        }

        static double LocalElapsedMs()
        {
            long delta = Stopwatch.GetTimestamp() - s_LocalEpochTicks;
            return delta > 0 ? delta * s_TicksToMs : 0.0;
        }

        internal static CounterSnapshot SnapshotCounters(bool syncWatermark)
        {
            if (!s_Enabled) return default;
            if (!Native.IsReady && Native.CallOverride == null) return default;
            try
            {
                string reply = Native.Call("stage-profile-counters", syncWatermark ? "sync" : "");
                if (!string.IsNullOrEmpty(reply))
                    return ParseCounters(reply);
            }
            catch
            {
                // Native RPC unavailable (for example unit test stubs); fall back cleanly to local clock/zeros.
            }
            return default;
        }

        internal static CounterSnapshot ParseCounters(string text)
        {
            ulong psoCount = 0, psoUs = 0, texCount = 0, texUs = 0, meshCount = 0, meshUs = 0;
            ulong udocReads = 0, udocHits = 0, udocMisses = 0, udocUncached = 0, udocDecompressUs = 0, udocBytes = 0;
            double nativeTimeMs = 0.0;
            bool hasNativeTime = false;
            if (string.IsNullOrEmpty(text)) return default;

            int i = 0;
            int len = text.Length;
            while (i < len)
            {
                while (i < len && char.IsWhiteSpace(text[i])) i++;
                if (i >= len) break;
                int start = i;
                while (i < len && !char.IsWhiteSpace(text[i])) i++;
                ReadOnlySpan<char> token = text.AsSpan(start, i - start);
                int eq = token.IndexOf('=');
                if (eq <= 0 || eq + 1 >= token.Length) continue;
                ReadOnlySpan<char> key = token.Slice(0, eq);
                ReadOnlySpan<char> val = token.Slice(eq + 1);
                if (key.SequenceEqual("pso_count")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out psoCount);
                else if (key.SequenceEqual("pso_us")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out psoUs);
                else if (key.SequenceEqual("tex_count")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out texCount);
                else if (key.SequenceEqual("tex_us")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out texUs);
                else if (key.SequenceEqual("mesh_count")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out meshCount);
                else if (key.SequenceEqual("mesh_us")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out meshUs);
                else if (key.SequenceEqual("udoc_reads")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocReads);
                else if (key.SequenceEqual("udoc_hits")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocHits);
                else if (key.SequenceEqual("udoc_misses")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocMisses);
                else if (key.SequenceEqual("udoc_uncached")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocUncached);
                else if (key.SequenceEqual("udoc_decompress_us")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocDecompressUs);
                else if (key.SequenceEqual("udoc_bytes")) ulong.TryParse(val, NumberStyles.Integer, CultureInfo.InvariantCulture, out udocBytes);
                else if (key.SequenceEqual("t_ms") && double.TryParse(val, NumberStyles.Float, CultureInfo.InvariantCulture, out double parsedTime))
                {
                    nativeTimeMs = parsedTime;
                    hasNativeTime = true;
                }
            }
            return new CounterSnapshot(
                psoCount, psoUs, texCount, texUs, meshCount, meshUs,
                nativeTimeMs, hasNativeTime,
                udocReads, udocHits, udocMisses, udocUncached, udocDecompressUs, udocBytes);
        }

        internal static string SanitizeToken(string value)
        {
            if (string.IsNullOrEmpty(value)) return "unknown";
            bool needsSanitize = false;
            for (int i = 0; i < value.Length; i++)
            {
                if (char.IsWhiteSpace(value[i]))
                {
                    needsSanitize = true;
                    break;
                }
            }
            if (!needsSanitize) return value;
            var chars = value.ToCharArray();
            for (int i = 0; i < chars.Length; i++)
            {
                if (char.IsWhiteSpace(chars[i])) chars[i] = '_';
            }
            return new string(chars);
        }

        internal static string BundleBasename(string pathOrDescription)
        {
            if (string.IsNullOrEmpty(pathOrDescription)) return "unknown";
            string name = pathOrDescription;
            int query = name.IndexOf('?');
            if (query >= 0) name = name.Substring(0, query);
            try
            {
                string fileName = Path.GetFileName(name.TrimEnd('/', '\\'));
                if (!string.IsNullOrEmpty(fileName)) name = fileName;
            }
            catch
            {
                // Keep original description if it contains non-path characters.
            }
            return SanitizeToken(name);
        }

        internal static void EmitPhase(string phase, double durMs, string extra = null)
        {
            if (!s_Enabled) return;
            var snap = SnapshotCounters(syncWatermark: false);
            double tMs = snap.HasNativeTime ? snap.NativeTimeMs : LocalElapsedMs();
            EmitLine(phase, tMs, durMs, extra);
        }

        internal static void EmitFirstSceneLoad(string sceneName, double durMs)
        {
            if (!s_Enabled) return;
            var snap = SnapshotCounters(syncWatermark: false);
            double tMs = snap.HasNativeTime ? snap.NativeTimeMs : LocalElapsedMs();
            string sceneToken = SanitizeToken(sceneName);
            EmitLine("first_scene_load", tMs, durMs, $"scene={sceneToken}");
        }

        internal static void EmitSceneLoad(
            string sceneName,
            UnityEngine.SceneManagement.LoadSceneMode mode,
            bool async,
            double durMs,
            CounterSnapshot before)
        {
            if (!s_Enabled) return;
            EmitSceneLoad(sceneName, mode, async, durMs, before, SnapshotSceneSubphases());
        }

        internal static void EmitSceneLoad(
            string sceneName,
            UnityEngine.SceneManagement.LoadSceneMode mode,
            bool async,
            double durMs,
            CounterSnapshot before,
            SceneSubphaseSnapshot subBefore)
        {
            if (!s_Enabled) return;
            var after = SnapshotCounters(syncWatermark: false);
            var subAfter = SnapshotSceneSubphases();
            double tMs = after.HasNativeTime ? after.NativeTimeMs : LocalElapsedMs();
            ulong psoDeltaCount = after.PsoCount >= before.PsoCount ? after.PsoCount - before.PsoCount : 0UL;
            ulong psoDeltaUs = after.PsoUs >= before.PsoUs ? after.PsoUs - before.PsoUs : 0UL;
            ulong texDeltaUs = after.TexUs >= before.TexUs ? after.TexUs - before.TexUs : 0UL;
            ulong udocDecompressDeltaUs = after.UdocDecompressUs >= before.UdocDecompressUs ? after.UdocDecompressUs - before.UdocDecompressUs : 0UL;
            ulong udocMissesDelta = after.UdocMisses >= before.UdocMisses ? after.UdocMisses - before.UdocMisses : 0UL;
            ulong udocBytesDelta = after.UdocBytes >= before.UdocBytes ? after.UdocBytes - before.UdocBytes : 0UL;
            double prefetchMs = Math.Max(0L, subAfter.PrefetchTicks - subBefore.PrefetchTicks) * s_TicksToMs;
            double readDocsMs = Math.Max(0L, subAfter.ReadDocsTicks - subBefore.ReadDocsTicks) * s_TicksToMs;
            double ybinDecodeMs = Math.Max(0L, subAfter.YBinDecodeTicks - subBefore.YBinDecodeTicks) * s_TicksToMs;
            double graphBuildMs = Math.Max(0L, subAfter.GraphBuildTicks - subBefore.GraphBuildTicks) * s_TicksToMs;
            double activateMs = Math.Max(0L, subAfter.ActivateTicks - subBefore.ActivateTicks) * s_TicksToMs;
            string extra = string.Create(
                CultureInfo.InvariantCulture,
                $"scene={SanitizeToken(sceneName)} mode={mode} async={(async ? 1 : 0)} pso_delta_count={psoDeltaCount} pso_delta_ms={psoDeltaUs / 1000.0:F2} tex_delta_ms={texDeltaUs / 1000.0:F2} pso_total_count={after.PsoCount} pso_total_ms={after.PsoUs / 1000.0:F2} tex_total_ms={after.TexUs / 1000.0:F2} mesh_total_ms={after.MeshUs / 1000.0:F2} prefetch_ms={prefetchMs:F2} read_docs_ms={readDocsMs:F2} ybin_decode_ms={ybinDecodeMs:F2} graph_build_ms={graphBuildMs:F2} activate_ms={activateMs:F2} udoc_decompress_ms={udocDecompressDeltaUs / 1000.0:F2} udoc_misses={udocMissesDelta} udoc_bytes={udocBytesDelta}");
            EmitLine("scene_load", tMs, durMs, extra);
        }

        internal static void EmitPrefabHydrate(string prefabPath, double durMs)
        {
            if (!s_Enabled || durMs < 1.0) return;
            var snap = SnapshotCounters(syncWatermark: false);
            double tMs = snap.HasNativeTime ? snap.NativeTimeMs : LocalElapsedMs();
            string extra = $"prefab={BundleBasename(prefabPath)}";
            EmitLine("prefab_hydrate", tMs, durMs, extra);
        }

        internal static void EmitInstantiate(string name, double durMs)
        {
            if (!s_Enabled || durMs < 1.0) return;
            var snap = SnapshotCounters(syncWatermark: false);
            double tMs = snap.HasNativeTime ? snap.NativeTimeMs : LocalElapsedMs();
            string extra = $"name={SanitizeToken(name)}";
            EmitLine("instantiate", tMs, durMs, extra);
        }

        internal static void EmitAssetBundleLoad(string bundlePathOrName, bool async, double durMs)
        {
            if (!s_Enabled) return;
            var snap = SnapshotCounters(syncWatermark: false);
            double tMs = snap.HasNativeTime ? snap.NativeTimeMs : LocalElapsedMs();
            string extra = $"bundle={BundleBasename(bundlePathOrName)} async={(async ? 1 : 0)}";
            EmitLine("assetbundle_load", tMs, durMs, extra);
        }

        static void EmitLine(string phase, double tMs, double durMs, string extra)
        {
            double safeT = double.IsFinite(tMs) && tMs >= 0.0 ? tMs : 0.0;
            double safeDur = double.IsFinite(durMs) && durMs >= 0.0 ? durMs : 0.0;
            string line = string.IsNullOrEmpty(extra)
                ? string.Create(CultureInfo.InvariantCulture, $"[UNBOUND_STAGE] phase={SanitizeToken(phase)} t_ms={safeT:F2} dur_ms={safeDur:F2}")
                : string.Create(CultureInfo.InvariantCulture, $"[UNBOUND_STAGE] phase={SanitizeToken(phase)} t_ms={safeT:F2} dur_ms={safeDur:F2} {extra}");
            var sink = s_TestSink;
            if (sink != null)
            {
                sink(line);
                return;
            }
            Native.Log((int)UnityEngine.LogType.Log, line);
        }

        internal static IDisposable OverrideForTests(bool enabled, Action<string> sink)
        {
            bool prevEnabled = s_Enabled;
            Action<string> prevSink = s_TestSink;
            s_Enabled = enabled;
            s_TestSink = sink;
            return new TestScope(prevEnabled, prevSink);
        }

        sealed class TestScope : IDisposable
        {
            readonly bool m_PrevEnabled;
            readonly Action<string> m_PrevSink;

            internal TestScope(bool prevEnabled, Action<string> prevSink)
            {
                m_PrevEnabled = prevEnabled;
                m_PrevSink = prevSink;
            }

            public void Dispose()
            {
                s_Enabled = m_PrevEnabled;
                s_TestSink = m_PrevSink;
            }
        }
    }

    /// <summary>
    /// Lightweight slow-scene-load breakdown telemetry for standalone/Android builds. Has strictly
    /// zero per-frame cost (every hook checks a single thread-local <see cref="IsActive"/> flag that
    /// is only set during an active standalone/mobile scene load) and emits one concise <c>INFO</c>
    /// line only when a scene load exceeds <see cref="DefaultThresholdMs"/> (400 ms). Note that
    /// <c>upload</c>, <c>physics_cook</c>, and <c>audio</c> are nested inside <c>graph</c> and
    /// <c>activate</c>, so sub-phase timings are not mutually exclusive.
    /// </summary>
    internal static class SceneLoadTelemetry
    {
        internal const double DefaultThresholdMs = 400.0;
        static readonly double s_TicksToMs = 1000.0 / Stopwatch.Frequency;

        [ThreadStatic] static int s_ActiveDepth;
        [ThreadStatic] static long s_DocsTicks;
        [ThreadStatic] static long s_GraphTicks;
        [ThreadStatic] static long s_UploadTicks;
        [ThreadStatic] static long s_ActivateTicks;
        [ThreadStatic] static long s_PhysicsCookTicks;
        [ThreadStatic] static long s_AudioTicks;

        static double s_ThresholdMs = DefaultThresholdMs;
        static Action<string> s_TestSink;

        internal static bool IsActive
        {
            [MethodImpl(MethodImplOptions.AggressiveInlining)]
            get => s_ActiveDepth > 0;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static long BeginTimestamp() =>
            s_ActiveDepth > 0 ? Stopwatch.GetTimestamp() : 0L;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddDocsTicks(long ticks)
        {
            if (ticks > 0) s_DocsTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddGraphTicks(long ticks)
        {
            if (ticks > 0) s_GraphTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddUploadTicks(long ticks)
        {
            if (ticks > 0) s_UploadTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddActivateTicks(long ticks)
        {
            if (ticks > 0) s_ActivateTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddPhysicsCookTicks(long ticks)
        {
            if (ticks > 0) s_PhysicsCookTicks += ticks;
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void AddAudioTicks(long ticks)
        {
            if (ticks > 0) s_AudioTicks += ticks;
        }

        internal readonly struct Scope
        {
            internal readonly bool Active;
            internal readonly long StartTicks;
            internal readonly long DocsBefore;
            internal readonly long GraphBefore;
            internal readonly long UploadBefore;
            internal readonly long ActivateBefore;
            internal readonly long PhysicsCookBefore;
            internal readonly long AudioBefore;

            internal Scope(
                long startTicks,
                long docsBefore,
                long graphBefore,
                long uploadBefore,
                long activateBefore,
                long physicsCookBefore,
                long audioBefore)
            {
                Active = true;
                StartTicks = startTicks;
                DocsBefore = docsBefore;
                GraphBefore = graphBefore;
                UploadBefore = uploadBefore;
                ActivateBefore = activateBefore;
                PhysicsCookBefore = physicsCookBefore;
                AudioBefore = audioBefore;
            }
        }

        internal static Scope Enter()
        {
            if (!UnityEngine.ProjectInfo.IsStandalonePlayer && s_TestSink == null)
                return default;
            s_ActiveDepth++;
            return new Scope(
                Stopwatch.GetTimestamp(),
                s_DocsTicks,
                s_GraphTicks,
                s_UploadTicks,
                s_ActivateTicks,
                s_PhysicsCookTicks,
                s_AudioTicks);
        }

        internal static void Exit(string sceneName, bool isBoot, in Scope scope, long extraDocsTicks = 0L)
        {
            if (!scope.Active) return;
            if (s_ActiveDepth > 0) s_ActiveDepth--;
            if (!UnityEngine.ProjectInfo.IsStandalonePlayer && s_TestSink == null) return;
            long totalTicks = (Stopwatch.GetTimestamp() - scope.StartTicks) + Math.Max(0L, extraDocsTicks);
            double totalMs = totalTicks * s_TicksToMs;
            if (totalMs < s_ThresholdMs) return;

            double docsMs = (Math.Max(0L, s_DocsTicks - scope.DocsBefore) + Math.Max(0L, extraDocsTicks)) * s_TicksToMs;
            double graphMs = Math.Max(0L, s_GraphTicks - scope.GraphBefore) * s_TicksToMs;
            double uploadMs = Math.Max(0L, s_UploadTicks - scope.UploadBefore) * s_TicksToMs;
            double activateMs = Math.Max(0L, s_ActivateTicks - scope.ActivateBefore) * s_TicksToMs;
            double cookMs = Math.Max(0L, s_PhysicsCookTicks - scope.PhysicsCookBefore) * s_TicksToMs;
            double audioMs = Math.Max(0L, s_AudioTicks - scope.AudioBefore) * s_TicksToMs;

            string safeName = string.IsNullOrEmpty(sceneName) ? "<unnamed>" : sceneName;
            string line = string.Create(
                CultureInfo.InvariantCulture,
                $"Unbound: slow scene load '{safeName}' ({(isBoot ? "boot" : "load")}) total={totalMs:F0}ms (docs={docsMs:F0}ms graph={graphMs:F0}ms upload={uploadMs:F0}ms activate={activateMs:F0}ms physics_cook={cookMs:F0}ms audio={audioMs:F0}ms)");
            var sink = s_TestSink;
            if (sink != null)
                sink(line);
            else
                Native.Log((int)UnityEngine.LogType.Log, line);
        }

        internal static IDisposable OverrideForTests(double thresholdMs, Action<string> sink)
        {
            double prevThreshold = s_ThresholdMs;
            Action<string> prevSink = s_TestSink;
            s_ThresholdMs = thresholdMs;
            s_TestSink = sink;
            return new TestScope(prevThreshold, prevSink);
        }

        sealed class TestScope : IDisposable
        {
            readonly double m_PrevThreshold;
            readonly Action<string> m_PrevSink;

            internal TestScope(double prevThreshold, Action<string> prevSink)
            {
                m_PrevThreshold = prevThreshold;
                m_PrevSink = prevSink;
            }

            public void Dispose()
            {
                s_ThresholdMs = m_PrevThreshold;
                s_TestSink = m_PrevSink;
            }
        }
    }
}
