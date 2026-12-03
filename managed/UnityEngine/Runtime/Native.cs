using System;
using System.Runtime.InteropServices;
using System.Text;
using UnityEngine;

namespace Unbound.Runtime
{
    /// <summary>A byte buffer owned by the native side; release it with <see cref="Native.Free"/>.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct NativeBuffer
    {
        internal byte* Data;
        internal long Length;
    }

    /// <summary>A legacy glyph bitmap in pixels, with its logical top after bitmap synthesis.</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct GlyphInfo
    {
        internal float Advance;
        internal int Left;
        internal float Top;
        internal int Width;
        internal int Height;
    }

    /// <summary>A TextCore glyph: FreeType's metrics in pixels, its atlas rect size and the padding
    /// around rendered distance fields (see <see cref="NativeApi.FontRenderGlyph"/>).</summary>
    [StructLayout(LayoutKind.Sequential)]
    internal struct TextCoreGlyphInfo
    {
        internal float Width;
        internal float Height;
        internal float BearingX;
        internal float BearingY;
        internal float Advance;
        internal int RectWidth;
        internal int RectHeight;
        internal int Padding;
    }

    internal static unsafe class Native
    {
        static NativeApi s_Api;
        static bool s_Ready;

        internal static void Initialize(NativeApi* api)
        {
            if (api->Version != NativeApi.CurrentVersion)
                throw new InvalidOperationException($"native API version {api->Version}, managed expects {NativeApi.CurrentVersion}");
            s_Api = *api;
            s_Ready = true;
            if (s_Api.JobsApi != null) Jobs.JobSystem.Install(s_Api.JobsApi());
            // Scene and prefab instances of ScriptedImporter prefabs expand from documents this writes.
            if (s_Api.SetDocumentSource != null) s_Api.SetDocumentSource(&ImportedPrefabDocuments.Write);
        }

        /// <summary>Appends to the sink of a native call to <see cref="ImportedPrefabDocuments.Write"/>.</summary>
        internal static void WriteDocumentSource(void* sink, byte* bytes, int length)
        {
            if (s_Ready && s_Api.DocumentSourceWrite != null) s_Api.DocumentSourceWrite(sink, bytes, length);
        }

        internal static bool IsReady => s_Ready;

        internal static bool DecodeBlockTexel(int format, byte* block, uint index, UnityEngine.Color* pixel) =>
            s_Ready && s_Api.DecodeBlockTexel != null && s_Api.DecodeBlockTexel(format, block, index, (float*)pixel) != 0;

        internal static void Log(int level, string text)
        {
            if (!s_Ready || s_Api.Log == null)
            {
                Console.Error.WriteLine(text);
                return;
            }
            // Every Debug.Log line comes here: short ones are encoded on the stack.
            int max = Encoding.UTF8.GetMaxByteCount(text.Length);
            byte[] rented = null;
            Span<byte> buffer = max <= 1024 ? stackalloc byte[1024] : (rented = System.Buffers.ArrayPool<byte>.Shared.Rent(max));
            int length = Encoding.UTF8.GetBytes(text, buffer);
            fixed (byte* p = buffer) s_Api.Log(level, p, length);
            if (rented != null) System.Buffers.ArrayPool<byte>.Shared.Return(rented);
        }

        /// <summary>A control call into the native side. Throws with the native error message.</summary>
        internal static string Call(string method, string request)
        {
            if (!s_Ready) throw new InvalidOperationException("the native side is not connected");
            long started = Trace.PerfOn ? System.Diagnostics.Stopwatch.GetTimestamp() : 0;
            try { return CallCore(method, request); }
            finally { if (Trace.PerfOn) Trace.Perf("native " + method, started); }
        }

        static string CallCore(string method, string request)
        {
            var m = Encoding.UTF8.GetBytes(method);
            var r = Encoding.UTF8.GetBytes(request ?? "");
            NativeBuffer response;
            int status;
            fixed (byte* mp = m)
            fixed (byte* rp = r)
                status = s_Api.Call(mp, m.Length, rp, r.Length, &response);
            try
            {
                var text = response.Length == 0 ? "" : Encoding.UTF8.GetString(response.Data, (int)response.Length);
                if (status != 0) throw new InvalidOperationException($"native `{method}` failed: {text}");
                return text;
            }
            finally
            {
                Free(response);
            }
        }

        internal static void Free(NativeBuffer buffer)
        {
            if (buffer.Data != null && s_Api.FreeBuffer != null) s_Api.FreeBuffer(buffer);
        }

        /// <summary>The resolved documents of a file (`Assets/...` path or 32-hex guid).</summary>
        internal static System.Collections.Generic.List<YDocument> LoadDocuments(string pathOrGuid)
        {
            if (!s_Ready) throw new InvalidOperationException("the native side is not connected");
            var key = Encoding.UTF8.GetBytes(pathOrGuid);
            NativeBuffer buffer;
            int status;
            fixed (byte* k = key) status = s_Api.LoadDocuments(k, key.Length, &buffer);
            try
            {
                if (status != 0)
                {
                    var error = buffer.Length == 0 ? "unknown error" : Encoding.UTF8.GetString(buffer.Data, (int)buffer.Length);
                    throw new InvalidOperationException($"loading {pathOrGuid}: {error}");
                }
                return YBinary.DecodeDocuments(buffer.Data, buffer.Length);
            }
            finally
            {
                Free(buffer);
            }
        }

        internal static void SubmitCommands(byte* commands, long length)
        {
            if (s_Ready && length > 0) s_Api.SubmitCommands(commands, length);
        }

        /// <summary>The pixels of a rectangle of a texture (0: the screen) after every command so far:
        /// RGBA rows bottom first, 4 bytes per pixel or 4 floats when <paramref name="asFloat"/>;
        /// null without a GPU.</summary>
        internal static byte[] ReadPixels(ulong texture, int x, int y, int width, int height, bool asFloat)
        {
            if (!s_Ready) return null;
            GfxStream.Flush();
            NativeBuffer buffer;
            if (s_Api.ReadPixels(texture, x, y, width, height, asFloat ? 1 : 0, &buffer) == 0) return null;
            try
            {
                if (texture == 0 && !ScreenReadFits(buffer.Length, width, height, asFloat)) return null;
                var bytes = new byte[buffer.Length];
                new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).CopyTo(bytes);
                return bytes;
            }
            finally
            {
                Free(buffer);
            }
        }

        /// <summary>Whether a screen read has the size asked for: a screen of another size (the
        /// window changed size since the frame began, or no frame has begun) is not read.</summary>
        internal static bool ScreenReadFits(long length, int width, int height, bool asFloat) =>
            length >= (long)Math.Max(0, width) * Math.Max(0, height) * (asFloat ? 16 : 4);

        /// <summary>A rectangle of a mip level of a texture's layer (an array slice, a cube face, a
        /// volume's depth slice) after every command so far; currentAttachment selects ReadPixels'
        /// current image instead of the retained async resolve;
        /// null without a GPU or when the texture has no such level or layer.</summary>
        internal static byte[] ReadTexture(ulong texture, int mip, int layer, int x, int y, int width, int height,
            bool asFloat, bool currentAttachment = false, bool unorm16Reciprocal = false)
        {
            if (!s_Ready) return null;
            GfxStream.Flush();
            NativeBuffer buffer;
            int flags = (asFloat ? 1 : 0) | (currentAttachment ? 2 : 0) | (unorm16Reciprocal ? 4 : 0);
            if (s_Api.ReadTexture(texture, mip, layer, x, y, width, height, flags, &buffer) == 0) return null;
            try
            {
                if (texture == 0 && !ScreenReadFits(buffer.Length, width, height, asFloat)) return null;
                var bytes = new byte[buffer.Length];
                new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).CopyTo(bytes);
                return bytes;
            }
            finally
            {
                Free(buffer);
            }
        }

        /// <summary>A buffer's bytes after every command so far; null without a GPU.</summary>
        internal static byte[] ReadBuffer(ulong buffer, long offset, long size)
        {
            if (!s_Ready) return null;
            GfxStream.Flush();
            NativeBuffer bytes;
            if (s_Api.ReadBuffer(buffer, offset, size, &bytes) == 0) return null;
            try
            {
                var result = new byte[bytes.Length];
                new ReadOnlySpan<byte>(bytes.Data, (int)bytes.Length).CopyTo(result);
                return result;
            }
            finally
            {
                Free(bytes);
            }
        }

        /// <summary>A buffer's bytes from <paramref name="offset"/> on, after every command so
        /// far, into <paramref name="into"/> (as many as it holds); false without a GPU or when
        /// the buffer holds fewer. For what is read every frame: nothing is allocated here.</summary>
        internal static bool ReadBuffer(ulong buffer, long offset, Span<byte> into)
        {
            if (!s_Ready) return false;
            GfxStream.Flush();
            NativeBuffer bytes;
            if (s_Api.ReadBuffer(buffer, offset, into.Length, &bytes) == 0) return false;
            try
            {
                if ((long)bytes.Length < into.Length) return false;
                new ReadOnlySpan<byte>(bytes.Data, into.Length).CopyTo(into);
                return true;
            }
            finally
            {
                Free(bytes);
            }
        }

        /// <summary>The frame's gamepad input into <paramref name="output"/> when it fits; returns its
        /// size (0 without SDL). <paramref name="family"/> is the Unity family, UTF-8.</summary>
        internal static int GamepadsState(ReadOnlySpan<byte> family, Span<byte> output)
        {
            if (!s_Ready) return 0;
            fixed (byte* f = family)
            fixed (byte* o = output)
                return s_Api.GamepadsState(f, family.Length, o, output.Length);
        }

        /// <summary>Applies dual-motor haptic rumble to an attached mapped SDL gamepad; returns
        /// true on success.</summary>
        internal static bool GamepadsRumble(ReadOnlySpan<byte> family, int sdlInstanceId, float low, float high)
        {
            if (!s_Ready) return false;
            fixed (byte* f = family)
                return s_Api.GamepadsRumble(f, family.Length, sdlInstanceId, low, high) != 0;
        }

        /// <summary>Decodes a video frame into its plane textures; false when it is not decoded (yet).
        /// Throws with the decoder's error.</summary>
        internal static bool VideoFrame(ulong decoder, long frame, ulong y, ulong u, ulong v)
        {
            if (!s_Ready) throw new InvalidOperationException("the native side is not connected");
            ulong* handles = stackalloc ulong[3] { y, u, v };
            NativeBuffer error = default;
            int status = s_Api.VideoFrame(decoder, frame, handles, &error);
            try
            {
                if (status < 0) throw new InvalidOperationException(error.Length == 0 ? "unknown error" : Encoding.UTF8.GetString(error.Data, (int)error.Length));
                return status > 0;
            }
            finally
            {
                Free(error);
            }
        }

        /// <summary>Pulls decoded interleaved audio frames for a VideoPlayer APIOnly stream into
        /// <paramref name="output"/> without zero-padding; returns frames written (0 when no decoded
        /// frames are available).</summary>
        internal static int VideoAudioPull(ulong stream, Span<float> output)
        {
            if (!s_Ready || stream == 0 || output.Length == 0 || s_Api.VideoAudioPull == null) return 0;
            fixed (float* p = output)
                return s_Api.VideoAudioPull(stream, p, output.Length);
        }

        // Resource changes take effect in order with the rendering commands: what was recorded
        // before them executes first.

        internal static void UploadMesh(ulong handle, MeshPacket* mesh)
        {
            if (!s_Ready) return;
            GfxStream.Flush();
            s_Api.UploadMesh(handle, mesh);
        }

        internal static bool UploadModelMesh(ulong handle, string guid, int index)
        {
            if (!s_Ready) return false;
            GfxStream.Flush();
            Call("upload-model-mesh", System.Text.Json.JsonSerializer.Serialize(new { handle, guid, index }));
            return true;
        }

        internal static void ReleaseMesh(ulong handle)
        {
            if (!s_Ready || handle == 0) return;
            GfxStream.Flush();
            s_Api.ReleaseMesh(handle);
        }

        internal static void UploadTexture(ulong handle, TexturePacket* texture)
        {
            if (!s_Ready) return;
            GfxStream.Flush();
            s_Api.UploadTexture(handle, texture);
        }

        internal static bool ImportTexture(ulong handle, string guid, out ImportedTextureInfo info)
        {
            info = default;
            if (!s_Ready) return false;
            GfxStream.Flush();
            var bytes = Encoding.UTF8.GetBytes(guid);
            fixed (byte* p = bytes)
            fixed (ImportedTextureInfo* i = &info)
                return s_Api.ImportTexture(handle, p, bytes.Length, i) == 0;
        }

        /// <summary>Imports a script's RGBA8 texels (rows bottom-up) with the request's settings
        /// under its <c>generated:</c> key and uploads them to the handle; throws with the native
        /// reason when the import fails.</summary>
        internal static ImportedTextureInfo GenerateTexture(ulong handle, string request, ReadOnlySpan<byte> texels)
        {
            if (!s_Ready) throw new InvalidOperationException("the native side is not connected");
            GfxStream.Flush();
            var bytes = Encoding.UTF8.GetBytes(request);
            ImportedTextureInfo info;
            NativeBuffer error = default;
            int status;
            fixed (byte* r = bytes)
            fixed (byte* t = texels)
                status = s_Api.GenerateTexture(handle, r, bytes.Length, t, texels.Length, &info, &error);
            try
            {
                if (status != 0)
                    throw new InvalidOperationException(error.Length == 0 ? "the texture could not be generated" : Encoding.UTF8.GetString(error.Data, (int)error.Length));
                return info;
            }
            finally { Free(error); }
        }

        internal static void ReleaseTexture(ulong handle)
        {
            if (!s_Ready || handle == 0) return;
            GfxStream.Flush();
            s_Api.ReleaseTexture(handle);
        }

        internal static void UpdateMaterial(ulong handle, MaterialPacket* material)
        {
            if (!s_Ready) return;
            GfxStream.Flush();
            s_Api.UpdateMaterial(handle, material);
        }

        internal static void ReleaseMaterial(ulong handle)
        {
            if (!s_Ready || handle == 0) return;
            GfxStream.Flush();
            s_Api.ReleaseMaterial(handle);
        }

        /// <summary>A glyph of a native font face; false when the face lacks it. The coverage
        /// (top row first) is null for an empty glyph.</summary>
        internal static bool FontGlyph(ulong font, uint codepoint, float size, int style, out GlyphInfo info, out byte[] coverage)
        {
            info = default;
            coverage = null;
            if (!s_Ready || font == 0) return false;
            NativeBuffer buffer;
            GlyphInfo glyph;
            int found = s_Api.FontGlyph(font, codepoint, size, style, &glyph, &buffer);
            try
            {
                info = glyph;
                if (buffer.Length > 0) coverage = new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).ToArray();
                return found != 0;
            }
            finally
            {
                Free(buffer);
            }
        }
        /// <summary>The glyph index of a code point in a native font face; 0 when it lacks it.</summary>
        internal static uint FontGlyphIndex(ulong font, uint codepoint) =>
            s_Ready && font != 0 ? s_Api.FontGlyphIndex(font, codepoint) : 0;

        /// <summary>A TextCore glyph of a native font face by index at a whole pixel size; false when
        /// the face cannot load it. Render mode 0 loads only its metrics with <paramref name="loadFlags"/>
        /// (FreeType's); a GlyphRenderMode renders it for an atlas, the pixels (top row first) null for
        /// an empty glyph; see <see cref="NativeApi.FontRenderGlyph"/>.</summary>
        internal static bool FontRenderGlyph(ulong font, uint glyph, int pixelSize, int loadFlags, int renderMode, int padding, out TextCoreGlyphInfo info, out byte[] pixels)
        {
            info = default;
            pixels = null;
            if (!s_Ready || font == 0) return false;
            NativeBuffer buffer;
            TextCoreGlyphInfo rendered;
            int found = s_Api.FontRenderGlyph(font, glyph, pixelSize, loadFlags, renderMode, padding, &rendered, &buffer);
            try
            {
                info = rendered;
                if (buffer.Length > 0) pixels = new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).ToArray();
                return found != 0;
            }
            finally
            {
                Free(buffer);
            }
        }

        /// <summary>Decodes image file bytes (PNG, JPG, TGA, ...) to RGBA8, rows bottom first.</summary>
        internal static bool DecodeImage(ReadOnlySpan<byte> bytes, out int width, out int height, out bool jpeg, out Color32[] pixels)
        {
            width = height = 0;
            jpeg = false;
            pixels = null;
            if (!s_Ready || bytes.Length == 0) return false;
            NativeBuffer buffer;
            int w, h, j, ok;
            fixed (byte* data = bytes)
                ok = s_Api.ImageDecode(data, bytes.Length, &w, &h, &j, &buffer);
            try
            {
                if (ok == 0 || buffer.Length != (long)w * h * 4) return false;
                pixels = new Color32[w * h];
                new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).CopyTo(MemoryMarshal.AsBytes(pixels.AsSpan()));
                width = w;
                height = h;
                jpeg = j != 0;
                return true;
            }
            finally
            {
                Free(buffer);
            }
        }

        /// <summary>Encodes RGBA8 (or float RGBA) pixels, rows bottom first: 0 PNG, 1 JPG, 2 TGA, 3 EXR.</summary>
        internal static byte[] EncodeImage<T>(int encoding, int quality, ReadOnlySpan<T> pixels, int width, int height) where T : unmanaged
        {
            if (!s_Ready) return null;
            bool isFloat = typeof(T) == typeof(float) || typeof(T) == typeof(Color);
            NativeBuffer buffer;
            int ok;
            fixed (T* data = pixels)
                ok = s_Api.ImageEncode(encoding, quality, (byte*)data, width, height, isFloat ? 1 : 0, &buffer);
            try
            {
                return ok != 0 && buffer.Length > 0 ? new ReadOnlySpan<byte>(buffer.Data, (int)buffer.Length).ToArray() : null;
            }
            finally
            {
                Free(buffer);
            }
        }

        /// <summary>The audio entries (valid once <see cref="IsReady"/>).</summary>
        internal static ref readonly NativeApi Api => ref s_Api;
    }
}
