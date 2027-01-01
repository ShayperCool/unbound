using System;
using System.Reflection;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Xunit;
using Xunit.Abstractions;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public unsafe class RealtimeGIUploadTests
    {
        const int Size = 64;
        const int Local = 5;
        const int One = 1 << Local, All = (1 << 8) - 1;
        static readonly byte[] s_Layers = new byte[8];
        static int s_Radiance, s_Direction, s_Uploads;
        static long s_ReadBytes, s_UploadBytes;
        static int s_Index, s_Frame;
        static ushort Radiance(int index) => (ushort)(0x3000 + 8 * s_Frame + index);
        static byte Direction(int index) => (byte)(127 + 8 * s_Frame + index);
        static ulong s_Lightmap, s_Directionality;
        static bool s_PixelsMatch;
        readonly ITestOutputHelper m_Output;

        public RealtimeGIUploadTests(ITestOutputHelper output) => m_Output = output;

        [UnmanagedCallersOnly]
        static int SetEnvironment(ulong scene, float* faces, int count, NativeBuffer* error) => 0;

        [UnmanagedCallersOnly]
        static int Solve(ulong scene, GiFrame* frame, GiLight* lights, int count, byte* layers, int length, NativeBuffer* error)
        {
            if (layers == null || length != s_Layers.Length) return 0;
            s_Layers.CopyTo(new Span<byte>(layers, length));
            return s_Layers.AsSpan().ContainsAnyExcept((byte)0) ? 1 : 0;
        }

        [UnmanagedCallersOnly]
        static int ReadAtlas(ulong scene, int index, ushort* pixels, int count)
        {
            s_Radiance |= 1 << index;
            s_ReadBytes += count * sizeof(ushort);
            s_Index = index;
            new Span<ushort>(pixels, count).Fill(Radiance(index));
            return count / 4;
        }

        [UnmanagedCallersOnly]
        static int ReadDirection(ulong scene, int index, byte* pixels, int count)
        {
            s_Direction |= 1 << index;
            s_ReadBytes += count;
            s_Index = index;
            new Span<byte>(pixels, count).Fill(Direction(index));
            return count / 4;
        }

        [UnmanagedCallersOnly]
        static void Upload(ulong handle, TexturePacket* packet)
        {
            s_Uploads++;
            s_UploadBytes += packet->DataLength;
            if (s_Index == Local)
            {
                if (packet->DataLength == Size * Size * 16) s_Lightmap = handle;
                else s_Directionality = handle;
            }
            if (packet->DataLength == Size * Size * 16)
                s_PixelsMatch &= !new ReadOnlySpan<float>(packet->Data, Size * Size * 4)
                    .ContainsAnyExcept((float)BitConverter.UInt16BitsToHalf(Radiance(s_Index)));
            else
                s_PixelsMatch &= packet->DataLength == Size * Size * 4 &&
                    !new ReadOnlySpan<byte>(packet->Data, Size * Size * 4).ContainsAnyExcept(Direction(s_Index));
        }

        [UnmanagedCallersOnly]
        static void Release(ulong handle) { }

        [Fact]
        public void OnlyDirtyAtlasLayersAreReadAndApplied()
        {
            const BindingFlags flags = BindingFlags.Static | BindingFlags.NonPublic;
            var apiField = typeof(Native).GetField("s_Api", flags);
            var readyField = typeof(Native).GetField("s_Ready", flags);
            var previousApi = apiField.GetValue(null);
            var previousReady = readyField.GetValue(null);
            var previousCall = Native.CallOverride;
            var mode = LightmapSettings.lightmapsMode;
            var update = typeof(RealtimeGI).GetMethod("Update", flags).CreateDelegate<Action>();
            const int scene = 9842;
            var api = new NativeApi
            {
                Version = NativeApi.CurrentVersion, GiSetEnvironment = &SetEnvironment, GiUpdate = &Solve,
                GiReadAtlas = &ReadAtlas, GiReadDirectionality = &ReadDirection,
                UploadTexture = &Upload, ReleaseTexture = &Release,
            };
            try
            {
                Native.Initialize(&api);
                var sizes = new int[s_Layers.Length];
                Array.Fill(sizes, Size);
                Native.CallOverride = (method, _) => method == "realtime-gi-load"
                    ? $$$"""{"handle":1,"atlases":[{{{string.Join(",", sizes)}}}],"systems":[],"directionality":{"error":null,"copies":false},"probes":{"count":0}}"""
                    : "null";
                RealtimeGI.SceneLoaded(scene, new ObjectRef(1, "lightmaps", 2), new LoadedFile(), null, false);
                LightmapSettings.lightmapsMode = LightmapsMode.CombinedDirectional;
                s_Frame = 0;
                void Check(int radiance, int direction, bool warm = true)
                {
                    s_Frame++;
                    s_Radiance = s_Direction = s_Uploads = 0;
                    s_ReadBytes = s_UploadBytes = 0;
                    s_PixelsMatch = true;
                    AllocationMeasurement.EmptyAllocationContext();
                    long start = GC.GetAllocatedBytesForCurrentThread();
                    update();
                    long allocated = GC.GetAllocatedBytesForCurrentThread() - start;
                    m_Output.WriteLine($"{Size}² masks {s_Radiance:X}/{s_Direction:X}, {s_Uploads} uploads, {s_ReadBytes} read bytes, {s_UploadBytes} packet bytes, {allocated} allocated");
                    int lightmaps = System.Numerics.BitOperations.PopCount((uint)radiance);
                    int directions = System.Numerics.BitOperations.PopCount((uint)direction);
                    Assert.Equal((radiance, direction, lightmaps + directions), (s_Radiance, s_Direction, s_Uploads));
                    Assert.Equal(Size * Size * (8L * lightmaps + 4L * directions), s_ReadBytes);
                    Assert.Equal(Size * Size * (16L * lightmaps + 4L * directions), s_UploadBytes);
                    Assert.True(s_PixelsMatch);
                    if (warm) Assert.Equal(0, allocated);
                }

                // Directionality becomes readable a frame later with unchanged radiance.
                Array.Fill(s_Layers, (byte)1);
                Check(All, 0, warm: false);
                Array.Fill(s_Layers, (byte)2);
                Check(0, All, warm: false);
                Array.Clear(s_Layers);
                Check(0, 0);
                s_Layers[Local] = 3;
                Check(One, One);
                s_Layers[Local] = 1;
                Check(One, 0);
                s_Layers[Local] = 2;
                Check(0, One);
                Array.Fill(s_Layers, (byte)3);
                Check(All, All);

                // Script reads can expand the CPU cells or expose a live raw view. Neither
                // should make subsequent frames allocate, and views must see new pixels.
                var textures = Resources.FindObjectsOfTypeAll<Texture2D>();
                var lightmap = Array.Find(textures, t => t.m_NativeHandle == s_Lightmap);
                var direction = Array.Find(textures, t => t.m_NativeHandle == s_Directionality);
                Assert.NotNull(lightmap);
                Assert.NotNull(direction);
                Assert.Equal((float)BitConverter.UInt16BitsToHalf(Radiance(Local)), lightmap.GetPixel(0, 0).r);
                Array.Clear(s_Layers);
                s_Layers[Local] = 3;
                Check(One, One);
                var halves = lightmap.GetPixelData<ushort>(0);
                var bytes = direction.GetPixelData<byte>(0);
                halves[0] = 0;
                bytes[0] = 0;
                Check(One, One);
                Assert.Equal(Radiance(Local), halves[0]);
                Assert.Equal(Direction(Local), bytes[0]);
            }
            finally
            {
                RealtimeGI.SceneUnloaded(scene);
                LightmapSettings.lightmapsMode = mode;
                Native.CallOverride = previousCall;
                readyField.SetValue(null, previousReady);
                apiField.SetValue(null, previousApi);
            }
        }
    }
}
