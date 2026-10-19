# The browser's ClientHello, captured

Taken without privileges: a local CONNECT proxy (`/tmp/chsniff.js`) records the
first TLS record of each tunnel while the minting Chrome browses through it.

Why it is here: a door (AWS WAF at Skyscanner) challenges our client but never
the browser, and the difference is the handshake. Measured against the
browser's own numbers, our transport sends 18 extension entries (16 counted,
2 GREASE) and the browser sends 20 (18 counted). The two it has and we do not:

| extension | bytes | note |
|---|---|---|
| 0x12e0 (4832) | `0000` | two bytes |
| 0xca34 (51764) | 186 bytes | a capability list, saved in `ext-51764.hex` |

With those bytes, a BoringSSL patch can emit them: the vendored btls fork
already registers extensions in `ssl/extensions.cc`'s `kExtensions[]` table
(see its own `record_size_limit` entry for the pattern), so the same shape of
patch adds ours with static payloads.

## The patch, and where it stops

`chrome-ext.patch` applies to BoringSSL's `ssl/extensions.cc`: two
`add_clienthello` callbacks writing the captured bytes, and two entries in the
`kExtensions[]` table. To try it:

    cp -R ~/.cargo/registry/src/*/btls-sys-0.5.6 vendor/btls-sys
    cp chrome-ext.patch vendor/btls-sys/patches/
    # register it in vendor/btls-sys/build/main.rs after "boringssl.patch"
    # add to the workspace Cargo.toml:
    #   [patch.crates-io]
    #   btls-sys = { path = "vendor/btls-sys" }

Status: **working**. The callbacks take the table's four-argument form
(`const SSL_HANDSHAKE*, CBB* out, CBB* out_compressible,
ssl_client_hello_type_t`) and every slot is non-null, exactly as the fork's
own `record_size_limit` entry does it — a null parse or serialise slot faults
at runtime, which is what the first attempt did.

`scripts/apply-tls-patch.sh` vendors btls-sys, drops the patch in and points
the workspace at it (idempotent; the vendored tree stays out of git).

Measured after the patch: Skyscanner, which challenged every call with a 405
before, answers the browserless call with a redirect and then 200 — the WAF's
handshake judgement no longer fires. Every site in the sweep is now served
browserlessly.
