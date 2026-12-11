// Phone-only services as the Editor on a desktop answers them: Handheld and iOS.Device report
// "no device" (vibration only logs, movies count as played, activity indicators and settings are
// ignored); the webcam and microphone see no capture devices.
using System;
using System.IO;

namespace UnityEngine
{
    [Unbound.EditorFaithful("measured: tests/projects/platform")]
    public partial class Handheld
    {
        internal static Action VibrateOverride;

        public static bool PlayFullScreenMovie(string path, Color bgColor, FullScreenMovieControlMode controlMode, FullScreenMovieScalingMode scalingMode) => true;
        public static bool PlayFullScreenMovie(string path, Color bgColor, FullScreenMovieControlMode controlMode) => true;
        public static bool PlayFullScreenMovie(string path, Color bgColor) => true;
        public static bool PlayFullScreenMovie(string path) => true;
        public static void Vibrate()
        {
            var cb = VibrateOverride;
            if (cb != null)
            {
                cb();
                return;
            }
            Debug.Log("iPhoneUtils.Vibrate()");
        }
        public static void SetActivityIndicatorStyle(iOS.ActivityIndicatorStyle style) { }
        public static void SetActivityIndicatorStyle(AndroidActivityIndicatorStyle style) { }
        public static int GetActivityIndicatorStyle() => -1;
        public static void StartActivityIndicator() { }
        public static void StopActivityIndicator() { }
        public static void ClearShaderCache() { }

        [Obsolete("Property Handheld.use32BitDisplayBuffer has been deprecated. Modifying it has no effect, use PlayerSettings instead.")]
        public static bool use32BitDisplayBuffer
        {
            get => true;
            set { }
        }
    }

    public partial struct WebCamDevice
    {
        internal string m_Name;
        internal string m_DepthCameraName;
        internal int m_Flags;
        internal WebCamKind m_Kind;
        internal Resolution[] m_Resolutions;

        public string name => m_Name;
        public bool isFrontFacing => (m_Flags & 1) != 0;
        public WebCamKind kind => m_Kind;
        public string depthCameraName => m_DepthCameraName == "" ? null : m_DepthCameraName;
        public bool isAutoFocusPointSupported => (m_Flags & 2) != 0;
        public Resolution[] availableResolutions => m_Resolutions;
    }

    [Unbound.EditorFaithful("measured: tests/projects/platform and tests/projects/webcamdefaults on a machine without a camera; Play and devices warn where one exists")]
    public sealed partial class WebCamTexture : Texture
    {
        const string NoCameraDeviceName = "no camera available.";
        static int s_VideoDeviceCheck; // 0 = unchecked, 1 = none, 2 = present

        string m_DeviceName;
        int m_RequestedWidth;
        int m_RequestedHeight;
        float m_RequestedFPS;
        Vector2? m_AutoFocusPoint;

        public WebCamTexture(string deviceName, int requestedWidth, int requestedHeight, int requestedFPS)
        {
            m_DeviceName = deviceName ?? "";
            m_RequestedWidth = requestedWidth;
            m_RequestedHeight = requestedHeight;
            m_RequestedFPS = requestedFPS;
            m_Width = m_Height = 16;
        }

        public WebCamTexture(string deviceName, int requestedWidth, int requestedHeight) : this(deviceName, requestedWidth, requestedHeight, 0) { }
        public WebCamTexture(string deviceName) : this(deviceName, 0, 0, 0) { }
        public WebCamTexture(int requestedWidth, int requestedHeight, int requestedFPS) : this("", requestedWidth, requestedHeight, requestedFPS) { }
        public WebCamTexture(int requestedWidth, int requestedHeight) : this("", requestedWidth, requestedHeight, 0) { }
        public WebCamTexture() : this("", 0, 0, 0) { }

        /// <summary>No capture device is listed, so there is nothing to start; on a machine that
        /// has a camera the Editor would stream from it, which Unbound does not do yet.</summary>
        public void Play()
        {
            ThrowIfDestroyed();
            if (HasVideoDevices()) Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.Play (camera capture)");
        }

        public void Pause() => ThrowIfDestroyed();
        public void Stop() => ThrowIfDestroyed();

        static bool HasVideoDevices()
        {
            int state = s_VideoDeviceCheck;
            if (state != 0) return state == 2;
            bool found = false;
            try
            {
                if (Directory.Exists("/dev"))
                {
                    using var enumerator = Directory.EnumerateFiles("/dev", "video*").GetEnumerator();
                    found = enumerator.MoveNext();
                }
            }
            catch (Exception) { found = false; }
            s_VideoDeviceCheck = found ? 2 : 1;
            return found;
        }

        public static WebCamDevice[] devices
        {
            get
            {
                if (HasVideoDevices()) Unbound.Runtime.Stubs.Ignored("WebCamTexture.devices", "lists no camera: camera capture is not supported yet");
                return Array.Empty<WebCamDevice>();
            }
        }

        internal override bool IsReadableOf()
        {
            ThrowIfDestroyed();
            return Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured ? true : base.IsReadableOf();
        }

        internal bool IsDataSrgb()
        {
            ThrowIfDestroyed();
            return true;
        }

        internal override Experimental.Rendering.GraphicsFormat GraphicsFormatOf()
        {
            ThrowIfNullArgument(this, "texture");
            return Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured
                ? Experimental.Rendering.GraphicsFormatUtility.Texture2DGraphicsFormat(
                    TextureFormat.ARGB32, QualitySettings.activeColorSpace == ColorSpace.Linear)
                : base.GraphicsFormatOf();
        }

        public bool isPlaying
        {
            get
            {
                ThrowIfDestroyed();
                return false;
            }
        }

        public string deviceName
        {
            get
            {
                ThrowIfDestroyed();
                if (!string.IsNullOrEmpty(m_DeviceName)) return m_DeviceName;
                if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured) return m_DeviceName ?? "";
                var list = devices;
                return list.Length > 0 ? list[0].name : NoCameraDeviceName;
            }
            set
            {
                ThrowIfDestroyed();
                m_DeviceName = value ?? "";
            }
        }

        public float requestedFPS { get { ThrowIfDestroyed(); return m_RequestedFPS; } set { ThrowIfDestroyed(); m_RequestedFPS = value; } }
        public int requestedWidth { get { ThrowIfDestroyed(); return m_RequestedWidth; } set { ThrowIfDestroyed(); m_RequestedWidth = value; } }
        public int requestedHeight { get { ThrowIfDestroyed(); return m_RequestedHeight; } set { ThrowIfDestroyed(); m_RequestedHeight = value; } }
        public int videoRotationAngle { get { ThrowIfDestroyed(); return 0; } }
        public bool videoVerticallyMirrored { get { ThrowIfDestroyed(); return false; } }
        public bool didUpdateThisFrame { get { ThrowIfDestroyed(); return false; } }

        internal Vector2 internalAutoFocusPoint
        {
            [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
            get
            {
                ThrowIfDestroyed();
                if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
                {
                    Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.internalAutoFocusPoint");
                    return default;
                }
                return new Vector2(-1f, -1f);
            }
            [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
            set
            {
                ThrowIfDestroyed();
                if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
                {
                    Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.internalAutoFocusPoint");
                }
            }
        }

        public Vector2? autoFocusPoint
        {
            get
            {
                ThrowIfDestroyed();
                if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured) return m_AutoFocusPoint;
                Vector2 p = internalAutoFocusPoint;
                return p.x < 0f ? null : p;
            }
            set
            {
                ThrowIfDestroyed();
                if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
                {
                    m_AutoFocusPoint = value;
                    return;
                }
                internalAutoFocusPoint = !value.HasValue ? new Vector2(-1f, -1f) : value.Value;
            }
        }

        public bool isDepth { get { ThrowIfDestroyed(); return false; } }

        [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
        public Color GetPixel(int x, int y)
        {
            ThrowIfDestroyed();
            if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
            {
                Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.GetPixel");
                return default;
            }
            return Color.black;
        }

        [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
        public Color[] GetPixels() => GetPixels(0, 0, width, height);

        [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
        public Color[] GetPixels(int x, int y, int blockWidth, int blockHeight)
        {
            ThrowIfDestroyed();
            if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
            {
                Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.GetPixels");
                return Array.Empty<Color>();
            }
            throw new ArgumentException($"WebCamTexture.GetPixels: webcam is not running. (Texture '{name}')");
        }

        [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
        public Color32[] GetPixels32() => GetPixels32(null);

        [Unbound.ImplementedIn(Unbound.Runtime.Compat.WebCamTextureDefaultsFamily)]
        public Color32[] GetPixels32(Color32[] colors)
        {
            ThrowIfDestroyed();
            if (!Unbound.Runtime.Compat.WebCamTextureDefaultsMeasured)
            {
                Unbound.Runtime.Stubs.NotImplemented("UnityEngine.WebCamTexture.GetPixels32");
                return Array.Empty<Color32>();
            }
            int required = m_Width * m_Height;
            if (colors != null && colors.Length < required)
                throw new ArgumentException($"WebCamTexture.GetPixels32: the size of data to be written is outside the target buffer bounds. (Texture '{name}')");
            throw new ArgumentException($"WebCamTexture.GetPixels32: webcam is not running. (Texture '{name}')");
        }
    }
}

namespace UnityEngine.iOS
{
    [Unbound.EditorFaithful("measured: tests/projects/platform")]
    public sealed partial class Device
    {
        static string s_SystemVersion = "";
        static DeviceGeneration s_Generation = DeviceGeneration.Unknown;
        static string s_VendorIdentifier = "";
        static bool s_LowPowerModeEnabled;
        static bool s_AdvertisingTrackingEnabled;
        static string s_AdvertisingIdentifier = "";
        static bool s_IosAppOnMac;
        static bool s_RunsOnSimulator;
        static bool s_HideHomeButton;
        static bool s_WantsSoftwareDimming;
        static SystemGestureDeferMode s_DeferSystemGesturesMode = SystemGestureDeferMode.None;

        internal static void ConfigureIos(
            string systemVersion,
            DeviceGeneration generation,
            string vendorIdentifier,
            bool lowPowerModeEnabled,
            bool iosAppOnMac,
            bool runsOnSimulator)
        {
            s_SystemVersion = systemVersion ?? "";
            s_Generation = generation;
            s_VendorIdentifier = vendorIdentifier ?? "";
            s_LowPowerModeEnabled = lowPowerModeEnabled;
            s_IosAppOnMac = iosAppOnMac;
            s_RunsOnSimulator = runsOnSimulator;
        }

        internal static void UpdateIosLowPowerMode(bool lowPowerModeEnabled)
        {
            s_LowPowerModeEnabled = lowPowerModeEnabled;
        }

        public static bool RequestStoreReview() => false;
        public static void SetNoBackupFlag(string path) { }
        public static void ResetNoBackupFlag(string path) { }
        public static bool hideHomeButton
        {
            get => OperatingSystem.IsIOS() && s_HideHomeButton;
            set { if (OperatingSystem.IsIOS()) s_HideHomeButton = value; }
        }
        public static bool wantsSoftwareDimming
        {
            get => OperatingSystem.IsIOS() && s_WantsSoftwareDimming;
            set { if (OperatingSystem.IsIOS()) s_WantsSoftwareDimming = value; }
        }
        public static SystemGestureDeferMode deferSystemGesturesMode
        {
            get => OperatingSystem.IsIOS() ? s_DeferSystemGesturesMode : SystemGestureDeferMode.None;
            set { if (OperatingSystem.IsIOS()) s_DeferSystemGesturesMode = value; }
        }
        public static string systemVersion => s_SystemVersion;
        public static DeviceGeneration generation => s_Generation;
        public static string vendorIdentifier => s_VendorIdentifier;
        public static bool lowPowerModeEnabled => s_LowPowerModeEnabled;
        public static bool advertisingTrackingEnabled => s_AdvertisingTrackingEnabled;
        public static string advertisingIdentifier => s_AdvertisingIdentifier;
        public static bool iosAppOnMac => s_IosAppOnMac;
        public static bool runsOnSimulator => s_RunsOnSimulator;
    }
}
