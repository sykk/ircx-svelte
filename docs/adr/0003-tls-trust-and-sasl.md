# 3. Trusting certificates by fingerprint; SASL mechanism order

Date: 2026-12-18 · Status: accepted

## Certificates

Normal web PKI verification stays on. When it rejects a server's certificate (self-signed,
expired, wrong name), the connection stops instead of retrying, and the app shows the
certificate's SHA-256 fingerprint with a **Trust and connect** button. Trusting saves that
fingerprint (`tls_pin`); from then on, that exact certificate is accepted even though
verification rejects it. If the certificate changes, the user is asked again.

"Skip certificate checks" still exists for odd setups, but the UI steers toward pinning,
which keeps the protection against someone in the middle.

## SASL

The client picks mechanisms from what the server advertises (`CAP LS 302` value), best first,
and falls back to the next on `904`:

1. **EXTERNAL**, when a client certificate is configured and the connection uses TLS.
2. **SCRAM-SHA-256**, when the server lists it: the password never crosses the network,
   and the server proves it knows the password too.
3. **PLAIN** otherwise (and for servers that don't list mechanisms).

A server that misbehaves during SCRAM (wrong nonce, bad signature, absurd iteration count)
gets `AUTHENTICATE *` and no fallback.
