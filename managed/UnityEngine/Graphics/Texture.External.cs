using System;
using Unbound.Runtime;
using UnityEngine.Rendering;

namespace UnityEngine
{
    public partial class Texture
    {
        internal IntPtr m_ExternalTexture { get => m_BaseState.m_ExternalTexture; set => m_BaseState.m_ExternalTexture = value; }
        bool m_ExternalActive { get => m_BaseState.m_ExternalActive; set => m_BaseState.m_ExternalActive = value; }
        bool m_ExternalBound { get => m_BaseState.m_ExternalBound; set => m_BaseState.m_ExternalBound = value; }
        ExternalTextureInfo m_ExternalDescription { get => m_BaseState.m_ExternalDescription; set => m_BaseState.m_ExternalDescription = value; }
        internal bool IsExternalTexture => m_ExternalActive;

        internal void BindExternalTexture(IntPtr pointer, TextureFormat format, bool linear, int depth = 1)
        {
            m_ExternalActive = true;
            GfxStream.MarkExternalTextureCreated();
            m_ExternalTexture = pointer;
            m_ExternalDescription = new ExternalTextureInfo
            {
                Width = m_Width, Height = m_Height, Depth = depth, Format = (int)format,
                MipCount = mipmapCount, Dimension = (int)dimension, Linear = linear ? 1 : 0,
                Flags = Compat.RenderingMeasured ? ExternalTextureInfo.MeasuredDeviceLayout : 0,
            };
            m_ExternalBound = false;
            EnsureExternalUploaded();
            if (!m_ExternalBound) s_SyncEpoch++;
        }

        internal unsafe ulong EnsureExternalUploaded()
        {
            if (m_NativeHandle == 0) m_NativeHandle = RenderHandles.Next();
            var fn = Native.Api.ExternalTexture;
            if (m_ExternalBound || !Native.IsReady || fn == null) return m_NativeHandle;
            GfxStream.Flush();
            var description = m_ExternalDescription;
            var error = new NativeBuffer();
            m_ExternalBound = true;
            if (fn(m_NativeHandle, (ulong)m_ExternalTexture, &description, &error) != 0)
            {
                string reason = error.Length == 0 ? "unknown error" : System.Text.Encoding.UTF8.GetString(error.Data, (int)error.Length);
                Native.Free(error);
                Debug.LogError($"Unbound: the external texture {m_ExternalTexture} cannot be shown: {reason}");
                return m_NativeHandle;
            }
            EmitSamplingProperties();
            if (mipMapBias != 0f) EmitSamplerMetadata();
            return m_NativeHandle;
        }

        internal IntPtr ExternalNativePointer()
        {
            ulong handle = EnsureExternalUploaded();
            return !Native.IsReady || SystemInfo.graphicsDeviceType != GraphicsDeviceType.Vulkan
                ? m_ExternalTexture : NativePlugins.TexturePointer(handle, false);
        }

        internal void ClearExternalTexture()
        {
            m_ExternalActive = false;
            m_ExternalBound = false;
            m_ExternalTexture = IntPtr.Zero;
        }

        internal void CheckExternalCpu(string api, string type = null)
        {
            if (m_ExternalActive)
            {
                string member = type == null ? api : type + "." + api;
                throw new ArgumentException($"{member}: not allowed on native textures. (Texture '{name}')");
            }
        }
    }
}
