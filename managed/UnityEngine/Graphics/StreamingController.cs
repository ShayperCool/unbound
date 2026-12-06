using System;
using Unbound.Runtime;

namespace UnityEngine
{
    /// <summary>
    /// Controls texture mipmap streaming for the <see cref="Camera"/> attached to the same
    /// <see cref="GameObject"/>: supplies a per-camera mipmap bias and optional camera preloading
    /// (matches the Unity 6000.0.71f1 Editor, tests/projects/mipstreaming).
    /// </summary>
    [ClassId(1542919678)]
    [global::UnityEngine.@RequireComponent(typeof(global::UnityEngine.Camera))]
    public partial class StreamingController : Behaviour
    {
        float m_StreamingMipmapBias;
        bool m_Preloading;
        float m_PreloadRemainingSeconds;
        bool m_ActivateCameraOnTimeout;
        Camera m_DisableCameraCuttingFrom;
        internal int m_StreamingControllerIndex = -1;

        public StreamingController()
        {
            if (!Compat.MipmapStreamingMeasured)
                Stubs.NotImplemented("UnityEngine.StreamingController.ctor");
        }

        public float streamingMipmapBias
        {
            get
            {
                if (!Compat.MipmapStreamingMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.StreamingController.streamingMipmapBias");
                    return default;
                }
                return m_StreamingMipmapBias;
            }
            set
            {
                if (!Compat.MipmapStreamingMeasured)
                {
                    Stubs.NotImplemented("UnityEngine.StreamingController.streamingMipmapBias");
                    return;
                }
                m_StreamingMipmapBias = value;
            }
        }

        public void SetPreloading(float timeoutSeconds = 0f, bool activateCameraOnTimeout = false, Camera disableCameraCuttingFrom = null)
        {
            if (!Compat.MipmapStreamingMeasured)
            {
                Stubs.NotImplemented("UnityEngine.StreamingController.SetPreloading");
                return;
            }
            m_Preloading = true;
            m_PreloadRemainingSeconds = timeoutSeconds;
            m_ActivateCameraOnTimeout = activateCameraOnTimeout;
            m_DisableCameraCuttingFrom = disableCameraCuttingFrom;
        }

        public void CancelPreloading()
        {
            if (!Compat.MipmapStreamingMeasured)
            {
                Stubs.NotImplemented("UnityEngine.StreamingController.CancelPreloading");
                return;
            }
            m_Preloading = false;
            m_PreloadRemainingSeconds = 0f;
            m_ActivateCameraOnTimeout = false;
            m_DisableCameraCuttingFrom = null;
        }

        public bool IsPreloading()
        {
            if (!Compat.MipmapStreamingMeasured)
            {
                Stubs.NotImplemented("UnityEngine.StreamingController.IsPreloading");
                return default;
            }
            return m_Preloading;
        }

        internal void TickPreloading(float deltaTime)
        {
            if (!m_Preloading || m_PreloadRemainingSeconds <= 0f) return;
            m_PreloadRemainingSeconds -= deltaTime;
            if (m_PreloadRemainingSeconds > 0f) return;

            bool activate = m_ActivateCameraOnTimeout;
            var disableFrom = m_DisableCameraCuttingFrom;
            CancelPreloading();
            if (activate && m_GameObject != null)
            {
                var camera = m_GameObject.GetComponent<Camera>();
                if (camera != null) camera.enabled = true;
                if (disableFrom != null && !disableFrom.m_Destroyed) disableFrom.enabled = false;
            }
        }

        internal override void CopyFrom(Component source, Func<Object, Object> remap)
        {
            base.CopyFrom(source, remap);
            if (source is StreamingController other)
                m_StreamingMipmapBias = other.m_StreamingMipmapBias;
        }

        internal override void ReadSerialized(YNode body, IReferenceResolver resolver)
        {
            base.ReadSerialized(body, resolver);
            m_StreamingMipmapBias = body.Float("m_StreamingMipmapBias");
        }

        internal override void OnEngineEnable()
        {
            base.OnEngineEnable();
            if (Compat.MipmapStreamingMeasured) StreamingManager.AddController(this);
        }

        internal override void OnEngineDisable()
        {
            if (Compat.MipmapStreamingMeasured) StreamingManager.RemoveController(this);
            base.OnEngineDisable();
        }

        internal override void OnEngineDestroy()
        {
            CancelPreloading();
            StreamingManager.RemoveController(this);
            base.OnEngineDestroy();
        }
    }
}
