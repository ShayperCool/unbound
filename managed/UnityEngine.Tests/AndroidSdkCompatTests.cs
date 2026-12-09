using System;
using UnityEngine;
using Xunit;

namespace Unbound.Tests
{
    [Collection("Frames")]
    public class AndroidSdkCompatTests
    {
        sealed class MockConversionProxy : AndroidJavaProxy
        {
            public string LastMethod { get; private set; }
            public int CallCount { get; private set; }

            public MockConversionProxy() : base("com.example.IMockConversionData") { }

            public override IntPtr Invoke(string methodName, IntPtr javaArgs)
            {
                LastMethod = methodName;
                CallCount++;
                return IntPtr.Zero;
            }
        }

        sealed class MockSdkReceiver : MonoBehaviour
        {
            public string ReceivedPayload { get; private set; }

            void OnAdRevenuePaid(string payload)
            {
                ReceivedPayload = payload;
            }
        }

        [Fact]
        public void ProxyRegistry_DispatchesAndReleasesAndroidJavaProxy()
        {
            var proxy = new MockConversionProxy();
            long handle = AndroidProxyRegistry.Register(proxy);
            Assert.True(handle > 0);

            AndroidProxyRegistry.Invoke(handle, "onConversionDataSuccess", IntPtr.Zero);
            Assert.Equal("onConversionDataSuccess", proxy.LastMethod);
            Assert.Equal(1, proxy.CallCount);

            AndroidProxyRegistry.Release(handle);
            AndroidProxyRegistry.Invoke(handle, "onConversionDataFail", IntPtr.Zero);
            Assert.Equal(1, proxy.CallCount);
        }

        [Fact]
        public void UnitySendMessageBridge_DispatchesToMatchingGameObject()
        {
            var go = new GameObject("SdkBridgeReceiver");
            var receiver = go.AddComponent<MockSdkReceiver>();
            try
            {
                AndroidUnityMessageBridge.Dispatch("SdkBridgeReceiver", "OnAdRevenuePaid", "{\"usd\":0.05}");
                Assert.Equal("{\"usd\":0.05}", receiver.ReceivedPayload);

                // Missing GameObject is safely ignored (no throw).
                AndroidUnityMessageBridge.Dispatch("NoSuchGameObject", "OnAdRevenuePaid", "ignored");
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DesktopEditor_KeepsAndroidJniInactive()
        {
            if (!OperatingSystem.IsAndroid())
            {
                Assert.False(AndroidBridge.IsActive);
                Assert.Equal(IntPtr.Zero, AndroidJNI.GetJavaVM());
                Assert.Equal(string.Empty, AndroidJNI.GetStringUTFChars(IntPtr.Zero));
            }
        }
    }
}
