using System;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine.Rendering
{
    public static partial class AsyncGPUReadback
    {
        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(ComputeBuffer src)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(ComputeBuffer src, int size, int offset)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(GraphicsBuffer src)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(GraphicsBuffer src, int size, int offset)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex = 0)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex, TextureFormat dstFormat)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex, GraphicsFormat dstFormat)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, x, width, y, height, z, depth, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        public static Awaitable<AsyncGPUReadbackRequest> RequestAsync(Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat)
        {
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            Request(src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        static Awaitable<AsyncGPUReadbackRequest> RequestIntoAsyncUnmeasured(string key)
        {
            Stubs.NotImplemented(key);
            return default;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, ComputeBuffer src) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, ComputeBuffer src) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, ComputeBuffer src, int size, int offset) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, ComputeBuffer src, int size, int offset) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, GraphicsBuffer src) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, GraphicsBuffer src) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, GraphicsBuffer src, int size, int offset) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, GraphicsBuffer src, int size, int offset) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, size, offset, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, Texture src, int mipIndex = 0) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, mipIndex, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, Texture src, int mipIndex = 0) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, mipIndex, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, Texture src, int mipIndex, TextureFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, Texture src, int mipIndex, TextureFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, Texture src, int mipIndex, GraphicsFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, Texture src, int mipIndex, GraphicsFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, mipIndex, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, TextureFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeArrayAsync<T>(ref NativeArray<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeArrayAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeArray(ref output, src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }

        [Unbound.ImplementedIn(Compat.HdrReadbackSrpFamily)]
        public static Awaitable<AsyncGPUReadbackRequest> RequestIntoNativeSliceAsync<T>(ref NativeSlice<T> output, Texture src, int mipIndex, int x, int width, int y, int height, int z, int depth, GraphicsFormat dstFormat) where T : struct
        {
            if (!Compat.HdrReadbackSrpMeasured) return RequestIntoAsyncUnmeasured("UnityEngine.Rendering.AsyncGPUReadback.RequestIntoNativeSliceAsync");
            var awaitable = new Awaitable<AsyncGPUReadbackRequest>();
            RequestIntoNativeSlice(ref output, src, mipIndex, x, width, y, height, z, depth, dstFormat, awaitable.SetResult);
            return awaitable;
        }
    }
}
