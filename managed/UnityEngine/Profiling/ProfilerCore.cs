using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Unity.Profiling;
using Unity.Profiling.LowLevel;
using Unity.Profiling.LowLevel.Unsafe;
using UnityEngine;

namespace Unbound.Runtime.Profiling
{
    /// <summary>
    /// The engine side of Unity's profiler API: categories, markers and counters (stats), the
    /// samples of markers per thread, and the recorders that read stats back frame by frame
    /// (ProfilerRecorder, Recorder). There is no profiler window: what is recorded is what scripts
    /// and packages ask recorders for.
    /// </summary>
    internal static unsafe class ProfilerCore
    {
        // ------------------------------------------------------------------ categories

        internal sealed class Category
        {
            public ushort Id;
            public string Name;
            public Color32 Color;
            public ushort Flags;
            public byte* NameUtf8;
            public int NameUtf8Length;
        }

        static readonly object s_Lock = new object();
        static readonly List<Category> s_Categories = new List<Category>();
        static readonly Dictionary<string, Category> s_CategoriesByName = new Dictionary<string, Category>();

        /// <summary>The colors of <see cref="ProfilerCategoryColor"/>, as the Editor shows them.</summary>
        static readonly Color32[] s_Colors =
        {
            new Color32(123, 158, 5, 255), new Color32(52, 136, 167, 255), new Color32(46, 204, 113, 255), new Color32(122, 123, 30, 255),
            new Color32(204, 112, 0, 255), new Color32(90, 178, 188, 255), new Color32(80, 160, 93, 255), new Color32(113, 66, 183, 255),
            new Color32(162, 66, 183, 255), new Color32(136, 40, 7, 255), new Color32(114, 104, 12, 255), new Color32(197, 162, 6, 255),
            new Color32(178, 25, 76, 255), new Color32(100, 100, 100, 191), new Color32(97, 73, 133, 255), new Color32(78, 201, 176, 255),
            new Color32(78, 201, 240, 255),
        };

        /// <summary>Unity 6000.0's built-in categories, in id order, with their colors.</summary>
        static readonly (string Name, ProfilerCategoryColor Color)[] s_Builtin =
        {
            ("Render", ProfilerCategoryColor.Render), ("Scripts", ProfilerCategoryColor.Scripts), ("Managed Jobs", ProfilerCategoryColor.Scripts),
            ("Burst Jobs", ProfilerCategoryColor.BurstJobs), ("Gui", ProfilerCategoryColor.Other), ("Physics", ProfilerCategoryColor.Physics),
            ("Animation", ProfilerCategoryColor.Animation), ("Ai", ProfilerCategoryColor.Other), ("Audio", ProfilerCategoryColor.Audio),
            ("Audio Job", ProfilerCategoryColor.AudioJob), ("Audio Update Job", ProfilerCategoryColor.AudioUpdateJob), ("Video", ProfilerCategoryColor.Other),
            ("Particles", ProfilerCategoryColor.Other), ("Lighting", ProfilerCategoryColor.Lighting), ("Network", ProfilerCategoryColor.Other),
            ("Loading", ProfilerCategoryColor.Other), ("Other", ProfilerCategoryColor.Other), ("GC", ProfilerCategoryColor.GC),
            ("VSync", ProfilerCategoryColor.VSync), ("Overhead", ProfilerCategoryColor.Other), ("PlayerLoop", ProfilerCategoryColor.Other),
            ("Director", ProfilerCategoryColor.Other), ("Vr", ProfilerCategoryColor.Other), ("Memory", ProfilerCategoryColor.Memory),
            ("Internal", ProfilerCategoryColor.Internal), ("FileIO", ProfilerCategoryColor.Other), ("UI Layout", ProfilerCategoryColor.UI),
            ("UI Render", ProfilerCategoryColor.UI), ("VFX", ProfilerCategoryColor.Render), ("Build Interface", ProfilerCategoryColor.Build),
            ("Input", ProfilerCategoryColor.Input), ("Virtual Texturing", ProfilerCategoryColor.Other), ("GPU", ProfilerCategoryColor.Other),
            ("Physics2D", ProfilerCategoryColor.Other), ("Network Operations", ProfilerCategoryColor.Other), ("UI Details", ProfilerCategoryColor.Other),
            ("Debug", ProfilerCategoryColor.Other), ("Jobs", ProfilerCategoryColor.Other), ("Text", ProfilerCategoryColor.UI),
        };

        static ProfilerCore()
        {
            foreach (var (name, color) in s_Builtin) AddCategory(name, color);
            RegisterBuiltinStats();
        }

        internal static Color32 ColorOf(ProfilerCategoryColor color) => (int)color < s_Colors.Length ? s_Colors[(int)color] : s_Colors[(int)ProfilerCategoryColor.Other];

        static Category AddCategory(string name, ProfilerCategoryColor color)
        {
            var bytes = Encoding.UTF8.GetBytes(name);
            var utf8 = (byte*)NativeMemory.Alloc((nuint)bytes.Length + 1);
            bytes.CopyTo(new Span<byte>(utf8, bytes.Length));
            utf8[bytes.Length] = 0;
            var category = new Category
            {
                Id = (ushort)s_Categories.Count,
                Name = name,
                Color = ColorOf(color),
                NameUtf8 = utf8,
                NameUtf8Length = bytes.Length,
            };
            s_Categories.Add(category);
            s_CategoriesByName[name] = category;
            return category;
        }

        /// <summary>A category by name: the existing one, or a new one with the given color.</summary>
        internal static ushort CreateCategory(string name, ProfilerCategoryColor color)
        {
            if (string.IsNullOrEmpty(name)) throw new ArgumentException("Category name must not be null or empty");
            lock (s_Lock)
                return s_CategoriesByName.TryGetValue(name, out var existing) ? existing.Id : AddCategory(name, color).Id;
        }

        internal static ushort CategoryByName(string name)
        {
            lock (s_Lock)
                return s_CategoriesByName.TryGetValue(name, out var category) ? category.Id : ushort.MaxValue;
        }

        internal static int BuiltinCategoryCount => s_Builtin.Length;

        internal static Category BuiltinCategoryOf(ushort id)
        {
            if (id >= s_Builtin.Length)
                return null;
            lock (s_Lock)
                return id < s_Categories.Count ? s_Categories[id] : null;
        }

        internal static Category CategoryOf(ushort id)
        {
            lock (s_Lock)
                return id < s_Categories.Count ? s_Categories[id] : null;
        }

        internal static int CategoryCount
        {
            get
            {
                lock (s_Lock) return s_Categories.Count;
            }
        }

        // ------------------------------------------------------------------ stats: markers and counters

        /// <summary>A marker (samples timed per thread) or a counter (a value scripts set).</summary>
        internal sealed class Stat
        {
            public int Index;
            public string Name;
            public ushort Category;
            public MarkerFlags Flags;
            public ProfilerMarkerDataType DataType = ProfilerMarkerDataType.Int64;
            public ProfilerMarkerDataUnit Unit = ProfilerMarkerDataUnit.TimeNanoseconds;
            public byte* NameUtf8;
            public int NameUtf8Length;
            public bool IsCounter;
            /// <summary>A counter's value in native memory.</summary>
            public byte* Value;
            public int ValueSize;
            public ProfilerCounterOptions CounterOptions;
            public bool Flushed;
            /// <summary>An engine stat sampled at the end of each frame.</summary>
            public Func<long> Sampler;
            /// <summary>An engine floating-point stat sampled at the end of each frame.</summary>
            public Func<double> DoubleSampler;
            /// <summary>The recorders attached; samples are only taken while there are running ones.</summary>
            public volatile Recorder[] Recorders = Array.Empty<Recorder>();
            public string[] MetadataNames;
            /// <summary>A marker a script asked for (CreateMarker: ProfilerMarker,
            /// Profiler.BeginSample, CustomSampler): native plugins see it.</summary>
            public bool FromScript;
            /// <summary>The marker native plugins see (its first field is non-null while one
            /// listens to its events), once a plugin was loaded.</summary>
            public IntPtr PluginMarker;

            public IntPtr Handle => (IntPtr)(Index + 1);
        }

        static readonly List<Stat> s_Stats = new List<Stat>();
        static readonly Dictionary<string, Stat> s_StatsByName = new Dictionary<string, Stat>();
        static readonly List<Stat> s_CounterStats = new List<Stat>();
        static volatile int s_CounterStatCount;
        static Stat s_GcAllocInFrameStat;

        static Stat NewStat(string name, ushort category, MarkerFlags flags)
        {
            var bytes = Encoding.UTF8.GetBytes(name);
            var utf8 = (byte*)NativeMemory.Alloc((nuint)bytes.Length + 1);
            bytes.CopyTo(new Span<byte>(utf8, bytes.Length));
            utf8[bytes.Length] = 0;
            var stat = new Stat
            {
                Index = s_Stats.Count,
                Name = name,
                Category = category,
                Flags = flags,
                NameUtf8 = utf8,
                NameUtf8Length = bytes.Length,
            };
            s_Stats.Add(stat);
            s_StatsByName[name] = stat;
            // Recorders made before the stat existed start receiving its samples now.
            foreach (var recorder in s_Recorders.Values)
                if (recorder.Stat == null && recorder.PendingName == name && (recorder.PendingCategory == ushort.MaxValue || recorder.PendingCategory == category))
                    Attach(recorder, stat);
            return stat;
        }

        /// <summary>The marker of a name (the same one for every call with that name).</summary>
        internal static IntPtr CreateMarker(string name, ushort category, MarkerFlags flags, int metadataCount)
        {
            if (name == null) throw new ArgumentNullException(nameof(name));
            Stat stat;
            lock (s_Lock)
            {
                if (!s_StatsByName.TryGetValue(name, out stat))
                {
                    stat = NewStat(name, category, flags);
                    if (metadataCount > 0) stat.MetadataNames = new string[metadataCount];
                }
                stat.FromScript |= !stat.IsCounter;
            }
            // Outside the lock: the plugins' marker callbacks run in it.
            if (s_SharedWithPlugins && stat.PluginMarker == IntPtr.Zero) SharePluginMarker(stat);
            return stat.Handle;
        }

        static volatile bool s_SharedWithPlugins;

        /// <summary>A native plugin is loaded: the markers scripts made, and every one made from
        /// now on, are markers native plugins see, with the script flag as the Unity 6000.0.71f1
        /// Editor reports them (tests/projects/nativegfx profiler.script).</summary>
        internal static void ShareMarkersWithPlugins()
        {
            if (!Native.IsReady) return;
            List<Stat> made;
            lock (s_Lock)
            {
                if (s_SharedWithPlugins) return;
                s_SharedWithPlugins = true;
                made = new List<Stat>(s_Stats);
            }
            // Outside the lock: the plugins' marker callbacks run in it.
            foreach (var stat in made) SharePluginMarker(stat);
        }

        static void SharePluginMarker(Stat stat)
        {
            // Unbound's own stats (frame times, memory) are not script markers.
            var fn = Native.Api.PluginScriptMarker;
            if (!stat.FromScript || stat.PluginMarker != IntPtr.Zero || !Native.IsReady || fn == null) return;
            stat.PluginMarker = (IntPtr)fn(stat.NameUtf8, stat.NameUtf8Length, stat.Category,
                (ushort)(stat.Flags | MarkerFlags.Script));
        }

        /// <summary>A sample began (0), ended (1) or had no duration (2): the native plugins listening to the marker
        /// hear of it; nothing is called while none listens.</summary>
        static void PluginEvent(Stat stat, ushort kind)
        {
            var marker = stat.PluginMarker;
            var fn = Native.Api.PluginMarkerEvent;
            if (marker != IntPtr.Zero && *(IntPtr*)marker != IntPtr.Zero && Native.IsReady && fn != null) fn((void*)marker, kind);
        }

        internal static IntPtr GetMarker(string name)
        {
            lock (s_Lock)
                return name != null && s_StatsByName.TryGetValue(name, out var stat) && !stat.IsCounter ? stat.Handle : IntPtr.Zero;
        }

        internal static Stat StatOf(IntPtr handle) => StatOf((ulong)(long)handle);

        internal static Stat StatOf(ulong handle)
        {
            if (handle == 0 || handle > int.MaxValue) return null;
            lock (s_Lock)
                return (int)handle - 1 < s_Stats.Count ? s_Stats[(int)handle - 1] : null;
        }

        internal static void SetMarkerMetadata(IntPtr marker, int index, string name)
        {
            var stat = StatOf(marker);
            if (stat == null) return;
            lock (s_Lock)
            {
                if (stat.MetadataNames == null || index >= stat.MetadataNames.Length) Array.Resize(ref stat.MetadataNames, index + 1);
                stat.MetadataNames[index] = name;
            }
        }

        /// <summary>A counter's value memory (shared by every counter of the same name).</summary>
        internal static void* CreateCounterValue(out IntPtr counterPtr, string name, ushort category, MarkerFlags flags, byte dataType, byte dataUnit, int dataSize, ProfilerCounterOptions options)
        {
            lock (s_Lock)
            {
                if (!s_StatsByName.TryGetValue(name, out var stat))
                {
                    // Counters made by scripts are script counters, as the Editor reports them.
                    stat = NewStat(name, category, flags | MarkerFlags.Script | MarkerFlags.Counter);
                    stat.IsCounter = true;
                    stat.DataType = (ProfilerMarkerDataType)dataType;
                    stat.Unit = (ProfilerMarkerDataUnit)dataUnit;
                    stat.ValueSize = Math.Max(dataSize, 8);
                    stat.Value = (byte*)NativeMemory.AllocZeroed((nuint)stat.ValueSize);
                    stat.CounterOptions = options;
                    s_CounterStats.Add(stat);
                    s_CounterStatCount = s_CounterStats.Count;
                }
                counterPtr = stat.Handle;
                return stat.Value;
            }
        }

        /// <summary>A counter's value is final for the frame (ProfilerCounter.Sample).</summary>
        internal static void FlushCounterValue(void* value)
        {
            lock (s_Lock)
            {
                foreach (var stat in s_Stats)
                {
                    if (stat.Value != value) continue;
                    stat.Flushed = true;
                    return;
                }
            }
        }

        internal static List<Stat> AllStats()
        {
            lock (s_Lock) return new List<Stat>(s_Stats);
        }

        internal static Stat StatByName(ushort category, string name)
        {
            lock (s_Lock)
                // Stat names are unique: the category does not narrow the lookup.
                return s_StatsByName.TryGetValue(name, out var stat) ? stat : null;
        }

        // ------------------------------------------------------------------ samples

        [ThreadStatic] static List<(Stat Stat, long Start)> t_Open;

        internal static void BeginSample(IntPtr marker)
        {
            var stat = StatOf(marker);
            if (stat == null) return;
            PluginEvent(stat, 0);
            if (stat.Recorders.Length == 0) return;
            (t_Open ??= new List<(Stat, long)>()).Add((stat, Stopwatch.GetTimestamp()));
        }

        internal static void EndSample(IntPtr marker)
        {
            // Without a plugin loaded nothing is looked up before the open samples are.
            var stat = s_SharedWithPlugins ? StatOf(marker) : null;
            if (stat != null) PluginEvent(stat, 1);
            var open = t_Open;
            if (open == null || open.Count == 0) return;
            long now = Stopwatch.GetTimestamp();
            stat ??= StatOf(marker);
            for (int i = open.Count - 1; i >= 0; i--)
            {
                if (open[i].Stat != stat) continue;
                long nanoseconds = (now - open[i].Start) * 1_000_000_000L / Stopwatch.Frequency;
                open.RemoveAt(i);
                Record(stat, nanoseconds);
                return;
            }
        }

        /// <summary>A sample with no duration (SingleSampleWithMetadata).</summary>
        internal static void SingleSample(IntPtr marker)
        {
            var stat = StatOf(marker);
            if (stat == null) return;
            PluginEvent(stat, 2);
            if (stat.Recorders.Length != 0) Record(stat, 0);
        }

        static void Record(Stat stat, long value)
        {
            int thread = Environment.CurrentManagedThreadId;
            foreach (var recorder in stat.Recorders)
            {
                if (!recorder.Running || (recorder.CurrentThreadOnly && recorder.Thread != thread)) continue;
                lock (recorder)
                {
                    if (recorder.Sum)
                    {
                        recorder.FrameValue += value;
                        recorder.FrameCount++;
                    }
                    else
                    {
                        recorder.Push(value, 1);
                    }
                }
            }
        }

        // ------------------------------------------------------------------ recorders

        internal sealed class Recorder
        {
            public ulong Handle;
            public Stat Stat;
            public string PendingName;
            public ushort PendingCategory;
            public bool Running;
            public bool Disposed;
            public bool TracksGcAlloc;
            public bool Sum;
            public bool Wrap;
            public bool CurrentThreadOnly;
            public int Thread;
            public long FrameValue;
            public long FrameCount;
            public ProfilerRecorderSample[] Samples;
            public double[] DoubleSamples;
            public int Start;
            public int Count;
            public bool Wrapped;

            public void Push(long value, long count)
            {
                if (Samples.Length == 0) return;
                int index;
                if (Count == Samples.Length)
                {
                    if (!Wrap) return;
                    index = Start;
                    Start = (Start + 1) % Samples.Length;
                    Wrapped = true;
                }
                else
                {
                    index = (Start + Count) % Samples.Length;
                    Count++;
                }
                Samples[index] = MakeSample(value, count);
                if (DoubleSamples != null) DoubleSamples[index] = value;
            }

            public void PushDouble(double value, long count)
            {
                if (Samples.Length == 0) return;
                DoubleSamples ??= new double[Samples.Length];
                int index;
                if (Count == Samples.Length)
                {
                    if (!Wrap) return;
                    index = Start;
                    Start = (Start + 1) % Samples.Length;
                    Wrapped = true;
                }
                else
                {
                    index = (Start + Count) % Samples.Length;
                    Count++;
                }
                Samples[index] = MakeSample((long)value, count);
                DoubleSamples[index] = value;
            }

            public ProfilerRecorderSample Sample(int index) => Samples[(Start + index) % Samples.Length];

            public double LastDouble()
            {
                int index = (Start + Count - 1) % Samples.Length;
                return DoubleSamples != null ? DoubleSamples[index] : Samples[index].Value;
            }
        }

        static ProfilerRecorderSample MakeSample(long value, long count)
        {
            var sample = new ProfilerRecorderSample();
            var raw = (long*)&sample;
            raw[0] = value;
            raw[1] = count;
            return sample;
        }

        static readonly Dictionary<ulong, Recorder> s_Recorders = new Dictionary<ulong, Recorder>();
        static ulong s_NextRecorder;
        static int s_RunningRecorderCount;
        static int s_GcAllocRecorderCount;
        static bool s_GcAllocBaselineValid;

        internal static int ActiveRecorderCount => Volatile.Read(ref s_RunningRecorderCount);

        static void BaselineGcAlloc()
        {
            if (Volatile.Read(ref s_GcAllocBaselineValid)) return;
            Volatile.Write(ref s_AllocatedAtFrameStart, GC.GetTotalAllocatedBytes());
            Volatile.Write(ref s_GcAllocBaselineValid, true);
        }

        internal static void SetRecorderRunning(Recorder recorder, bool running)
        {
            bool changed;
            bool tracksGcAlloc;
            lock (recorder)
            {
                if (running && recorder.Disposed) return;
                changed = recorder.Running != running;
                if (changed) recorder.Running = running;
                tracksGcAlloc = recorder.TracksGcAlloc;
            }
            if (!changed) return;
            if (running)
            {
                if (Interlocked.Increment(ref s_RunningRecorderCount) == 1)
                    Volatile.Write(ref s_FrameStart, Stopwatch.GetTimestamp());
                if (tracksGcAlloc && Interlocked.Increment(ref s_GcAllocRecorderCount) == 1)
                    BaselineGcAlloc();
            }
            else
            {
                Interlocked.Decrement(ref s_RunningRecorderCount);
                if (tracksGcAlloc)
                    Interlocked.Decrement(ref s_GcAllocRecorderCount);
            }
        }

        internal static ulong CreateRecorder(ulong statHandle, ushort pendingCategory, string pendingName, int capacity, ProfilerRecorderOptions options)
        {
            lock (s_Lock)
            {
                bool startNow = (options & ProfilerRecorderOptions.StartImmediately) != 0;
                var recorder = new Recorder
                {
                    Handle = ++s_NextRecorder,
                    Running = startNow,
                    Sum = (options & ProfilerRecorderOptions.SumAllSamplesInFrame) != 0,
                    Wrap = (options & ProfilerRecorderOptions.WrapAroundWhenCapacityReached) != 0,
                    CurrentThreadOnly = (options & ProfilerRecorderOptions.CollectOnlyOnCurrentThread) != 0,
                    Thread = Environment.CurrentManagedThreadId,
                    Samples = new ProfilerRecorderSample[Math.Max(0, capacity)],
                    PendingName = pendingName,
                    PendingCategory = pendingCategory,
                };
                s_Recorders[recorder.Handle] = recorder;
                if (startNow)
                {
                    if (Interlocked.Increment(ref s_RunningRecorderCount) == 1)
                        Volatile.Write(ref s_FrameStart, Stopwatch.GetTimestamp());
                }
                var stat = StatOf(statHandle) ?? (pendingName != null && s_StatsByName.TryGetValue(pendingName, out var named) ? named : null);
                if (stat != null) Attach(recorder, stat);
                if (stat?.Name == "GC.Alloc") WarnGcAlloc();
                return recorder.Handle;
            }
        }

        static void Attach(Recorder recorder, Stat stat)
        {
            recorder.Stat = stat;
            if (ReferenceEquals(stat, s_GcAllocInFrameStat))
            {
                bool shouldInc = false;
                lock (recorder)
                {
                    if (!recorder.TracksGcAlloc)
                    {
                        recorder.TracksGcAlloc = true;
                        shouldInc = recorder.Running;
                    }
                }
                if (shouldInc && Interlocked.Increment(ref s_GcAllocRecorderCount) == 1)
                    BaselineGcAlloc();
            }
            var recorders = new List<Recorder>(stat.Recorders) { recorder };
            stat.Recorders = recorders.ToArray();
        }

        static int s_WarnedGcAlloc;

        static void WarnGcAlloc()
        {
            if (Interlocked.Exchange(ref s_WarnedGcAlloc, 1) == 0)
                UnityEngine.Debug.LogWarning("Unbound: the GC.Alloc marker records no samples (the runtime does not report each managed allocation); recorders of it read 0");
        }

        internal static Recorder RecorderOf(ulong handle)
        {
            lock (s_Lock) return s_Recorders.TryGetValue(handle, out var recorder) ? recorder : null;
        }

        internal static void ReleaseRecorder(ulong handle)
        {
            Recorder recorder;
            lock (s_Lock)
            {
                if (!s_Recorders.Remove(handle, out recorder)) return;
                if (recorder.Stat != null)
                {
                    var recorders = new List<Recorder>(recorder.Stat.Recorders);
                    recorders.Remove(recorder);
                    recorder.Stat.Recorders = recorders.ToArray();
                }
            }
            bool wasRunning;
            bool tracksGcAlloc;
            lock (recorder)
            {
                recorder.Disposed = true;
                wasRunning = recorder.Running;
                recorder.Running = false;
                tracksGcAlloc = recorder.TracksGcAlloc;
            }
            if (wasRunning)
            {
                Interlocked.Decrement(ref s_RunningRecorderCount);
                if (tracksGcAlloc)
                    Interlocked.Decrement(ref s_GcAllocRecorderCount);
            }
        }

        /// <summary>A recorder's current value: a counter's value, or what its marker summed so far
        /// this frame.</summary>
        internal static long CurrentValue(Recorder recorder)
        {
            var stat = recorder.Stat;
            if (stat == null) return 0;
            if (stat.IsCounter) return ReadValue(stat);
            if (stat.DoubleSampler != null) return (long)stat.DoubleSampler();
            if (stat.Sampler != null) return stat.Sampler();
            lock (recorder) return recorder.FrameValue;
        }

        static long ReadValue(Stat stat)
        {
            switch (stat.DataType)
            {
                case ProfilerMarkerDataType.Int32: return *(int*)stat.Value;
                case ProfilerMarkerDataType.UInt32: return *(uint*)stat.Value;
                case ProfilerMarkerDataType.Float: return (long)*(float*)stat.Value;
                case ProfilerMarkerDataType.Double: return (long)*(double*)stat.Value;
                default: return *(long*)stat.Value;
            }
        }

        static double ReadCounterAsDouble(Stat stat)
        {
            switch (stat.DataType)
            {
                case ProfilerMarkerDataType.Int32: return *(int*)stat.Value;
                case ProfilerMarkerDataType.UInt32: return *(uint*)stat.Value;
                case ProfilerMarkerDataType.Float: return *(float*)stat.Value;
                case ProfilerMarkerDataType.Double: return *(double*)stat.Value;
                default: return *(long*)stat.Value;
            }
        }

        internal static double ReadValueAsDouble(Recorder recorder)
        {
            var stat = recorder.Stat;
            if (stat == null) return 0;
            if (stat.IsCounter) return ReadCounterAsDouble(stat);
            if (stat.DoubleSampler != null) return stat.DoubleSampler();
            return CurrentValue(recorder);
        }

        internal static double LastValueAsDouble(Recorder recorder) =>
            recorder.Count == 0 ? 0 : recorder.LastDouble();

        // ------------------------------------------------------------------ frames

        static long s_FrameStart = Stopwatch.GetTimestamp();
        static long s_LastFrameNanoseconds;
        static long s_AllocatedAtFrameStart;
        static long s_AllocatedInLastFrame;
        static Recorder[] s_EndFrameScratch = Array.Empty<Recorder>();

        // ------------------------------------------------------------------ OS memory sampling

        static readonly object s_OsMemoryLock = new object();
        static readonly long s_OsMemoryTtlTicks = Math.Max(1L, Stopwatch.Frequency / 4); // 250 ms
        static long s_CachedWorkingSetBytes;
        static long s_CachedReservedMemoryBytes;
        static long s_OsMemorySampleTicks;
        static int s_OsMemorySampleFrame = -1;
        static bool s_OsMemorySampleValid;
        static long s_OsMemoryReadCount;
        static Process s_CachedCurrentProcess;

        internal static long OsMemoryReadCount => Volatile.Read(ref s_OsMemoryReadCount);

        internal static void InvalidateOsMemoryCache()
        {
            lock (s_OsMemoryLock)
            {
                Volatile.Write(ref s_OsMemorySampleValid, false);
                Volatile.Write(ref s_OsMemorySampleFrame, -1);
                Volatile.Write(ref s_OsMemorySampleTicks, 0);
            }
        }

        [DllImport("libc", EntryPoint = "open")]
        static extern int PosixOpen(byte* pathname, int flags);

        [DllImport("libc", EntryPoint = "read")]
        static extern nint PosixRead(int fd, byte* buf, nuint count);

        [DllImport("libc", EntryPoint = "close")]
        static extern int PosixClose(int fd);

        static bool TryReadUInt64Ascii(ReadOnlySpan<byte> bytes, ref int index, out ulong value)
        {
            value = 0;
            while (index < bytes.Length && (bytes[index] == (byte)' ' || bytes[index] == (byte)'\t'))
                index++;
            int start = index;
            while (index < bytes.Length)
            {
                uint digit = (uint)(bytes[index] - (byte)'0');
                if (digit > 9u) break;
                if (value > (ulong.MaxValue - digit) / 10UL)
                    value = ulong.MaxValue;
                else
                    value = value * 10UL + digit;
                index++;
            }
            return index > start;
        }

        internal static bool TryParseProcStatm(ReadOnlySpan<byte> bytes, long pageSize, out long workingSetBytes, out long reservedBytes)
        {
            workingSetBytes = 0;
            reservedBytes = 0;
            if (pageSize <= 0 || bytes.IsEmpty) return false;
            int idx = 0;
            if (!TryReadUInt64Ascii(bytes, ref idx, out ulong totalPages)) return false;
            if (!TryReadUInt64Ascii(bytes, ref idx, out ulong residentPages)) return false;
            ulong page = (ulong)pageSize;
            ulong maxPages = (ulong)long.MaxValue / page;
            reservedBytes = totalPages >= maxPages ? long.MaxValue : (long)(totalPages * page);
            workingSetBytes = residentPages >= maxPages ? long.MaxValue : (long)(residentPages * page);
            return true;
        }

        static bool TryReadProcSelfStatm(out long workingSetBytes, out long reservedBytes)
        {
            workingSetBytes = 0;
            reservedBytes = 0;
            if (!(OperatingSystem.IsLinux() || OperatingSystem.IsAndroid()))
                return false;
            try
            {
                ReadOnlySpan<byte> path = "/proc/self/statm\0"u8;
                int fd;
                fixed (byte* pPath = path)
                    fd = PosixOpen(pPath, 0);
                if (fd < 0) return false;
                try
                {
                    byte* buf = stackalloc byte[128];
                    nint n = PosixRead(fd, buf, 128);
                    if (n <= 0) return false;
                    return TryParseProcStatm(new ReadOnlySpan<byte>(buf, (int)n), Environment.SystemPageSize, out workingSetBytes, out reservedBytes);
                }
                finally
                {
                    PosixClose(fd);
                }
            }
            catch
            {
                return false;
            }
        }

        static void ReadOsMemoryUncached(out long workingSetBytes, out long reservedBytes)
        {
            if (TryReadProcSelfStatm(out workingSetBytes, out reservedBytes))
                return;
            workingSetBytes = Environment.WorkingSet;
            if (OperatingSystem.IsIOS())
            {
                reservedBytes = Math.Max(GC.GetGCMemoryInfo().TotalCommittedBytes, GC.GetTotalMemory(false));
                return;
            }
            try
            {
                var proc = s_CachedCurrentProcess ??= Process.GetCurrentProcess();
                proc.Refresh();
                reservedBytes = proc.VirtualMemorySize64;
            }
            catch (Exception e) when (e is PlatformNotSupportedException || e is InvalidOperationException)
            {
                reservedBytes = Math.Max(GC.GetGCMemoryInfo().TotalCommittedBytes, GC.GetTotalMemory(false));
            }
        }

        /// <summary>Returns a deduplicated and throttled snapshot of process working set and
        /// virtual/reserved memory bytes: cached per-frame and within a 250 ms TTL so multiple
        /// stats ("System Used Memory", "Total Used Memory", "Total Reserved Memory") share a
        /// single zero-alloc <c>/proc/self/statm</c> read on Linux/Android.</summary>
        internal static void GetOsMemoryBytes(out long workingSetBytes, out long reservedBytes)
        {
            int frame = Time.frameCount;
            if (Volatile.Read(ref s_OsMemorySampleValid))
            {
                if (Volatile.Read(ref s_OsMemorySampleFrame) == frame
                    || (Stopwatch.GetTimestamp() - Volatile.Read(ref s_OsMemorySampleTicks)) < s_OsMemoryTtlTicks)
                {
                    workingSetBytes = Volatile.Read(ref s_CachedWorkingSetBytes);
                    reservedBytes = Volatile.Read(ref s_CachedReservedMemoryBytes);
                    return;
                }
            }
            lock (s_OsMemoryLock)
            {
                long now = Stopwatch.GetTimestamp();
                if (s_OsMemorySampleValid
                    && (s_OsMemorySampleFrame == frame || (now - s_OsMemorySampleTicks) < s_OsMemoryTtlTicks))
                {
                    workingSetBytes = s_CachedWorkingSetBytes;
                    reservedBytes = s_CachedReservedMemoryBytes;
                    return;
                }
                ReadOsMemoryUncached(out workingSetBytes, out reservedBytes);
                Volatile.Write(ref s_CachedWorkingSetBytes, workingSetBytes);
                Volatile.Write(ref s_CachedReservedMemoryBytes, reservedBytes);
                Volatile.Write(ref s_OsMemorySampleFrame, frame);
                Volatile.Write(ref s_OsMemorySampleTicks, now);
                Volatile.Write(ref s_OsMemorySampleValid, true);
                Interlocked.Increment(ref s_OsMemoryReadCount);
            }
        }

        /// <summary>Returns approximate live GPU memory in bytes across created
        /// <see cref="UnityEngine.RenderTexture"/> targets and tracked textures so Android
        /// memory-pressure checks account for driver <c>GL mtrack</c> allocations invisible to
        /// <c>/proc/self/statm</c> VmRSS.</summary>
        internal static long SampleTrackedGpuBytes()
        {
            long rtBytes = UnityEngine.RenderTexture.TrackedGpuBytes;
            ulong texBytes = UnityEngine.TextureStreamingManager.GetCurrentTextureMemory();
            long clampedTex = texBytes > (ulong)long.MaxValue ? long.MaxValue : (long)texBytes;
            return long.MaxValue - rtBytes < clampedTex ? long.MaxValue : rtBytes + clampedTex;
        }

        internal static long SampleWorkingSetBytes()
        {
            GetOsMemoryBytes(out long workingSet, out _);
            return workingSet;
        }

        internal static long SampleReservedMemoryBytes()
        {
            GetOsMemoryBytes(out _, out long reserved);
            return reserved;
        }

        // Zero-alloc per-phase CPU timing buckets for the Editor Profiler window.
        // Inactive (false) whenever the Profiler window is closed so normal frames pay zero Stopwatch cost.
        internal const byte BucketOther = 0;
        internal const byte BucketScripts = 1;
        internal const byte BucketPhysics = 2;
        internal const byte BucketRendering = 3;
        internal const byte BucketAnimation = 4;
        internal const byte BucketAudio = 5;
        internal const byte BucketUi = 6;
        internal const byte BucketWait = 7;
        internal const byte BucketParticles = 8;
        internal const byte BucketSkinning = 9;

        static volatile bool s_DetailedTimingEnabled;
        static readonly long[] s_CurrentBucketTicks = new long[10];
        internal static float LastScriptsMs, LastPhysicsMs, LastRenderingMs, LastAnimationMs, LastAudioMs, LastUiMs, LastWaitMs, LastParticlesMs, LastSkinningMs;
        internal static long LastGcAllocBytes => s_AllocatedInLastFrame;
        internal static bool DetailedTimingActive => s_DetailedTimingEnabled || StageProfile.IsEnabled;

        internal static bool DetailedTimingEnabled
        {
            get => s_DetailedTimingEnabled;
            set
            {
                bool prev = s_DetailedTimingEnabled;
                s_DetailedTimingEnabled = value;
                if (value && !prev)
                    BaselineGcAlloc();
                if (!value)
                {
                    Array.Clear(s_CurrentBucketTicks, 0, s_CurrentBucketTicks.Length);
                    LastScriptsMs = LastPhysicsMs = LastRenderingMs = LastAnimationMs = LastAudioMs = LastUiMs = LastWaitMs = LastParticlesMs = LastSkinningMs = 0f;
                }
            }
        }

        [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.AggressiveInlining)]
        internal static void AddBucketTicks(byte bucket, long ticks)
        {
            if (ticks > 0 && bucket < 10)
                s_CurrentBucketTicks[bucket] += ticks;
        }

        internal static byte ClassifyPlayerLoopNode(Type type)
        {
            if (type == null) return BucketOther;
            string name = type.Name;
            if (name.Contains("Physics", StringComparison.Ordinal) || name.Contains("Cloth", StringComparison.Ordinal))
                return BucketPhysics;
            if (name.Contains("Director", StringComparison.Ordinal) || name.Contains("Animation", StringComparison.Ordinal))
                return BucketAnimation;
            if (name.Contains("Audio", StringComparison.Ordinal))
                return BucketAudio;
            if (name.Contains("Canvas", StringComparison.Ordinal) || name.Contains("UIElements", StringComparison.Ordinal))
                return BucketUi;
            if (name.Contains("Particle", StringComparison.Ordinal) || name.Contains("VFX", StringComparison.Ordinal))
                return BucketParticles;
            if (name.Contains("SkinnedMesh", StringComparison.Ordinal))
                return BucketSkinning;
            if (name.Contains("Render", StringComparison.Ordinal)
                || name.Contains("Enlighten", StringComparison.Ordinal) || name.Contains("LightProbe", StringComparison.Ordinal))
                return BucketRendering;
            if (name.Contains("Script", StringComparison.Ordinal) || name.Contains("Behaviour", StringComparison.Ordinal)
                || name.Contains("Coroutine", StringComparison.Ordinal))
                return BucketScripts;
            if (name.Contains("Wait", StringComparison.Ordinal) || name.Contains("Present", StringComparison.Ordinal))
                return BucketWait;
            return BucketOther;
        }

        static void RegisterBuiltinStats()
        {
            lock (s_Lock)
            {
                const MarkerFlags BuiltinCounterFlags = MarkerFlags.AvailabilityNonDevelopment | MarkerFlags.Counter;
                AddEngineStat("Main Thread", ProfilerUnsafeUtility.CategoryInternal, ProfilerMarkerDataUnit.TimeNanoseconds, () => s_LastFrameNanoseconds);
                AddEngineStat("CPU Main Thread Frame Time", ProfilerUnsafeUtility.CategoryInternal, ProfilerMarkerDataUnit.TimeNanoseconds, () => s_LastFrameNanoseconds);
                AddEngineStat("CPU Total Frame Time", ProfilerUnsafeUtility.CategoryInternal, ProfilerMarkerDataUnit.TimeNanoseconds, () => s_LastFrameNanoseconds);
                AddEngineDoubleStat("GPU Frame Time", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.TimeNanoseconds, BuiltinCounterFlags, () => FrameTimings.LatestGpuFrameTimeNs);
                AddEngineStat("GC Reserved Memory", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, () => GC.GetGCMemoryInfo().TotalCommittedBytes);
                AddEngineStat("GC Used Memory", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, () => GC.GetTotalMemory(false));
                s_GcAllocInFrameStat = AddEngineStat("GC Allocated In Frame", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, () => s_AllocatedInLastFrame);
                AddEngineStat("System Used Memory", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, SampleWorkingSetBytes);
                AddEngineStat("Total Used Memory", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, SampleWorkingSetBytes);
                AddEngineStat("Draw Calls Count", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.Count, () => RenderStats.LastDraws, ProfilerMarkerDataType.Int32, BuiltinCounterFlags);
                AddEngineStat("Batches Count", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.Count, () => RenderStats.LastDraws, ProfilerMarkerDataType.Int32, BuiltinCounterFlags);
                AddEngineStat("SetPass Calls Count", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.Count, () => RenderStats.LastSetPasses, ProfilerMarkerDataType.Int32, BuiltinCounterFlags);
                AddEngineStat("Triangles Count", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.Count, () => RenderStats.LastTriangles, ProfilerMarkerDataType.Int64, BuiltinCounterFlags);
                AddEngineStat("Vertices Count", ProfilerUnsafeUtility.CategoryRender, ProfilerMarkerDataUnit.Count, () => RenderStats.LastVertices, ProfilerMarkerDataType.Int64, BuiltinCounterFlags);
                AddEngineStat("Total Reserved Memory", ProfilerUnsafeUtility.CategoryAllocation, ProfilerMarkerDataUnit.Bytes, SampleReservedMemoryBytes);
                var gcAlloc = NewStat("GC.Alloc", ProfilerUnsafeUtility.CategoryAllocation, MarkerFlags.Default);
                gcAlloc.Unit = ProfilerMarkerDataUnit.TimeNanoseconds;
            }
        }

        static Stat AddEngineStat(string name, ushort category, ProfilerMarkerDataUnit unit, Func<long> sampler,
            ProfilerMarkerDataType dataType = ProfilerMarkerDataType.Int64, MarkerFlags? flags = null)
        {
            var stat = NewStat(name, category, flags ?? (unit == ProfilerMarkerDataUnit.Bytes ? MarkerFlags.Counter : MarkerFlags.Default));
            stat.DataType = dataType;
            stat.Unit = unit;
            stat.Sampler = sampler;
            return stat;
        }

        static void AddEngineDoubleStat(string name, ushort category, ProfilerMarkerDataUnit unit, MarkerFlags flags, Func<double> sampler)
        {
            var stat = NewStat(name, category, flags);
            stat.DataType = ProfilerMarkerDataType.Double;
            stat.Unit = unit;
            stat.DoubleSampler = sampler;
        }

        /// <summary>The end of a frame: running recorders take the frame's sample.</summary>
        internal static void EndFrame()
        {
            RenderStats.EndFrame();
            bool detailedTiming = DetailedTimingActive;
            int runningRecorders = Volatile.Read(ref s_RunningRecorderCount);
            int counterStats = Volatile.Read(ref s_CounterStatCount);
            if (runningRecorders == 0 && counterStats == 0 && !detailedTiming)
            {
                if (Volatile.Read(ref s_GcAllocBaselineValid))
                    Volatile.Write(ref s_GcAllocBaselineValid, false);
                return;
            }

            if (runningRecorders > 0)
            {
                long now = Stopwatch.GetTimestamp();
                long frameStart = Volatile.Read(ref s_FrameStart);
                s_LastFrameNanoseconds = (now - frameStart) * 1_000_000_000L / Stopwatch.Frequency;
                Volatile.Write(ref s_FrameStart, now);
            }

            bool trackGcAlloc = detailedTiming || Volatile.Read(ref s_GcAllocRecorderCount) > 0;
            if (trackGcAlloc)
            {
                long allocated = GC.GetTotalAllocatedBytes();
                if (Volatile.Read(ref s_GcAllocBaselineValid))
                {
                    s_AllocatedInLastFrame = allocated - Volatile.Read(ref s_AllocatedAtFrameStart);
                }
                else
                {
                    s_AllocatedInLastFrame = 0;
                    Volatile.Write(ref s_GcAllocBaselineValid, true);
                }
                Volatile.Write(ref s_AllocatedAtFrameStart, allocated);
            }
            else if (Volatile.Read(ref s_GcAllocBaselineValid))
            {
                Volatile.Write(ref s_GcAllocBaselineValid, false);
            }

            if (detailedTiming)
            {
                double ticksToMs = 1000.0 / Stopwatch.Frequency;
                LastScriptsMs = (float)(s_CurrentBucketTicks[BucketScripts] * ticksToMs);
                LastPhysicsMs = (float)(s_CurrentBucketTicks[BucketPhysics] * ticksToMs);
                LastRenderingMs = (float)(s_CurrentBucketTicks[BucketRendering] * ticksToMs);
                LastAnimationMs = (float)(s_CurrentBucketTicks[BucketAnimation] * ticksToMs);
                LastAudioMs = (float)(s_CurrentBucketTicks[BucketAudio] * ticksToMs);
                LastUiMs = (float)(s_CurrentBucketTicks[BucketUi] * ticksToMs);
                LastWaitMs = (float)(s_CurrentBucketTicks[BucketWait] * ticksToMs);
                LastParticlesMs = (float)(s_CurrentBucketTicks[BucketParticles] * ticksToMs);
                LastSkinningMs = (float)(s_CurrentBucketTicks[BucketSkinning] * ticksToMs);
                LastRenderingMs += LastParticlesMs + LastSkinningMs;
                Array.Clear(s_CurrentBucketTicks, 0, s_CurrentBucketTicks.Length);
            }

            if (runningRecorders > 0)
            {
                var recorders = Interlocked.Exchange(ref s_EndFrameScratch, null) ?? Array.Empty<Recorder>();
                int count = 0;
                try
                {
                    lock (s_Lock)
                    {
                        count = s_Recorders.Count;
                        if (recorders.Length < count)
                            recorders = new Recorder[Math.Max(count, Math.Max(8, recorders.Length * 2))];
                        if (count > 0) s_Recorders.Values.CopyTo(recorders, 0);
                    }
                    for (int i = 0; i < count; i++)
                    {
                        var recorder = recorders[i];
                        var stat = recorder.Stat;
                        if (!recorder.Running || stat == null) continue;
                        lock (recorder)
                        {
                            if (stat.DoubleSampler != null) recorder.PushDouble(stat.DoubleSampler(), 1);
                            else if (stat.Sampler != null) recorder.Push(stat.Sampler(), 1);
                            else if (stat.IsCounter)
                            {
                                if (stat.DataType == ProfilerMarkerDataType.Float || stat.DataType == ProfilerMarkerDataType.Double)
                                    recorder.PushDouble(ReadCounterAsDouble(stat), 1);
                                else
                                    recorder.Push(ReadValue(stat), 1);
                            }
                            else if (recorder.Sum) recorder.Push(recorder.FrameValue, recorder.FrameCount);
                            recorder.FrameValue = 0;
                            recorder.FrameCount = 0;
                        }
                    }
                }
                finally
                {
                    if (count > 0) Array.Clear(recorders, 0, count);
                    Volatile.Write(ref s_EndFrameScratch, recorders);
                }
            }

            if (counterStats > 0)
            {
                lock (s_Lock)
                {
                    for (int i = 0; i < s_CounterStats.Count; i++)
                    {
                        var stat = s_CounterStats[i];
                        if ((stat.CounterOptions & ProfilerCounterOptions.ResetToZeroOnFlush) != 0)
                            NativeMemory.Clear(stat.Value, (nuint)stat.ValueSize);
                        stat.Flushed = false;
                    }
                }
            }
        }
    }
}
