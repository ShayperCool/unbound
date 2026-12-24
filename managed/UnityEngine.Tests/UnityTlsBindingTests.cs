using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using Unity.TLS.LowLevel;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The Unity TLS binding over Mbed TLS (native/unbound_tls.c): the answers
    /// tests/projects/unitytls records in the Editor, over in-memory pipes.</summary>
    [Collection("Serial")]
    public sealed unsafe class UnityTlsBindingTests
    {
        const string CaPem = @"-----BEGIN CERTIFICATE-----
MIIBbTCCARKgAwIBAgIULh+DNVc/aU1z88X76aL8/Rsp3K8wCgYIKoZIzj0EAwIw
GzEZMBcGA1UEAwwQVW5ib3VuZCBQcm9iZSBDQTAgFw0yNjExMjYxNzM0MzVaGA8y
MTI2MTEwMjE3MzQzNVowGzEZMBcGA1UEAwwQVW5ib3VuZCBQcm9iZSBDQTBZMBMG
ByqGSM49AgEGCCqGSM49AwEHA0IABC9clXzGP2SFtRGQ0bC7tU2xXyMkm9ArWJ5l
affez+H4AkXph6Z4SwwO65pTNUVCkkD8fMy5IWgg8VLdNrvzWJmjMjAwMB0GA1Ud
DgQWBBSqRyHpYzfC60yKMjz08XMRBH//WzAPBgNVHRMBAf8EBTADAQH/MAoGCCqG
SM49BAMCA0kAMEYCIQD0g9zMRrkLMgOh/XnPMOZ14W/1Zea6nVicAiqVuj8HXgIh
AOsAvJhp1LnewQ3WCFyi7ImD933AwNydgB8rexl4xB9/
-----END CERTIFICATE-----";
        const string ServerPem = @"-----BEGIN CERTIFICATE-----
MIIBVjCB/KADAgECAhQJLYKAcgYxOhBiz4Tkn2HjWQchdDAKBggqhkjOPQQDAjAb
MRkwFwYDVQQDDBBVbmJvdW5kIFByb2JlIENBMCAXDTI2MTEyNjE3MzQzNVoYDzIx
MjYxMTAyMTczNDM1WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIB
BggqhkjOPQMBBwNCAAT9ryvhwQLxMOi81HIbg+RLdYo/uK9+WRL6+hUTnvOA87vS
nSjQ9i77NgMHGXcrrndevfXcK2mvhYNqjN4MXe6WoyMwITAUBgNVHREEDTALggls
b2NhbGhvc3QwCQYDVR0TBAIwADAKBggqhkjOPQQDAgNJADBGAiEAx2FU2VuROU1V
nxsRcvOs3uJN+7bN9eN9kkc2oDz7slkCIQDHVyd5CPCCk2wAjPRDzKIG4TdqngUK
MZr2pXR7BFM9Cw==
-----END CERTIFICATE-----";
        const string ServerKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIPCWk9/l867Z5HhMfd68/qQ/OeZQALJnCZqXa1VSOSxJoAoGCCqGSM49
AwEHoUQDQgAE/a8r4cEC8TDovNRyG4PkS3WKP7ivflkS+voVE57zgPO70p0o0PYu
+zYDBxl3K653Xr313Ctpr4WDaozeDF3ulg==
-----END EC PRIVATE KEY-----";
        const string OtherCaPem = @"-----BEGIN CERTIFICATE-----
MIIBXDCCAQKgAwIBAgIUZSbCoMSuFHS9I3mRn6KdB2gi1Y0wCgYIKoZIzj0EAwIw
EzERMA8GA1UEAwwIT3RoZXIgQ0EwIBcNMjYxMTI2MTczNDM1WhgPMjEyNjExMDIx
NzM0MzVaMBMxETAPBgNVBAMMCE90aGVyIENBMFkwEwYHKoZIzj0CAQYIKoZIzj0D
AQcDQgAEdAeCLTkTyPf0CmNy6zlK0jCZRFemiyptZM9VdsxNFgtN14btMyt5DIy6
sIlBe4Jllu94KvxQfxcrM+jIYF7w5aMyMDAwHQYDVR0OBBYEFH+l20CfpIU96WNO
rgMiFhQPNKDNMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIhAJKj
Yw9/lfUAAH9G6yFFq+MFu8nHlfYVqEI0zigLYuz7AiBnnIeyviQS8FEZzYeAi6gB
5MDaH1S8yAr9uKkiD5uxtw==
-----END CERTIFICATE-----";
        const string TransportCaPem = @"-----BEGIN CERTIFICATE-----
MIIBkDCCATagAwIBAgIUPHhg4/Vh59lizyOvvLvKlugJxvcwCgYIKoZIzj0EAwIw
JTEjMCEGA1UEAwwaVW5ib3VuZCBUcmFuc3BvcnQgUHJvYmUgQ0EwIBcNMjUwMTAx
MDAwMDAwWhgPMjEyNTAxMDEwMDAwMDBaMCUxIzAhBgNVBAMMGlVuYm91bmQgVHJh
bnNwb3J0IFByb2JlIENBMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEiv2u06Rw
9XhO19LkpLLOhwMXMvYOqi5OT7rbjwY+pH80DHxOsMzxdMOYfOaMswdM1ec/yT+F
tjdPhGeNM/ycRKNCMEAwDwYDVR0TAQH/BAUwAwEB/zAOBgNVHQ8BAf8EBAMCAQYw
HQYDVR0OBBYEFGlpBvzc9PA0Tn/sHdHyPrGbVmuSMAoGCCqGSM49BAMCA0gAMEUC
IALvktA3sUD6B2zW+k0a9A6ecluXJoHVoPBKoPw8eBQPAiEAtG4vkjmVJykGK80X
lF47vsBS+eDRpd6k4OOUBz6Up6Y=
-----END CERTIFICATE-----";
        const string TransportServerPem = @"-----BEGIN CERTIFICATE-----
MIIBoTCCAUagAwIBAgIUEyVeQenXxLRN8OhhEZmo1zWi7EAwCgYIKoZIzj0EAwIw
JTEjMCEGA1UEAwwaVW5ib3VuZCBUcmFuc3BvcnQgUHJvYmUgQ0EwIBcNMjUwMTAx
MDAwMDAwWhgPMjEyNTAxMDEwMDAwMDBaMBQxEjAQBgNVBAMMCWxvY2FsaG9zdDBZ
MBMGByqGSM49AgEGCCqGSM49AwEHA0IABO5wcokc3Mvl7bv1GGPK3/ggbnXn/TcA
MHcVGFOGvuipztW0F5W/j6yXKtcxGXqKQSjf43Yix5kb+TLuugcBvPSjYzBhMAkG
A1UdEwQCMAAwFAYDVR0RBA0wC4IJbG9jYWxob3N0MB0GA1UdDgQWBBQPzxVhcIzy
UFyySy5L1tJKeegpTjAfBgNVHSMEGDAWgBRpaQb83PTwNE5/7B3R8j6xm1ZrkjAK
BggqhkjOPQQDAgNJADBGAiEA/eRW4EnLxCtjA9XSVl8pU6RKbrlz5R5VYNq3Sufa
oMUCIQCQcewMHAkb7RLV9iJmZRKMudLaauv9FadJ+RBYnvDCKg==
-----END CERTIFICATE-----";
        const string TransportServerKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIIPS60Yz1vD+L0ZA/ftLNmuWDNqzpafmDHHo1q25HuEEoAoGCCqGSM49
AwEHoUQDQgAE7nByiRzcy+Xtu/UYY8rf+CBudef9NwAwdxUYU4a+6KnO1bQXlb+P
rJcq1zEZeopBKN/jdiLHmRv5Mu66BwG89A==
-----END EC PRIVATE KEY-----";
        const string TransportClientPem = @"-----BEGIN CERTIFICATE-----
MIIBpTCCAUygAwIBAgIUEyVeQenXxLRN8OhhEZmo1zWi7EEwCgYIKoZIzj0EAwIw
JTEjMCEGA1UEAwwaVW5ib3VuZCBUcmFuc3BvcnQgUHJvYmUgQ0EwIBcNMjUwMTAx
MDAwMDAwWhgPMjEyNTAxMDEwMDAwMDBaMBcxFTATBgNVBAMMDHByb2JlLWNsaWVu
dDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABHJ3setnLxXOgubD6r4I71wy0HuI
wgCcqvTa4x8HHC8EyRlRKJPrGiVO5nVVp1U6cq95Wut2Asfh+fh/GtlkfnajZjBk
MAkGA1UdEwQCMAAwFwYDVR0RBBAwDoIMcHJvYmUtY2xpZW50MB0GA1UdDgQWBBT9
TVxscCEEB9ysIrTqwr6qEQkssDAfBgNVHSMEGDAWgBRpaQb83PTwNE5/7B3R8j6x
m1ZrkjAKBggqhkjOPQQDAgNHADBEAiBCUh6t+tPb7PAwuWu9IrUWj8wJbLtSl9lZ
w5iwOx5nQwIgcRE4XUZfS/CHc8njcLI4CUnEr6bAIL0Aj2+ssGRMdxs=
-----END CERTIFICATE-----";
        const string TransportClientKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIDjWy9Q2YIdUm/xwxERJa98HATtNnqnOnuDNOqPThYlcoAoGCCqGSM49
AwEHoUQDQgAEcnex62cvFc6C5sPqvgjvXDLQe4jCAJyq9NrjHwccLwTJGVEok+sa
JU7mdVWnVTpyr3la63YCx+H5+H8a2WR+dg==
-----END EC PRIVATE KEY-----";
        const string ExpiredServerPem = @"-----BEGIN CERTIFICATE-----
MIIBnTCCAUSgAwIBAgIUEyVeQenXxLRN8OhhEZmo1zWi7EIwCgYIKoZIzj0EAwIw
JTEjMCEGA1UEAwwaVW5ib3VuZCBUcmFuc3BvcnQgUHJvYmUgQ0EwHhcNMjAwMTAx
MDAwMDAwWhcNMjEwMTAxMDAwMDAwWjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTAT
BgcqhkjOPQIBBggqhkjOPQMBBwNCAASr7Au/T0i2HC8PkArBZJ9zOA2K7ubxAX2n
iXs+wt5BDt/nSbM0WoXPA4rZHTZtlfFHvEU1jci5qxBWwGiNP/XYo2MwYTAJBgNV
HRMEAjAAMBQGA1UdEQQNMAuCCWxvY2FsaG9zdDAdBgNVHQ4EFgQUHpOIN3yfxxwi
MXOcB9wgXuc9RvIwHwYDVR0jBBgwFoAUaWkG/Nz08DROf+wd0fI+sZtWa5IwCgYI
KoZIzj0EAwIDRwAwRAIgHi6QrSLnYIPiJbDIl+b3X6VBrnIhMP73Bqqq6JCzMh4C
IEMqesuAdDRbcx2QRptbnAWrz3wfme2CMgVWsHYVpwVL
-----END CERTIFICATE-----";
        const string ExpiredServerKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIFRzbaGCyVQouGBvUuDpR67En/FYNwEc/zuwcE3XjCSroAoGCCqGSM49
AwEHoUQDQgAEq+wLv09IthwvD5AKwWSfczgNiu7m8QF9p4l7PsLeQQ7f50mzNFqF
zwOK2R02bZXxR7xFNY3IuasQVsBojT/12A==
-----END EC PRIVATE KEY-----";

        static readonly object s_PipeLock = new();
        static readonly Dictionary<long, Queue<byte[]>> s_Inbound = new();

        static int s_Calls;

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int Send(IntPtr user, byte* data, UIntPtr length, uint status)
        {
            System.Threading.Interlocked.Increment(ref s_Calls);
            var bytes = new byte[(int)length];
            Marshal.Copy((IntPtr)data, bytes, 0, bytes.Length);
            lock (s_PipeLock)
            {
                if (!s_Inbound.TryGetValue((long)user ^ 1, out var queue)) return -0x7100;
                queue.Enqueue(bytes);
            }
            return bytes.Length;
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        static int Receive(IntPtr user, byte* data, UIntPtr length, uint status)
        {
            System.Threading.Interlocked.Increment(ref s_Calls);
            byte[] packet;
            int take;
            lock (s_PipeLock)
            {
                if (!s_Inbound.TryGetValue((long)user, out var queue)) return -0x7100;
                if (queue.Count == 0) return -0x6900;
                packet = queue.Dequeue();
                take = Math.Min(packet.Length, (int)length);
                if (take < packet.Length)
                {
                    var rest = new byte[packet.Length - take];
                    Array.Copy(packet, take, rest, 0, rest.Length);
                    var items = queue.ToArray();
                    queue.Clear();
                    queue.Enqueue(rest);
                    foreach (var item in items) queue.Enqueue(item);
                }
            }
            Marshal.Copy(packet, 0, (IntPtr)data, take);
            return take;
        }

        readonly List<GCHandle> pins = new();

        Binding.unitytls_dataRef Ref(string text)
        {
            var handle = GCHandle.Alloc(Encoding.ASCII.GetBytes(text), GCHandleType.Pinned);
            pins.Add(handle);
            return new Binding.unitytls_dataRef { dataPtr = (byte*)handle.AddrOfPinnedObject(), dataLen = (UIntPtr)((byte[])handle.Target).Length };
        }

        byte* Text(string text) => Ref(text + "\0").dataPtr;

        Binding.unitytls_client_config* Config(uint protocol, long id)
        {
            var config = (Binding.unitytls_client_config*)Marshal.AllocHGlobal(sizeof(Binding.unitytls_client_config));
            Binding.unitytls_client_init_config(config);
            config->transportProtocol = protocol;
            config->dataSendCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Send;
            config->dataReceiveCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Receive;
            config->transportUserData = (IntPtr)id;
            config->handshakeReturnsOnStep = 0;
            s_Inbound[id] = new Queue<byte[]>();
            return config;
        }

        static void Handshake(Binding.unitytls_client* client, Binding.unitytls_client* server)
        {
            for (int i = 0; i < 100; i++)
            {
                foreach (var side in new[] { (IntPtr)client, (IntPtr)server })
                {
                    uint state = Binding.unitytls_client_get_state((Binding.unitytls_client*)side);
                    if (state == Binding.UnityTLSClientState_Init || state == Binding.UnityTLSClientState_Handshake)
                        Binding.unitytls_client_handshake((Binding.unitytls_client*)side);
                }
            }
        }

        [Fact]
        public void TheStructuresAreTheBindingsSizes()
        {
            Assert.Equal(192, sizeof(Binding.unitytls_client_config));
            Assert.Equal(40, sizeof(Binding.unitytls_client));
        }

        [Fact]
        public void AConfigurationStartsWithTheBindingsDefaults()
        {
            var config = (Binding.unitytls_client_config*)Marshal.AllocHGlobal(sizeof(Binding.unitytls_client_config));
            try
            {
                new Span<byte>(config, sizeof(Binding.unitytls_client_config)).Fill(0xCD);
                Binding.unitytls_client_init_config(config);
                Assert.Equal(1u, config->clientAuth);
                Assert.Equal((uint)Binding.UnityTLSTransportProtocol_Datagram, config->transportProtocol);
                Assert.Equal(1, config->handshakeReturnsOnStep);
                Assert.Equal(1, config->handshakeReturnsIfWouldBlock);
                Assert.Equal(2u, config->tracelevel);
                Assert.Equal(1000u, config->ssl_handshake_timeout_min);
                Assert.Equal(60000u, config->ssl_handshake_timeout_max);
                Assert.Equal(0, config->mtu);
                Assert.True(config->caPEM.dataPtr == null && config->hostname == null && config->dataSendCB == IntPtr.Zero);
            }
            finally { Marshal.FreeHGlobal((IntPtr)config); }
        }

        void Scenario(uint protocol, string ca, string host, Action<IntPtr, IntPtr> check, bool serverCertificate = true)
        {
            var serverConfig = Config(protocol, 2);
            var clientConfig = Config(protocol, 3);
            if (serverCertificate)
            {
                serverConfig->serverPEM = Ref(ServerPem);
                serverConfig->privateKeyPEM = Ref(ServerKey);
            }
            if (ca != null) clientConfig->caPEM = Ref(ca);
            clientConfig->hostname = Text(host);
            var server = Binding.unitytls_client_create(Binding.UnityTLSRole_Server, serverConfig);
            var client = Binding.unitytls_client_create(Binding.UnityTLSRole_Client, clientConfig);
            try
            {
                Binding.unitytls_client_init(server);
                Binding.unitytls_client_init(client);
                check((IntPtr)client, (IntPtr)server);
            }
            finally
            {
                Binding.unitytls_client_destroy(client);
                Binding.unitytls_client_destroy(server);
                Marshal.FreeHGlobal((IntPtr)serverConfig);
                Marshal.FreeHGlobal((IntPtr)clientConfig);
                foreach (var pin in pins) pin.Free();
                pins.Clear();
            }
        }

        [Theory]
        [InlineData(0u)]
        [InlineData(1u)]
        public void ATrustedServerCompletesTheHandshakeAndEchoes(uint protocol)
        {
            Scenario(protocol, CaPem, "localhost", (c, s) =>
            {
                var client = (Binding.unitytls_client*)c;
                var server = (Binding.unitytls_client*)s;
                Handshake(client, server);
                Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(client));
                Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(server));
                Assert.Equal((uint)Binding.UNITYTLS_SSL_HANDSHAKE_OVER, Binding.unitytls_client_get_handshake_state(client));
                var message = Encoding.ASCII.GetBytes("hello server");
                fixed (byte* p = message)
                    Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_send_data(client, p, (UIntPtr)message.Length));
                var buffer = new byte[64];
                UIntPtr read;
                fixed (byte* p = buffer)
                {
                    Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_read_data(server, p, (UIntPtr)buffer.Length, &read));
                    Assert.Equal("hello server", Encoding.ASCII.GetString(buffer, 0, (int)read));
                    Assert.Equal((uint)Binding.UNITYTLS_USER_WOULD_BLOCK, Binding.unitytls_client_read_data(server, p, (UIntPtr)buffer.Length, &read));
                }
            });
        }

        [Fact]
        public void AnUntrustedOrMisnamedServerFailsWithTheVerificationFlags()
        {
            foreach (var (ca, host, flags) in new[] { (OtherCaPem, "localhost", 8ul), (CaPem, "example.com", 4ul), (null, "localhost", 8ul) })
                Scenario(1, ca, host, (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var server = (Binding.unitytls_client*)s;
                    Handshake(client, server);
                    ulong detail;
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                    Assert.Equal(flags, detail);
                    // The server saw no certificate verified: "not done".
                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(server, &detail));
                    Assert.Equal(0x80000000ul, detail);
                });
        }

        [Fact]
        public void ATransportWithoutUserDataFailsAtOnce()
        {
            Scenario(0, CaPem, "localhost", (c, s) =>
            {
                var client = (Binding.unitytls_client*)c;
                client->config->transportUserData = IntPtr.Zero;
                s_Calls = 0;
                Assert.Equal((uint)Binding.UNITYTLS_SSL_ERROR, Binding.unitytls_client_handshake(client));
                Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                // Its callbacks were not called.
                Assert.Equal(0, s_Calls);
            });
        }

        [Fact]
        public void AServerWithoutItsCertificateDoesNotStart()
        {
            Scenario(1, CaPem, "localhost", (c, s) =>
            {
                var server = (Binding.unitytls_client*)s;
                ulong detail;
                Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(server));
                Assert.Equal((uint)Binding.UNITYTLS_INVALID_ARGUMENT, Binding.unitytls_client_get_errorsState(server, &detail));
                Assert.Equal((uint)Binding.UNITYTLS_USER_WRITE_FAILED, Binding.unitytls_client_send_data(server, null, UIntPtr.Zero));
            }, serverCertificate: false);
        }

        [Fact]
        public void DatagramNullUserKeepsClientHelloStepUnderMeasuredRelease()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                Scenario(1, CaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    client->config->transportUserData = IntPtr.Zero;
                    Assert.Equal((uint)Binding.UNITYTLS_SSL_ERROR, Binding.unitytls_client_handshake(client));
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_SSL_HANDSHAKE_CLIENT_HELLO, Binding.unitytls_client_get_handshake_state(client));
                });
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Scenario(1, CaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    client->config->transportUserData = IntPtr.Zero;
                    Assert.Equal((uint)Binding.UNITYTLS_SSL_ERROR, Binding.unitytls_client_handshake(client));
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_SSL_HANDSHAKE_SERVER_HELLO, Binding.unitytls_client_get_handshake_state(client));
                });
            }
        }

        [Fact]
        public void HandshakeFailureResetsAndAllowsReentryUnderMeasuredRelease()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                Scenario(1, OtherCaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var server = (Binding.unitytls_client*)s;
                    Handshake(client, server);
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    // Re-entering handshake on a failed client resets back to Handshake and clears error state.
                    uint reentered = Binding.unitytls_client_handshake(client);
                    ulong detail;
                    Assert.Equal((uint)Binding.UNITYTLS_USER_WOULD_BLOCK, reentered);
                    Assert.Equal((uint)Binding.UnityTLSClientState_Handshake, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_get_errorsState(client, &detail));
                });
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Scenario(1, OtherCaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var server = (Binding.unitytls_client*)s;
                    Handshake(client, server);
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_INVALID_STATE, Binding.unitytls_client_handshake(client));
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                });
            }
        }

        [Theory]
        [InlineData(0u)]
        [InlineData(1u)]
        public void MutualTlsVerifiesClientHostnameUnderMeasuredRelease(uint protocol)
        {
            void RunMutual(string serverExpectedClientCn, bool expectSuccess, bool expectClientMessagingWithError)
            {
                var serverConfig = Config(protocol, 20);
                var clientConfig = Config(protocol, 21);
                serverConfig->serverPEM = Ref(TransportServerPem);
                serverConfig->privateKeyPEM = Ref(TransportServerKey);
                serverConfig->caPEM = Ref(TransportCaPem);
                serverConfig->clientAuth = (uint)Binding.UnityTLSClientAuth_Required;
                serverConfig->hostname = Text(serverExpectedClientCn);
                clientConfig->caPEM = Ref(TransportCaPem);
                clientConfig->serverPEM = Ref(TransportClientPem);
                clientConfig->privateKeyPEM = Ref(TransportClientKey);
                clientConfig->hostname = Text("localhost");
                var server = Binding.unitytls_client_create(Binding.UnityTLSRole_Server, serverConfig);
                var client = Binding.unitytls_client_create(Binding.UnityTLSRole_Client, clientConfig);
                try
                {
                    Assert.Equal(0, Binding.unitytls_client_init(server));
                    Assert.Equal(0, Binding.unitytls_client_init(client));
                    Handshake(client, server);
                    ulong serverDetail, clientDetail;
                    uint serverErr = Binding.unitytls_client_get_errorsState(server, &serverDetail);
                    uint clientErr = Binding.unitytls_client_get_errorsState(client, &clientDetail);
                    if (expectSuccess)
                    {
                        Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(server));
                        Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(client));
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, serverErr);
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, clientErr);
                    }
                    else
                    {
                        Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(server));
                        Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, serverErr);
                        Assert.Equal(4ul, serverDetail);
                        if (expectClientMessagingWithError)
                        {
                            Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(client));
                            Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, clientErr);
                            Assert.NotEqual(0ul, clientDetail);
                            // A subsequent read with no buffered data must fail immediately and preserve the error
                            // without restarting the handshake on the reset session.
                            s_Inbound[21].Clear();
                            var buf = new byte[32];
                            UIntPtr read;
                            fixed (byte* bp = buf)
                                Assert.Equal((uint)Binding.UNITYTLS_USER_READ_FAILED, Binding.unitytls_client_read_data(client, bp, (UIntPtr)buf.Length, &read));
                            ulong afterDetail;
                            Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(client));
                            Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &afterDetail));
                            Assert.Equal(clientDetail, afterDetail);
                        }
                    }
                }
                finally
                {
                    Binding.unitytls_client_destroy(client);
                    Binding.unitytls_client_destroy(server);
                    Marshal.FreeHGlobal((IntPtr)serverConfig);
                    Marshal.FreeHGlobal((IntPtr)clientConfig);
                    foreach (var pin in pins) pin.Free();
                    pins.Clear();
                }
            }

            using (TestRelease.Pin(TestRelease.Measured))
            {
                RunMutual("probe-client", expectSuccess: true, expectClientMessagingWithError: false);
                RunMutual("other-client", expectSuccess: false, expectClientMessagingWithError: true);
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                // Unmeasured family does not enforce server-side client hostname verification.
                RunMutual("other-client", expectSuccess: true, expectClientMessagingWithError: false);
            }
        }

        [Fact]
        public void CorruptStreamReadPersistsErrorStateUnderMeasuredRelease()
        {
            void Run(bool expectPersistedError)
            {
                Scenario(0, CaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var server = (Binding.unitytls_client*)s;
                    Handshake(client, server);
                    var msg = Encoding.ASCII.GetBytes("tampered payload");
                    fixed (byte* mp = msg)
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_send_data(client, mp, (UIntPtr)msg.Length));
                    var wire = s_Inbound[2].Dequeue();
                    wire[^1] ^= 0xFF;
                    s_Inbound[2].Enqueue(wire);
                    var buf = new byte[64];
                    UIntPtr read;
                    fixed (byte* bp = buf)
                        Assert.Equal((uint)Binding.UNITYTLS_USER_READ_FAILED, Binding.unitytls_client_read_data(server, bp, (UIntPtr)buf.Length, &read));
                    Assert.Equal(UIntPtr.Zero, read);
                    Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(server));
                    ulong detail;
                    uint err = Binding.unitytls_client_get_errorsState(server, &detail);
                    if (expectPersistedError)
                    {
                        Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, err);
                        Assert.NotEqual(0ul, detail);
                        // A follow-up read with empty inbound buffer must keep returning USER_READ_FAILED
                        // and preserve the persisted error rather than clearing it on WOULD_BLOCK.
                        fixed (byte* bp = buf)
                            Assert.Equal((uint)Binding.UNITYTLS_USER_READ_FAILED, Binding.unitytls_client_read_data(server, bp, (UIntPtr)buf.Length, &read));
                        ulong detail2;
                        Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(server, &detail2));
                        Assert.Equal(detail, detail2);
                    }
                    else
                    {
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, err);
                        fixed (byte* bp = buf)
                            Assert.Equal((uint)Binding.UNITYTLS_USER_WOULD_BLOCK, Binding.unitytls_client_read_data(server, bp, (UIntPtr)buf.Length, &read));
                    }
                });
            }

            using (TestRelease.Pin(TestRelease.Measured)) Run(expectPersistedError: true);
            using (TestRelease.Pin(TestRelease.Unmeasured)) Run(expectPersistedError: false);
        }

        [Fact]
        public void SetCookieInfoReturnsOneForServerAndZeroForClientUnderMeasuredRelease()
        {
            var peer = Encoding.ASCII.GetBytes("127.0.0.1:4242");
            using (TestRelease.Pin(TestRelease.Measured))
            {
                Scenario(1, CaPem, "localhost", (c, s) =>
                {
                    fixed (byte* p = peer)
                    {
                        Assert.Equal(1u, Binding.unitytls_client_set_cookie_info((Binding.unitytls_client*)s, p, peer.Length));
                        Assert.Equal(0u, Binding.unitytls_client_set_cookie_info((Binding.unitytls_client*)c, p, peer.Length));
                    }
                });
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Scenario(1, CaPem, "localhost", (c, s) =>
                {
                    fixed (byte* p = peer)
                    {
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_set_cookie_info((Binding.unitytls_client*)s, p, peer.Length));
                        Assert.Equal((uint)Binding.UNITYTLS_INVALID_ARGUMENT, Binding.unitytls_client_set_cookie_info((Binding.unitytls_client*)c, p, peer.Length));
                    }
                });
            }
        }

        [Fact]
        public void ExpiredServerCertificateFailsWithExpiredFlag()
        {
            var serverConfig = Config(0, 30);
            var clientConfig = Config(0, 31);
            serverConfig->serverPEM = Ref(ExpiredServerPem);
            serverConfig->privateKeyPEM = Ref(ExpiredServerKey);
            clientConfig->caPEM = Ref(TransportCaPem);
            clientConfig->hostname = Text("localhost");
            var server = Binding.unitytls_client_create(Binding.UnityTLSRole_Server, serverConfig);
            var client = Binding.unitytls_client_create(Binding.UnityTLSRole_Client, clientConfig);
            try
            {
                Assert.Equal(0, Binding.unitytls_client_init(server));
                Assert.Equal(0, Binding.unitytls_client_init(client));
                Handshake(client, server);
                ulong detail;
                Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                Assert.Equal(1ul, detail);
            }
            finally
            {
                Binding.unitytls_client_destroy(client);
                Binding.unitytls_client_destroy(server);
                Marshal.FreeHGlobal((IntPtr)serverConfig);
                Marshal.FreeHGlobal((IntPtr)clientConfig);
                foreach (var pin in pins) pin.Free();
                pins.Clear();
            }
        }

        [Fact]
        public void ClientSkipsPartialOwnCertOrKeyUnderMeasuredRelease()
        {
            void Check(bool onlyCert, bool expectIgnored)
            {
                var clientConfig = Config(0, 40);
                clientConfig->caPEM = Ref(TransportCaPem);
                clientConfig->hostname = Text("localhost");
                if (onlyCert) clientConfig->serverPEM = Ref(TransportClientPem.Replace("MII", "XXX"));
                else clientConfig->privateKeyPEM = Ref(TransportClientKey.Replace("MHc", "XXX"));
                var client = Binding.unitytls_client_create(Binding.UnityTLSRole_Client, clientConfig);
                try
                {
                    int initRet = Binding.unitytls_client_init(client);
                    ulong detail;
                    uint err = Binding.unitytls_client_get_errorsState(client, &detail);
                    if (expectIgnored)
                    {
                        Assert.Equal(0, initRet);
                        Assert.Equal((uint)Binding.UnityTLSClientState_Init, Binding.unitytls_client_get_state(client));
                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, err);
                    }
                    else
                    {
                        Assert.Equal((int)Binding.UNITYTLS_SSL_ERROR, initRet);
                        Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                        Assert.Equal((uint)Binding.UNITYTLS_INVALID_FORMAT, err);
                    }
                }
                finally
                {
                    Binding.unitytls_client_destroy(client);
                    Marshal.FreeHGlobal((IntPtr)clientConfig);
                    foreach (var pin in pins) pin.Free();
                    pins.Clear();
                }
            }

            using (TestRelease.Pin(TestRelease.Measured))
            {
                Check(onlyCert: true, expectIgnored: true);
                Check(onlyCert: false, expectIgnored: true);
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                Check(onlyCert: true, expectIgnored: false);
                Check(onlyCert: false, expectIgnored: false);
            }
        }

        [Fact]
        public void IoBeforeHandshakeSetsInvalidStateAndIoAfterFailPreservesErrorUnderMeasuredRelease()
        {
            void CheckBeforeHandshake(bool expectInvalidStateError)
            {
                Scenario(0, CaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var msg = Encoding.ASCII.GetBytes("x");
                    var buf = new byte[16];
                    UIntPtr read;
                    fixed (byte* mp = msg)
                        Assert.Equal((uint)Binding.UNITYTLS_USER_WRITE_FAILED, Binding.unitytls_client_send_data(client, mp, (UIntPtr)msg.Length));
                    ulong detail;
                    uint err = Binding.unitytls_client_get_errorsState(client, &detail);
                    Assert.Equal(expectInvalidStateError ? (uint)Binding.UNITYTLS_INVALID_STATE : (uint)Binding.UNITYTLS_SUCCESS, err);
                    Assert.Equal(0ul, detail);
                    fixed (byte* bp = buf)
                        Assert.Equal((uint)Binding.UNITYTLS_USER_READ_FAILED, Binding.unitytls_client_read_data(client, bp, (UIntPtr)buf.Length, &read));
                    err = Binding.unitytls_client_get_errorsState(client, &detail);
                    Assert.Equal(expectInvalidStateError ? (uint)Binding.UNITYTLS_INVALID_STATE : (uint)Binding.UNITYTLS_SUCCESS, err);
                    Assert.Equal(0ul, detail);
                });
            }

            void CheckAfterFail()
            {
                Scenario(0, OtherCaPem, "localhost", (c, s) =>
                {
                    var client = (Binding.unitytls_client*)c;
                    var server = (Binding.unitytls_client*)s;
                    Handshake(client, server);
                    ulong detail;
                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                    Assert.Equal(8ul, detail);
                    var msg = Encoding.ASCII.GetBytes("x");
                    var buf = new byte[16];
                    UIntPtr read;
                    fixed (byte* mp = msg)
                        Assert.Equal((uint)Binding.UNITYTLS_USER_WRITE_FAILED, Binding.unitytls_client_send_data(client, mp, (UIntPtr)msg.Length));
                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                    Assert.Equal(8ul, detail);
                    fixed (byte* bp = buf)
                        Assert.Equal((uint)Binding.UNITYTLS_USER_READ_FAILED, Binding.unitytls_client_read_data(client, bp, (UIntPtr)buf.Length, &read));
                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                    Assert.Equal(8ul, detail);
                });
            }

            using (TestRelease.Pin(TestRelease.Measured))
            {
                CheckBeforeHandshake(expectInvalidStateError: true);
                CheckAfterFail();
            }
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                CheckBeforeHandshake(expectInvalidStateError: false);
                CheckAfterFail();
            }
        }

        [Fact]
        public void ConcurrentTlsHandshakesCompleteWithoutCorruption()
        {
            const int Workers = 8;
            const int RoundsPerWorker = 4;
            var exceptions = new System.Collections.Concurrent.ConcurrentBag<Exception>();
            using var start = new System.Threading.Barrier(Workers);
            var threads = new System.Threading.Thread[Workers];
            for (int w = 0; w < Workers; w++)
            {
                int workerId = w;
                threads[w] = new System.Threading.Thread(() =>
                {
                    var localPins = new List<GCHandle>();
                    Binding.unitytls_dataRef LocalRef(string text)
                    {
                        var h = GCHandle.Alloc(Encoding.ASCII.GetBytes(text), GCHandleType.Pinned);
                        localPins.Add(h);
                        return new Binding.unitytls_dataRef
                        {
                            dataPtr = (byte*)h.AddrOfPinnedObject(),
                            dataLen = (UIntPtr)((byte[])h.Target).Length,
                        };
                    }
                    try
                    {
                        start.SignalAndWait();
                        for (int r = 0; r < RoundsPerWorker; r++)
                        {
                            long baseId = 200L + (workerId * 16L) + (r * 2L);
                            uint protocol = (uint)((workerId + r) & 1);
                            bool useSystemRoots = (r == RoundsPerWorker - 1);
                            var serverCfg = (Binding.unitytls_client_config*)Marshal.AllocHGlobal(sizeof(Binding.unitytls_client_config));
                            var clientCfg = (Binding.unitytls_client_config*)Marshal.AllocHGlobal(sizeof(Binding.unitytls_client_config));
                            Binding.unitytls_client* server = null;
                            Binding.unitytls_client* client = null;
                            try
                            {
                                Binding.unitytls_client_init_config(serverCfg);
                                Binding.unitytls_client_init_config(clientCfg);
                                serverCfg->transportProtocol = protocol;
                                clientCfg->transportProtocol = protocol;
                                serverCfg->dataSendCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Send;
                                serverCfg->dataReceiveCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Receive;
                                clientCfg->dataSendCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Send;
                                clientCfg->dataReceiveCB = (IntPtr)(delegate* unmanaged[Cdecl]<IntPtr, byte*, UIntPtr, uint, int>)&Receive;
                                serverCfg->transportUserData = (IntPtr)baseId;
                                clientCfg->transportUserData = (IntPtr)(baseId ^ 1);
                                serverCfg->handshakeReturnsOnStep = 0;
                                clientCfg->handshakeReturnsOnStep = 0;
                                serverCfg->serverPEM = LocalRef(ServerPem);
                                serverCfg->privateKeyPEM = LocalRef(ServerKey);
                                if (!useSystemRoots)
                                    clientCfg->caPEM = LocalRef(CaPem);
                                clientCfg->hostname = LocalRef("localhost\0").dataPtr;
                                lock (s_PipeLock)
                                {
                                    s_Inbound[baseId] = new Queue<byte[]>();
                                    s_Inbound[baseId ^ 1] = new Queue<byte[]>();
                                }
                                server = Binding.unitytls_client_create(Binding.UnityTLSRole_Server, serverCfg);
                                client = Binding.unitytls_client_create(Binding.UnityTLSRole_Client, clientCfg);
                                Assert.Equal(0, Binding.unitytls_client_init(server));
                                Assert.Equal(0, Binding.unitytls_client_init(client));
                                Handshake(client, server);
                                if (useSystemRoots)
                                {
                                    // Self-signed test cert must fail untrusted against shared s_system_roots without racing.
                                    ulong detail;
                                    Assert.Equal((uint)Binding.UnityTLSClientState_Fail, Binding.unitytls_client_get_state(client));
                                    Assert.Equal((uint)Binding.UNITYTLS_INTERNAL_ERROR, Binding.unitytls_client_get_errorsState(client, &detail));
                                    Assert.Equal(8ul, detail);
                                }
                                else
                                {
                                    Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(client));
                                    Assert.Equal((uint)Binding.UnityTLSClientState_Messaging, Binding.unitytls_client_get_state(server));
                                    string payload = $"worker-{workerId}-round-{r}";
                                    var msg = Encoding.ASCII.GetBytes(payload);
                                    fixed (byte* mp = msg)
                                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_send_data(client, mp, (UIntPtr)msg.Length));
                                    var buf = new byte[64];
                                    UIntPtr read;
                                    fixed (byte* bp = buf)
                                        Assert.Equal((uint)Binding.UNITYTLS_SUCCESS, Binding.unitytls_client_read_data(server, bp, (UIntPtr)buf.Length, &read));
                                    Assert.Equal(payload, Encoding.ASCII.GetString(buf, 0, (int)read));
                                }
                            }
                            finally
                            {
                                if (client != null) Binding.unitytls_client_destroy(client);
                                if (server != null) Binding.unitytls_client_destroy(server);
                                Marshal.FreeHGlobal((IntPtr)clientCfg);
                                Marshal.FreeHGlobal((IntPtr)serverCfg);
                                lock (s_PipeLock)
                                {
                                    s_Inbound.Remove(baseId);
                                    s_Inbound.Remove(baseId ^ 1);
                                }
                                foreach (var pin in localPins) pin.Free();
                                localPins.Clear();
                            }
                        }
                    }
                    catch (Exception ex)
                    {
                        exceptions.Add(ex);
                    }
                });
                threads[w].Start();
            }
            foreach (var t in threads) t.Join();
            Assert.Empty(exceptions);
        }
    }
}
