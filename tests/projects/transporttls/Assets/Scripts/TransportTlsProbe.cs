using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Unity.Collections;
using Unity.Networking.Transport;
using Unity.Networking.Transport.Error;
using Unity.Networking.Transport.TLS;
using UnityEngine;

/// <summary>
/// End-to-end Unity Transport (com.unity.transport 2.6.0) DTLS (UDP) and TLS (WebSocket/TCP)
/// loopback probe, plus targeted Unity.TLS.LowLevel.Binding edge-case controls exercised by
/// Transport's TLS/DTLS layers (mutual TLS client CN verification, expired certificates,
/// post-handshake read error state, and DTLS cookie info).
/// </summary>
public unsafe class TransportTlsProbe : MonoBehaviour
{
    const string Variable = "TRANSPORTTLS_OUT";
    static StreamWriter output;

    const string CaPem = @"-----BEGIN CERTIFICATE-----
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

    const string ServerPem = @"-----BEGIN CERTIFICATE-----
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

    const string ServerKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIIPS60Yz1vD+L0ZA/ftLNmuWDNqzpafmDHHo1q25HuEEoAoGCCqGSM49
AwEHoUQDQgAE7nByiRzcy+Xtu/UYY8rf+CBudef9NwAwdxUYU4a+6KnO1bQXlb+P
rJcq1zEZeopBKN/jdiLHmRv5Mu66BwG89A==
-----END EC PRIVATE KEY-----";

    const string ClientPem = @"-----BEGIN CERTIFICATE-----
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

    const string ClientKey = @"-----BEGIN EC PRIVATE KEY-----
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

    const string OtherCaPem = @"-----BEGIN CERTIFICATE-----
MIIBjTCCATKgAwIBAgIUYSHbytUeuDlbY1Tyr63op6zrhMQwCgYIKoZIzj0EAwIw
IzEhMB8GA1UEAwwYT3RoZXIgVHJhbnNwb3J0IFByb2JlIENBMCAXDTI1MDEwMTAw
MDAwMFoYDzIxMjUwMTAxMDAwMDAwWjAjMSEwHwYDVQQDDBhPdGhlciBUcmFuc3Bv
cnQgUHJvYmUgQ0EwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAASiQLPo77JDpu9u
jUmqVXju63PXfk3n06J73xDhB/0/qI3jRGZX9ejZEVxy+Te6sMkS7Dk1ebz7/dir
3Y0VY44Eo0IwQDAPBgNVHRMBAf8EBTADAQH/MA4GA1UdDwEB/wQEAwIBBjAdBgNV
HQ4EFgQUtptlr+1c4lYCJ+CKGgZH/7QKghwwCgYIKoZIzj0EAwIDSQAwRgIhANCR
K5yXwhYFw1GpWsOnenu99cOChzbu4aSpEKhhoZX0AiEAnpmUj13k7fvdCL8nRWHV
rJugP1oOyLIxCJPR7TZzp7s=
-----END CERTIFICATE-----";

    const string OtherClientPem = @"-----BEGIN CERTIFICATE-----
MIIBpTCCAUqgAwIBAgIUIat1twubLTHt6az6JZ73vwkyr6gwCgYIKoZIzj0EAwIw
IzEhMB8GA1UEAwwYT3RoZXIgVHJhbnNwb3J0IFByb2JlIENBMCAXDTI1MDEwMTAw
MDAwMFoYDzIxMjUwMTAxMDAwMDAwWjAXMRUwEwYDVQQDDAxwcm9iZS1jbGllbnQw
WTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARtZD/UP7ecoFo2KIdH1zdYbd2Lw+e5
PP4lAR6n7Wy2WHBCy86B5mrc0KjTVpf/l89KNuqLtDZQVEh+SjbBa0qTo2YwZDAJ
BgNVHRMEAjAAMBcGA1UdEQQQMA6CDHByb2JlLWNsaWVudDAdBgNVHQ4EFgQUTvxe
lMVlve37FijsM/3APYwIEZ0wHwYDVR0jBBgwFoAUtptlr+1c4lYCJ+CKGgZH/7QK
ghwwCgYIKoZIzj0EAwIDSQAwRgIhAK5SD1yGi2pMMY8U/d6ARYPBZa8XTpEd3Wad
L9V1kvjnAiEAyhYweABxKA1dbTJKbrptPLQWeS+TpYZC64q0/Zb7roI=
-----END CERTIFICATE-----";

    const string OtherClientKey = @"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIKCOXWi/nja4djkdUSivNKRH9PMPLXG/q6TAqJ3QO+5loAoGCCqGSM49
AwEHoUQDQgAEbWQ/1D+3nKBaNiiHR9c3WG3di8PnuTz+JQEep+1stlhwQsvOgeZq
3NCo01aX/5fPSjbqi7Q2UFRIfko2wWtKkw==
-----END EC PRIVATE KEY-----";

    static string Escape(string value) =>
        value.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    static void Row(string key, string value)
    {
        output.Write("{\"k\":\"" + key + "\",\"v\":\"" + Escape(value ?? "null") + "\"}\n");
        output.Flush();
    }

    static void Row(string key, bool value)
    {
        output.Write("{\"k\":\"" + key + "\",\"v\":" + (value ? "true" : "false") + "}\n");
        output.Flush();
    }

    static void Row(string key, long value)
    {
        output.Write("{\"k\":\"" + key + "\",\"v\":" + value.ToString(CultureInfo.InvariantCulture) + "}\n");
        output.Flush();
    }

    static string I(long v) => v.ToString(CultureInfo.InvariantCulture);

    static readonly object s_LogLock = new object();
    static readonly List<string> s_CapturedErrors = new List<string>();
    static bool s_CapturingErrors;

    static void OnLog(string condition, string stackTrace, LogType type)
    {
        if (type == LogType.Error || type == LogType.Exception)
        {
            lock (s_LogLock)
            {
                if (s_CapturingErrors) s_CapturedErrors.Add(condition);
            }
        }
    }

    static void BeginCaptureErrors()
    {
        lock (s_LogLock)
        {
            s_CapturedErrors.Clear();
            s_CapturingErrors = true;
        }
    }

    static List<string> EndCaptureErrors()
    {
        lock (s_LogLock)
        {
            s_CapturingErrors = false;
            return new List<string>(s_CapturedErrors);
        }
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("TransportTlsProbe").AddComponent<TransportTlsProbe>();
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        Application.logMessageReceivedThreaded += OnLog;
        StartCoroutine(RunAll());
    }

    IEnumerator RunAll()
    {
        try
        {
            yield return RunTransportProtocol("dtls", useWebSocket: false);
            yield return RunTransportProtocol("tls", useWebSocket: true);
            RunBindingControls();
        }
        finally
        {
            Application.logMessageReceivedThreaded -= OnLog;
            output.Write("{\"k\":\"complete\",\"v\":true}\n");
            output.Dispose();
#if UNITY_EDITOR
            UnityEditor.EditorApplication.Exit(0);
#else
            Application.Quit();
#endif
        }
    }

    static NetworkDriver CreateDriver(bool useWebSocket, ref NetworkSettings settings) =>
        useWebSocket
            ? NetworkDriver.Create(new WebSocketNetworkInterface(), settings)
            : NetworkDriver.Create(settings);

    static NetworkSettings BaseSettings(int connectTimeoutMs = 200, int maxConnectAttempts = 10, int disconnectTimeoutMs = 5000)
    {
        var settings = new NetworkSettings();
        settings.WithNetworkConfigParameters(
            connectTimeoutMS: connectTimeoutMs,
            maxConnectAttempts: maxConnectAttempts,
            disconnectTimeoutMS: disconnectTimeoutMs);
        return settings;
    }

    IEnumerator RunTransportProtocol(string proto, bool useWebSocket)
    {
        // 1. Valid trusted CA + matching CN: small, multi-packet burst, fragmented >MTU, client disconnect.
        yield return RunValidExchange(proto + ".valid", useWebSocket, serverInitiatesDisconnect: false, mutualTls: false, optionalNoCert: false);

        // 2. Server-initiated clean disconnect after exchange.
        yield return RunValidExchange(proto + ".serverDisconnect", useWebSocket, serverInitiatesDisconnect: true, mutualTls: false, optionalNoCert: false);

        // 3. Mutual TLS (clientAuth = Required) with valid client cert + matching clientName.
        yield return RunValidExchange(proto + ".mtls.valid", useWebSocket, serverInitiatesDisconnect: false, mutualTls: true, optionalNoCert: false);

        // 4. Mutual TLS (clientAuth = Optional) with client sending no cert.
        yield return RunValidExchange(proto + ".mtls.optionalNoCert", useWebSocket, serverInitiatesDisconnect: false, mutualTls: false, optionalNoCert: true);

        // 5. Mutual TLS failure: clientAuth = Required, client sends no cert.
        yield return RunFailureCase(proto + ".mtls.noClientCert", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey, CaPem, "probe-client", SecureClientAuthPolicy.Required),
            (ref NetworkSettings c) => c.WithSecureClientParameters(CaPem, "localhost"));

        // 6. Mutual TLS failure: clientAuth = Required, client cert CN does not match server's clientName.
        yield return RunFailureCase(proto + ".mtls.wrongClientCn", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey, CaPem, "other-client", SecureClientAuthPolicy.Required),
            (ref NetworkSettings c) => c.WithSecureClientParameters(ClientPem, ClientKey, CaPem, "localhost"));

        // 7. Mutual TLS failure: clientAuth = Required, client cert signed by untrusted CA.
        yield return RunFailureCase(proto + ".mtls.wrongClientCa", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey, CaPem, "probe-client", SecureClientAuthPolicy.Required),
            (ref NetworkSettings c) => c.WithSecureClientParameters(OtherClientPem, OtherClientKey, CaPem, "localhost"));

        // 8. Server CN mismatch.
        yield return RunFailureCase(proto + ".wrongCn", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey),
            (ref NetworkSettings c) => c.WithSecureClientParameters(CaPem, "example.com"));

        // 9. Wrong/untrusted CA.
        yield return RunFailureCase(proto + ".wrongCa", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey),
            (ref NetworkSettings c) => c.WithSecureClientParameters(OtherCaPem, "localhost"));

        // 10. No CA configured against private-CA server (verifies against system roots).
        yield return RunFailureCase(proto + ".noCa", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem, ServerKey),
            (ref NetworkSettings c) => c.WithSecureClientParameters("localhost"));

        // 11. Expired server certificate.
        yield return RunFailureCase(proto + ".expiredCert", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ExpiredServerPem, ExpiredServerKey),
            (ref NetworkSettings c) => c.WithSecureClientParameters(CaPem, "localhost"));

        // 12. Garbled/malformed server certificate PEM.
        yield return RunFailureCase(proto + ".garbledCert", useWebSocket,
            (ref NetworkSettings s) => s.WithSecureServerParameters(ServerPem.Replace("MII", "XXX"), ServerKey),
            (ref NetworkSettings c) => c.WithSecureClientParameters(CaPem, "localhost"),
            connectTimeoutMs: 80, maxConnectAttempts: 2);

        // 13. Handshake timeout against silent peer.
        yield return RunHandshakeTimeout(proto + ".handshakeTimeout", useWebSocket);
    }

    static uint PayloadChecksum(byte[] data, int offset, int length)
    {
        uint h = 2166136261u;
        for (int i = 0; i < length; i++)
        {
            h ^= data[offset + i];
            h *= 16777619u;
        }
        return h;
    }

    static byte[] MakePattern(int length, byte seed)
    {
        var buf = new byte[length];
        for (int i = 0; i < length; i++)
            buf[i] = (byte)((seed + i * 31 + (i >> 3)) & 0xFF);
        return buf;
    }

    IEnumerator RunValidExchange(string key, bool useWebSocket, bool serverInitiatesDisconnect, bool mutualTls, bool optionalNoCert)
    {
        var serverSettings = BaseSettings();
        var clientSettings = BaseSettings();
        if (mutualTls)
        {
            serverSettings.WithSecureServerParameters(ServerPem, ServerKey, CaPem, "probe-client", SecureClientAuthPolicy.Required);
            clientSettings.WithSecureClientParameters(ClientPem, ClientKey, CaPem, "localhost");
        }
        else if (optionalNoCert)
        {
            serverSettings.WithSecureServerParameters(ServerPem, ServerKey, CaPem, "probe-client", SecureClientAuthPolicy.Optional);
            clientSettings.WithSecureClientParameters(CaPem, "localhost");
        }
        else
        {
            serverSettings.WithSecureServerParameters(ServerPem, ServerKey);
            clientSettings.WithSecureClientParameters(CaPem, "localhost");
        }

        BeginCaptureErrors();
        var server = CreateDriver(useWebSocket, ref serverSettings);
        var client = CreateDriver(useWebSocket, ref clientSettings);
        serverSettings.Dispose();
        clientSettings.Dispose();

        // Reliable + Fragmentation pipeline for large (>MTU) and multi-packet transfer.
        var serverPipe = server.CreatePipeline(typeof(FragmentationPipelineStage), typeof(ReliableSequencedPipelineStage));
        var clientPipe = client.CreatePipeline(typeof(FragmentationPipelineStage), typeof(ReliableSequencedPipelineStage));

        int bindRes = server.Bind(NetworkEndpoint.LoopbackIpv4.WithPort(0));
        int listenRes = server.Listen();
        ushort port = server.GetLocalEndpoint().Port;
        var endpoint = NetworkEndpoint.LoopbackIpv4.WithPort(port);
        var conn = client.Connect(endpoint);

        NetworkConnection accepted = default;
        bool clientConnected = false;
        bool serverAccepted = false;
        bool sentMulti = false;
        bool serverGotSmall = false;
        bool clientGotSmall = false;
        string smallServerText = "";
        int smallServerNum = 0;
        string smallClientText = "";
        int smallClientNum = 0;

        const int BurstCount = 6;
        const int BurstSize = 180;
        const int LargeSize = 3000;
        var expectedBurst = new byte[BurstCount][];
        for (int b = 0; b < BurstCount; b++) expectedBurst[b] = MakePattern(BurstSize, (byte)(0x10 + b * 17));
        var expectedLarge = MakePattern(LargeSize, 0xA5);

        int serverBurstOk = 0;
        int clientBurstOk = 0;
        bool serverLargeOk = false;
        bool clientLargeOk = false;
        bool disconnectRequested = false;
        bool peerGotDisconnect = false;
        string peerDisconnectReason = "none";

        bool fullPayloadTest = key.EndsWith(".valid");

        for (int step = 0; step < 500 && !peerGotDisconnect; step++)
        {
            server.ScheduleUpdate().Complete();
            client.ScheduleUpdate().Complete();

            if (!accepted.IsCreated)
            {
                accepted = server.Accept();
                if (accepted.IsCreated) serverAccepted = true;
            }

            NetworkEvent.Type ev;
            while ((ev = client.PopEventForConnection(conn, out var reader)) != NetworkEvent.Type.Empty)
            {
                if (ev == NetworkEvent.Type.Connect)
                {
                    clientConnected = true;
                    // Send small message over default (unreliable) pipeline.
                    client.BeginSend(conn, out var w);
                    w.WriteByte(1);
                    w.WriteFixedString32("hello-server-small");
                    w.WriteInt(12345);
                    client.EndSend(w);
                }
                else if (ev == NetworkEvent.Type.Data)
                {
                    byte tag = reader.ReadByte();
                    if (tag == 1)
                    {
                        smallClientText = reader.ReadFixedString32().ToString();
                        smallClientNum = reader.ReadInt();
                        clientGotSmall = true;
                        if (fullPayloadTest && !sentMulti)
                        {
                            sentMulti = true;
                            for (int b = 0; b < BurstCount; b++)
                            {
                                client.BeginSend(clientPipe, conn, out var bw);
                                bw.WriteByte(2);
                                bw.WriteInt(b);
                                bw.WriteInt(BurstSize);
                                for (int k = 0; k < BurstSize; k++) bw.WriteByte(expectedBurst[b][k]);
                                client.EndSend(bw);
                            }
                            client.BeginSend(clientPipe, conn, out var lw);
                            lw.WriteByte(3);
                            lw.WriteInt(LargeSize);
                            for (int k = 0; k < LargeSize; k++) lw.WriteByte(expectedLarge[k]);
                            client.EndSend(lw);
                        }
                        else if (!fullPayloadTest && !disconnectRequested)
                        {
                            disconnectRequested = true;
                            if (serverInitiatesDisconnect) server.Disconnect(accepted);
                            else client.Disconnect(conn);
                        }
                    }
                    else if (tag == 2)
                    {
                        int idx = reader.ReadInt();
                        int len = reader.ReadInt();
                        var buf = new byte[len];
                        for (int k = 0; k < len; k++) buf[k] = reader.ReadByte();
                        if (idx >= 0 && idx < BurstCount && len == BurstSize &&
                            PayloadChecksum(buf, 0, len) == PayloadChecksum(expectedBurst[idx], 0, BurstSize))
                            clientBurstOk++;
                    }
                    else if (tag == 3)
                    {
                        int len = reader.ReadInt();
                        var buf = new byte[len];
                        for (int k = 0; k < len; k++) buf[k] = reader.ReadByte();
                        clientLargeOk = len == LargeSize &&
                            PayloadChecksum(buf, 0, len) == PayloadChecksum(expectedLarge, 0, LargeSize);
                    }

                    if (fullPayloadTest && clientBurstOk == BurstCount && clientLargeOk && !disconnectRequested)
                    {
                        disconnectRequested = true;
                        if (serverInitiatesDisconnect) server.Disconnect(accepted);
                        else client.Disconnect(conn);
                    }
                }
                else if (ev == NetworkEvent.Type.Disconnect)
                {
                    if (serverInitiatesDisconnect)
                    {
                        peerGotDisconnect = true;
                        peerDisconnectReason = ((DisconnectReason)reader.ReadByte()).ToString();
                    }
                }
            }

            if (accepted.IsCreated)
            {
                while ((ev = server.PopEventForConnection(accepted, out var reader)) != NetworkEvent.Type.Empty)
                {
                    if (ev == NetworkEvent.Type.Data)
                    {
                        byte tag = reader.ReadByte();
                        if (tag == 1)
                        {
                            smallServerText = reader.ReadFixedString32().ToString();
                            smallServerNum = reader.ReadInt();
                            serverGotSmall = true;
                            server.BeginSend(accepted, out var w);
                            w.WriteByte(1);
                            w.WriteFixedString32("hello-client-small");
                            w.WriteInt(67890);
                            server.EndSend(w);
                        }
                        else if (tag == 2)
                        {
                            int idx = reader.ReadInt();
                            int len = reader.ReadInt();
                            var buf = new byte[len];
                            for (int k = 0; k < len; k++) buf[k] = reader.ReadByte();
                            if (idx >= 0 && idx < BurstCount && len == BurstSize &&
                                PayloadChecksum(buf, 0, len) == PayloadChecksum(expectedBurst[idx], 0, BurstSize))
                                serverBurstOk++;
                            server.BeginSend(serverPipe, accepted, out var bw);
                            bw.WriteByte(2);
                            bw.WriteInt(idx);
                            bw.WriteInt(len);
                            for (int k = 0; k < len; k++) bw.WriteByte(buf[k]);
                            server.EndSend(bw);
                        }
                        else if (tag == 3)
                        {
                            int len = reader.ReadInt();
                            var buf = new byte[len];
                            for (int k = 0; k < len; k++) buf[k] = reader.ReadByte();
                            serverLargeOk = len == LargeSize &&
                                PayloadChecksum(buf, 0, len) == PayloadChecksum(expectedLarge, 0, LargeSize);
                            server.BeginSend(serverPipe, accepted, out var lw);
                            lw.WriteByte(3);
                            lw.WriteInt(len);
                            for (int k = 0; k < len; k++) lw.WriteByte(buf[k]);
                            server.EndSend(lw);
                        }
                    }
                    else if (ev == NetworkEvent.Type.Disconnect)
                    {
                        if (!serverInitiatesDisconnect)
                        {
                            peerGotDisconnect = true;
                            peerDisconnectReason = ((DisconnectReason)reader.ReadByte()).ToString();
                        }
                    }
                }
            }

            Thread.Sleep(2);
            yield return null;
        }

        client.Dispose();
        server.Dispose();
        var errors = EndCaptureErrors();

        Row(key + ".bind", bindRes);
        Row(key + ".listen", listenRes);
        Row(key + ".portNonZero", port > 0);
        Row(key + ".clientConnected", clientConnected);
        Row(key + ".serverAccepted", serverAccepted);
        Row(key + ".smallToServer", serverGotSmall ? smallServerText + ":" + I(smallServerNum) : "none");
        Row(key + ".smallToClient", clientGotSmall ? smallClientText + ":" + I(smallClientNum) : "none");
        if (fullPayloadTest)
        {
            Row(key + ".burstToServer", serverBurstOk);
            Row(key + ".burstToClient", clientBurstOk);
            Row(key + ".largeToServer", serverLargeOk);
            Row(key + ".largeToClient", clientLargeOk);
        }
        Row(key + ".peerDisconnected", peerGotDisconnect);
        Row(key + ".peerDisconnectReason", peerDisconnectReason);
        Row(key + ".errorCount", errors.Count);
    }

    delegate void ConfigureSettings(ref NetworkSettings settings);

    IEnumerator RunFailureCase(string key, bool useWebSocket, ConfigureSettings configureServer, ConfigureSettings configureClient,
        int connectTimeoutMs = 150, int maxConnectAttempts = 4)
    {
        var serverSettings = BaseSettings(connectTimeoutMs, maxConnectAttempts, 2000);
        var clientSettings = BaseSettings(connectTimeoutMs, maxConnectAttempts, 2000);
        configureServer(ref serverSettings);
        configureClient(ref clientSettings);

        BeginCaptureErrors();
        var server = CreateDriver(useWebSocket, ref serverSettings);
        var client = CreateDriver(useWebSocket, ref clientSettings);
        serverSettings.Dispose();
        clientSettings.Dispose();

        server.Bind(NetworkEndpoint.LoopbackIpv4.WithPort(0));
        server.Listen();
        var endpoint = NetworkEndpoint.LoopbackIpv4.WithPort(server.GetLocalEndpoint().Port);
        var conn = client.Connect(endpoint);

        bool clientConnected = false;
        bool serverAccepted = false;
        bool clientDisconnected = false;
        string clientDisconnectReason = "none";

        for (int step = 0; step < 300 && !clientDisconnected && !clientConnected; step++)
        {
            server.ScheduleUpdate().Complete();
            client.ScheduleUpdate().Complete();

            var accepted = server.Accept();
            if (accepted.IsCreated) serverAccepted = true;

            NetworkEvent.Type ev;
            while ((ev = client.PopEventForConnection(conn, out var reader)) != NetworkEvent.Type.Empty)
            {
                if (ev == NetworkEvent.Type.Connect) clientConnected = true;
                else if (ev == NetworkEvent.Type.Disconnect)
                {
                    clientDisconnected = true;
                    clientDisconnectReason = ((DisconnectReason)reader.ReadByte()).ToString();
                }
            }
            while (server.PopEvent(out _, out _) != NetworkEvent.Type.Empty) { }

            Thread.Sleep(5);
            yield return null;
        }

        // Pump a few extra updates so the server processes any pending alert/teardown deterministically.
        for (int extra = 0; extra < 10; extra++)
        {
            server.ScheduleUpdate().Complete();
            client.ScheduleUpdate().Complete();
            while (server.PopEvent(out _, out _) != NetworkEvent.Type.Empty) { }
            Thread.Sleep(2);
        }

        client.Dispose();
        server.Dispose();
        var errors = EndCaptureErrors();

        Row(key + ".clientConnected", clientConnected);
        Row(key + ".serverAccepted", serverAccepted);
        Row(key + ".clientDisconnected", clientDisconnected);
        Row(key + ".clientDisconnectReason", clientDisconnectReason);
        Row(key + ".loggedHandshakeError", errors.Any(e => e.Contains("handshake failed")));
    }

    IEnumerator RunHandshakeTimeout(string key, bool useWebSocket)
    {
        UdpClient silentUdp = null;
        TcpListener silentTcp = null;
        TcpClient acceptedTcp = null;
        ushort port;
        if (useWebSocket)
        {
            silentTcp = new TcpListener(IPAddress.Loopback, 0);
            silentTcp.Start();
            port = (ushort)((IPEndPoint)silentTcp.LocalEndpoint).Port;
        }
        else
        {
            silentUdp = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
            port = (ushort)((IPEndPoint)silentUdp.Client.LocalEndPoint).Port;
        }

        // Separate step 0 (SimpleConnectionLayer LastSendTime) from step 1 (TLSLayer LastHandshakeUpdate)
        // by 80ms with connectTimeoutMS=300, maxConnectAttempts=1, and pump at 5ms granularity so
        // SimpleConnectionLayer's MaxConnectionAttempts (300ms) always beats TLSLayer's half-open
        // timeout (~380ms) and DTLSLayer's half-open timeout (600ms) deterministically.
        var clientSettings = BaseSettings(connectTimeoutMs: 300, maxConnectAttempts: 1, disconnectTimeoutMs: 2000);
        clientSettings.WithSecureClientParameters(CaPem, "localhost");
        var client = CreateDriver(useWebSocket, ref clientSettings);
        clientSettings.Dispose();

        var conn = client.Connect(NetworkEndpoint.LoopbackIpv4.WithPort(port));
        bool clientConnected = false;
        bool clientDisconnected = false;
        string clientDisconnectReason = "none";

        for (int step = 0; step < 300 && !clientDisconnected && !clientConnected; step++)
        {
            if (silentTcp != null && acceptedTcp == null && silentTcp.Pending())
                acceptedTcp = silentTcp.AcceptTcpClient();
            client.ScheduleUpdate().Complete();
            NetworkEvent.Type ev;
            while ((ev = client.PopEventForConnection(conn, out var reader)) != NetworkEvent.Type.Empty)
            {
                if (ev == NetworkEvent.Type.Connect) clientConnected = true;
                else if (ev == NetworkEvent.Type.Disconnect)
                {
                    clientDisconnected = true;
                    clientDisconnectReason = ((DisconnectReason)reader.ReadByte()).ToString();
                }
            }
            if (!clientDisconnected && !clientConnected)
                Thread.Sleep(step == 0 ? 80 : 5);
        }
        yield return null;

        client.Dispose();
        acceptedTcp?.Dispose();
        silentTcp?.Stop();
        silentUdp?.Dispose();

        Row(key + ".clientConnected", clientConnected);
        Row(key + ".clientDisconnected", clientDisconnected);
        Row(key + ".clientDisconnectReason", clientDisconnectReason);
    }

    // ------------------------------------------------------------------ Low-level Unity.TLS.LowLevel.Binding controls
    static Type s_BindingType, s_ConfigType, s_ClientType, s_DataRefType;
    static readonly Dictionary<string, System.Reflection.Emit.DynamicMethod> s_Thunks = new Dictionary<string, System.Reflection.Emit.DynamicMethod>();
    static readonly Dictionary<long, Queue<byte[]>> s_Inbound = new Dictionary<long, Queue<byte[]>>();
    static readonly Dictionary<long, bool> s_Datagram = new Dictionary<long, bool>();
    static readonly List<object> s_Keep = new List<object>();
    static readonly List<GCHandle> s_Pins = new List<GCHandle>();

    static object Call(string name, params object[] args)
    {
        if (!s_Thunks.TryGetValue(name, out var thunk))
        {
            var m = s_BindingType.GetMethod(name, BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic);
            var parameters = m.GetParameters().Select(p => p.ParameterType.IsPointer ? typeof(IntPtr) : p.ParameterType).ToArray();
            var ret = m.ReturnType.IsPointer ? typeof(IntPtr) : m.ReturnType;
            thunk = new System.Reflection.Emit.DynamicMethod("t_" + name, ret, parameters, typeof(TransportTlsProbe).Module, true);
            var il = thunk.GetILGenerator();
            for (short i = 0; i < parameters.Length; i++) il.Emit(System.Reflection.Emit.OpCodes.Ldarg, i);
            il.Emit(System.Reflection.Emit.OpCodes.Call, m);
            il.Emit(System.Reflection.Emit.OpCodes.Ret);
            s_Thunks[name] = thunk;
        }
        return thunk.Invoke(null, args);
    }

    static uint U(object o) => Convert.ToUInt32(o);

    static int PipeSend(IntPtr user, byte* data, UIntPtr length, uint status)
    {
        long side = (long)user;
        var bytes = new byte[(int)length.ToUInt32()];
        Marshal.Copy((IntPtr)data, bytes, 0, bytes.Length);
        s_Inbound[side ^ 1].Enqueue(bytes);
        return bytes.Length;
    }

    static int PipeRecv(IntPtr user, byte* data, UIntPtr length, uint status)
    {
        long side = (long)user;
        var q = s_Inbound[side];
        if (q.Count == 0) return -0x6900;
        var pkt = q.Peek();
        int take = Math.Min(pkt.Length, (int)length.ToUInt32());
        Marshal.Copy(pkt, 0, (IntPtr)data, take);
        if (s_Datagram[side] || take == pkt.Length) q.Dequeue();
        else
        {
            q.Dequeue();
            var rest = new byte[pkt.Length - take];
            Array.Copy(pkt, take, rest, 0, rest.Length);
            var items = q.ToArray();
            q.Clear();
            q.Enqueue(rest);
            foreach (var it in items) q.Enqueue(it);
        }
        return take;
    }

    static IntPtr MakeCallback(string delegateName, string method)
    {
        var t = s_BindingType.GetNestedType(delegateName, BindingFlags.Public | BindingFlags.NonPublic);
        var d = Delegate.CreateDelegate(t, typeof(TransportTlsProbe).GetMethod(method, BindingFlags.Static | BindingFlags.NonPublic));
        s_Keep.Add(d);
        return Marshal.GetFunctionPointerForDelegate(d);
    }

    static IntPtr Pin(byte[] b)
    {
        var h = GCHandle.Alloc(b, GCHandleType.Pinned);
        s_Pins.Add(h);
        return h.AddrOfPinnedObject();
    }

    static int Off(string field) => (int)Marshal.OffsetOf(s_ConfigType, field);

    static void SetRef(IntPtr cfg, string field, string text)
    {
        var bytes = Encoding.ASCII.GetBytes(text);
        int at = Off(field);
        Marshal.WriteIntPtr(cfg, at + (int)Marshal.OffsetOf(s_DataRefType, "dataPtr"), Pin(bytes));
        Marshal.WriteIntPtr(cfg, at + (int)Marshal.OffsetOf(s_DataRefType, "dataLen"), (IntPtr)bytes.Length);
    }

    static IntPtr MakeSide(uint role, bool datagram, long id, Action<IntPtr> configure)
    {
        var cfg = Marshal.AllocHGlobal(Marshal.SizeOf(s_ConfigType));
        for (int i = 0; i < Marshal.SizeOf(s_ConfigType); i++) Marshal.WriteByte(cfg, i, 0);
        Call("unitytls_client_init_config", cfg);
        Marshal.WriteInt32(cfg, Off("transportProtocol"), datagram ? 1 : 0);
        Marshal.WriteIntPtr(cfg, Off("dataSendCB"), MakeCallback("unitytls_client_data_send_callback", nameof(PipeSend)));
        Marshal.WriteIntPtr(cfg, Off("dataReceiveCB"), MakeCallback("unitytls_client_data_receive_callback", nameof(PipeRecv)));
        Marshal.WriteIntPtr(cfg, Off("transportUserData"), (IntPtr)id);
        Marshal.WriteInt32(cfg, Off("handshakeReturnsOnStep"), 0);
        configure(cfg);
        s_Inbound[id] = new Queue<byte[]>();
        s_Datagram[id] = datagram;
        var cli = (IntPtr)Call("unitytls_client_create", role, cfg);
        Call("unitytls_client_init", cli);
        return cli;
    }

    static string ErrState(IntPtr cli)
    {
        ulong reserved = 0;
        uint code = U(Call("unitytls_client_get_errorsState", cli, (IntPtr)(&reserved)));
        return I(code) + "/" + I((long)reserved);
    }

    static void PumpHandshake(IntPtr cl, IntPtr sv)
    {
        for (int i = 0; i < 64; i++)
        {
            foreach (var side in new[] { cl, sv })
            {
                uint st = U(Call("unitytls_client_get_state", side));
                if (st == 1 || st == 2) Call("unitytls_client_handshake", side);
            }
            if (U(Call("unitytls_client_get_state", cl)) >= 3 && U(Call("unitytls_client_get_state", sv)) >= 3) break;
        }
    }

    static void RunBindingControls()
    {
        s_BindingType = Type.GetType("Unity.TLS.LowLevel.Binding, UnityEngine.TLSModule");
        s_ConfigType = s_BindingType.GetNestedType("unitytls_client_config", BindingFlags.Public | BindingFlags.NonPublic);
        s_ClientType = s_BindingType.GetNestedType("unitytls_client", BindingFlags.Public | BindingFlags.NonPublic);
        s_DataRefType = s_BindingType.GetNestedType("unitytls_dataRef", BindingFlags.Public | BindingFlags.NonPublic);

        foreach (bool datagram in new[] { false, true })
        {
            string p = datagram ? "binding.dtls" : "binding.tls";

            // Expired server cert verification flags + I/O after handshake failure.
            {
                var sv = MakeSide(1, datagram, 10, c => { SetRef(c, "serverPEM", ExpiredServerPem); SetRef(c, "privateKeyPEM", ExpiredServerKey); });
                var cl = MakeSide(2, datagram, 11, c => { SetRef(c, "caPEM", CaPem); Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0"))); });
                PumpHandshake(cl, sv);
                Row(p + ".expired.client.state", U(Call("unitytls_client_get_state", cl)));
                Row(p + ".expired.client.errors", ErrState(cl));
                if (!datagram)
                {
                    var probeMsg = Encoding.ASCII.GetBytes("x");
                    var probeBuf = new byte[16];
                    UIntPtr nread = UIntPtr.Zero;
                    uint sendRet, readRet;
                    fixed (byte* mp = probeMsg) sendRet = U(Call("unitytls_client_send_data", cl, (IntPtr)mp, (UIntPtr)probeMsg.Length));
                    Row(p + ".ioAfterFail.sendRet", sendRet);
                    Row(p + ".ioAfterFail.sendState", U(Call("unitytls_client_get_state", cl)));
                    Row(p + ".ioAfterFail.sendErrors", ErrState(cl));
                    fixed (byte* bp = probeBuf) readRet = U(Call("unitytls_client_read_data", cl, (IntPtr)bp, (UIntPtr)probeBuf.Length, (IntPtr)(&nread)));
                    Row(p + ".ioAfterFail.readRet", readRet);
                    Row(p + ".ioAfterFail.readState", U(Call("unitytls_client_get_state", cl)));
                    Row(p + ".ioAfterFail.readErrors", ErrState(cl));
                }
                Call("unitytls_client_destroy", cl);
                Call("unitytls_client_destroy", sv);
            }

            // Mutual TLS: wrong client CN verified on server + client state and read after fatal alert.
            {
                var sv = MakeSide(1, datagram, 12, c =>
                {
                    SetRef(c, "serverPEM", ServerPem); SetRef(c, "privateKeyPEM", ServerKey);
                    SetRef(c, "caPEM", CaPem);
                    Marshal.WriteInt32(c, Off("clientAuth"), 2);
                    Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("other-client\0")));
                });
                var cl = MakeSide(2, datagram, 13, c =>
                {
                    SetRef(c, "caPEM", CaPem);
                    SetRef(c, "serverPEM", ClientPem); SetRef(c, "privateKeyPEM", ClientKey);
                    Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0")));
                });
                PumpHandshake(cl, sv);
                Row(p + ".mtls.wrongClientCn.server.state", U(Call("unitytls_client_get_state", sv)));
                Row(p + ".mtls.wrongClientCn.server.errors", ErrState(sv));
                ulong clReserved = 0;
                uint clErrCode = U(Call("unitytls_client_get_errorsState", cl, (IntPtr)(&clReserved)));
                Row(p + ".mtls.wrongClientCn.client.state", U(Call("unitytls_client_get_state", cl)));
                Row(p + ".mtls.wrongClientCn.client.errorCode", clErrCode);
                Row(p + ".mtls.wrongClientCn.client.errorDetailNonZero", clReserved != 0);
                s_Inbound[13].Clear();
                var afterBuf = new byte[64];
                UIntPtr afterRead = UIntPtr.Zero;
                uint afterRet;
                fixed (byte* bp = afterBuf) afterRet = U(Call("unitytls_client_read_data", cl, (IntPtr)bp, (UIntPtr)afterBuf.Length, (IntPtr)(&afterRead)));
                ulong afterReserved = 0;
                uint afterErrCode = U(Call("unitytls_client_get_errorsState", cl, (IntPtr)(&afterReserved)));
                Row(p + ".mtls.wrongClientCn.client.readAfter.ret", afterRet);
                Row(p + ".mtls.wrongClientCn.client.readAfter.state", U(Call("unitytls_client_get_state", cl)));
                Row(p + ".mtls.wrongClientCn.client.readAfter.errorCode", afterErrCode);
                Row(p + ".mtls.wrongClientCn.client.readAfter.errorDetailNonZero", afterReserved != 0);
                Call("unitytls_client_destroy", cl);
                Call("unitytls_client_destroy", sv);
            }

            // Post-handshake corrupt ciphertext read: error state persists for TLSLayer.CheckForFailedClient,
            // including across a subsequent read with no buffered data.
            {
                var sv = MakeSide(1, datagram, 14, c => { SetRef(c, "serverPEM", ServerPem); SetRef(c, "privateKeyPEM", ServerKey); });
                var cl = MakeSide(2, datagram, 15, c => { SetRef(c, "caPEM", CaPem); Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0"))); });
                PumpHandshake(cl, sv);
                // Send one valid encrypted packet, then corrupt its ciphertext payload before server reads it.
                var msg = Encoding.ASCII.GetBytes("tamper-test-payload");
                fixed (byte* mp = msg) Call("unitytls_client_send_data", cl, (IntPtr)mp, (UIntPtr)msg.Length);
                var wire = s_Inbound[14].Dequeue();
                wire[wire.Length - 1] ^= 0xFF;
                s_Inbound[14].Enqueue(wire);
                var buf = new byte[128];
                UIntPtr nread = UIntPtr.Zero;
                uint r;
                fixed (byte* bp = buf) r = U(Call("unitytls_client_read_data", sv, (IntPtr)bp, (UIntPtr)buf.Length, (IntPtr)(&nread)));
                ulong reserved = 0;
                uint errCode = U(Call("unitytls_client_get_errorsState", sv, (IntPtr)(&reserved)));
                Row(p + ".corruptRead.ret", r);
                Row(p + ".corruptRead.bytesRead", (long)nread.ToUInt64());
                Row(p + ".corruptRead.state", U(Call("unitytls_client_get_state", sv)));
                Row(p + ".corruptRead.errorCode", errCode);
                Row(p + ".corruptRead.errorDetailNonZero", reserved != 0);
                UIntPtr nread2 = UIntPtr.Zero;
                uint r2;
                fixed (byte* bp = buf) r2 = U(Call("unitytls_client_read_data", sv, (IntPtr)bp, (UIntPtr)buf.Length, (IntPtr)(&nread2)));
                ulong reserved2 = 0;
                uint errCode2 = U(Call("unitytls_client_get_errorsState", sv, (IntPtr)(&reserved2)));
                Row(p + ".corruptRead.readAfter.ret", r2);
                Row(p + ".corruptRead.readAfter.state", U(Call("unitytls_client_get_state", sv)));
                Row(p + ".corruptRead.readAfter.errorCode", errCode2);
                Row(p + ".corruptRead.readAfter.errorDetailNonZero", reserved2 != 0);
                Call("unitytls_client_destroy", cl);
                Call("unitytls_client_destroy", sv);
            }
        }

        // Client with only serverPEM or only privateKeyPEM (garbled to show whether init parses it).
        {
            var onlyCert = MakeSide(2, false, 18, c =>
            {
                SetRef(c, "caPEM", CaPem);
                SetRef(c, "serverPEM", ClientPem.Replace("MII", "XXX"));
                Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0")));
            });
            Row("binding.tls.partialClientCert.state", U(Call("unitytls_client_get_state", onlyCert)));
            Row("binding.tls.partialClientCert.errors", ErrState(onlyCert));
            Call("unitytls_client_destroy", onlyCert);

            var onlyKey = MakeSide(2, false, 19, c =>
            {
                SetRef(c, "caPEM", CaPem);
                SetRef(c, "privateKeyPEM", ClientKey.Replace("MHc", "XXX"));
                Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0")));
            });
            Row("binding.tls.partialClientKey.state", U(Call("unitytls_client_get_state", onlyKey)));
            Row("binding.tls.partialClientKey.errors", ErrState(onlyKey));
            Call("unitytls_client_destroy", onlyKey);
        }

        // I/O calls before handshake (STATE_INIT).
        {
            var cl = MakeSide(2, false, 20, c =>
            {
                SetRef(c, "caPEM", CaPem);
                Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0")));
            });
            var probeMsg = Encoding.ASCII.GetBytes("x");
            var probeBuf = new byte[16];
            UIntPtr nread = UIntPtr.Zero;
            uint sendRet, readRet;
            fixed (byte* mp = probeMsg) sendRet = U(Call("unitytls_client_send_data", cl, (IntPtr)mp, (UIntPtr)probeMsg.Length));
            Row("binding.tls.ioBeforeHandshake.sendRet", sendRet);
            Row("binding.tls.ioBeforeHandshake.sendState", U(Call("unitytls_client_get_state", cl)));
            Row("binding.tls.ioBeforeHandshake.sendErrors", ErrState(cl));
            fixed (byte* bp = probeBuf) readRet = U(Call("unitytls_client_read_data", cl, (IntPtr)bp, (UIntPtr)probeBuf.Length, (IntPtr)(&nread)));
            Row("binding.tls.ioBeforeHandshake.readRet", readRet);
            Row("binding.tls.ioBeforeHandshake.readState", U(Call("unitytls_client_get_state", cl)));
            Row("binding.tls.ioBeforeHandshake.readErrors", ErrState(cl));
            Call("unitytls_client_destroy", cl);
        }

        // Destroy after valid TLS handshake: check whether destroy emits a close_notify record.
        {
            var sv = MakeSide(1, false, 22, c => { SetRef(c, "serverPEM", ServerPem); SetRef(c, "privateKeyPEM", ServerKey); });
            var cl = MakeSide(2, false, 23, c => { SetRef(c, "caPEM", CaPem); Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0"))); });
            PumpHandshake(cl, sv);
            s_Inbound[22].Clear();
            Call("unitytls_client_destroy", cl);
            int destroyPackets = s_Inbound[22].Count;
            Row("binding.tls.destroyClose.packetsSent", destroyPackets);
            if (destroyPackets > 0)
            {
                var buf = new byte[64];
                UIntPtr nread = UIntPtr.Zero;
                uint r1, r2;
                fixed (byte* bp = buf) r1 = U(Call("unitytls_client_read_data", sv, (IntPtr)bp, (UIntPtr)buf.Length, (IntPtr)(&nread)));
                Row("binding.tls.destroyClose.read1.ret", r1);
                Row("binding.tls.destroyClose.read1.state", U(Call("unitytls_client_get_state", sv)));
                Row("binding.tls.destroyClose.read1.errors", ErrState(sv));
                fixed (byte* bp = buf) r2 = U(Call("unitytls_client_read_data", sv, (IntPtr)bp, (UIntPtr)buf.Length, (IntPtr)(&nread)));
                Row("binding.tls.destroyClose.read2.ret", r2);
                Row("binding.tls.destroyClose.read2.state", U(Call("unitytls_client_get_state", sv)));
                Row("binding.tls.destroyClose.read2.errors", ErrState(sv));
            }
            Call("unitytls_client_destroy", sv);
        }

        // DTLS set_cookie_info return value on server vs client.
        {
            var sv = MakeSide(1, true, 16, c => { SetRef(c, "serverPEM", ServerPem); SetRef(c, "privateKeyPEM", ServerKey); });
            var cl = MakeSide(2, true, 17, c => { SetRef(c, "caPEM", CaPem); Marshal.WriteIntPtr(c, Off("hostname"), Pin(Encoding.ASCII.GetBytes("localhost\0"))); });
            var peerId = Encoding.ASCII.GetBytes("127.0.0.1:12345");
            fixed (byte* pp = peerId)
            {
                Row("binding.dtls.setCookieInfo.server", U(Call("unitytls_client_set_cookie_info", sv, (IntPtr)pp, peerId.Length)));
                Row("binding.dtls.setCookieInfo.client", U(Call("unitytls_client_set_cookie_info", cl, (IntPtr)pp, peerId.Length)));
            }
            Call("unitytls_client_destroy", cl);
            Call("unitytls_client_destroy", sv);
        }

        foreach (var h in s_Pins) h.Free();
        s_Pins.Clear();
    }
}
