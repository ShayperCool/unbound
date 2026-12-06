# Unity Transport TLS and DTLS

End-to-end parity probe for `com.unity.transport` (2.6.0) secure networking over loopback
(`DTLSLayer` over UDP and `TLSLayer` + `WebSocketLayer` over TCP via `WebSocketNetworkInterface`),
plus targeted `Unity.TLS.LowLevel.Binding` controls exercised by Transport's TLS and DTLS layers.
Recorded on Unity 6000.0.71f1 (Linux Editor, two byte-identical captures with
`UNITY_BURST_DISABLE_COMPILATION=1`).

`Assets/Scripts/TransportTlsProbe.cs` runs server and client `NetworkDriver` instances on ephemeral
IPv4 loopback ports (`127.0.0.1:0`) using embedded EC P-256 certificates (a root CA, a `localhost`
server certificate, a `probe-client` client certificate, an expired `localhost` certificate, and an
unrelated CA with its own client certificate) and writes exact keyed rows to `values.jsonl` in
`$TRANSPORTTLS_OUT` (`tests/value_probe.py`, `tolerance=0`).

## Covered scenarios

For both `dtls` (`NetworkDriver.Create(settings)`) and `tls`
(`NetworkDriver.Create(new WebSocketNetworkInterface(), settings)`):

* `<proto>.valid`: trusted CA + matching server CN (`localhost`), handshake completion, small
  unreliable bidirectional exchange, 6-message 180-byte burst and 3,000-byte fragmented (>MTU)
  bidirectional exchange over `FragmentationPipelineStage` + `ReliableSequencedPipelineStage`,
  client-initiated `Disconnect` with `DisconnectReason.ClosedByRemote`, and clean `Dispose`.
* `<proto>.serverDisconnect`: server-initiated `Disconnect` delivering `ClosedByRemote` to the client.
* `<proto>.mtls.valid`: mutual TLS (`SecureClientAuthPolicy.Required`) with valid client certificate
  and matching `clientName` (`probe-client`), bidirectional small/burst/large exchange, and clean
  disconnect.
* `<proto>.mtls.optionalNoCert`: `SecureClientAuthPolicy.Optional` with a client presenting no
  certificate (succeeds and exchanges messages).
* `<proto>.mtls.noClientCert`, `<proto>.mtls.wrongClientCn`, `<proto>.mtls.wrongClientCa`: mutual
  TLS failure controls (missing client cert, client cert CN mismatch on server, client cert signed
  by untrusted CA).
* `<proto>.wrongCn`, `<proto>.wrongCa`, `<proto>.noCa`, `<proto>.expiredCert`,
  `<proto>.garbledCert`: server verification failure controls (mismatched server CN, wrong CA,
  no CA against private-CA server, expired certificate, malformed PEM).
* `<proto>.handshakeTimeout`: client handshake timeout against a silent loopback UDP/TCP listener.

Low-level `Unity.TLS.LowLevel.Binding` controls (`binding.*`):

* `binding.<tls|dtls>.expired.*`: expired server certificate verification flag (`7/1`).
* `binding.tls.ioBeforeHandshake.*` / `binding.tls.ioAfterFail.*`: I/O before handshake sets
  `UNITYTLS_INVALID_STATE` (`4/0`), whereas I/O after handshake failure preserves the existing
  verification error (`7/1`).
* `binding.<tls|dtls>.mtls.wrongClientCn.*`: server-side client certificate CN mismatch (`7/4`),
  client state (`STATE_MESSAGING` with `INTERNAL_ERROR`), and subsequent `read_data` preserving
  the error and returning `USER_READ_FAILED`.
* `binding.<tls|dtls>.corruptRead.*`: post-handshake tampered ciphertext read (`USER_READ_FAILED`
  with persisted `INTERNAL_ERROR` state across subsequent empty reads on TLS; silent drop /
  `USER_WOULD_BLOCK` on DTLS).
* `binding.tls.partialClientCert.*` / `binding.tls.partialClientKey.*`: client `init` skips
  parsing `serverPEM` or `privateKeyPEM` unless both are provided.
* `binding.tls.destroyClose.*`: `unitytls_client_destroy` sends 0 packets (no `close_notify`).
* `binding.dtls.setCookieInfo.*`: `unitytls_client_set_cookie_info` return code on server (`1`) vs
  client (`0`).

## Record and gate

    python3 tests/projects/transporttls/run.py record --label a   # twice, then
    python3 tests/projects/transporttls/run.py publish a b
    python3 tests/projects/transporttls/run.py gate
