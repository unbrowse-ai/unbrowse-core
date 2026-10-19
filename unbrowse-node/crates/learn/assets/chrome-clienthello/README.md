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

Status: the patch applies cleanly and compiles (the callbacks need the
four-argument form: `(const SSL_HANDSHAKE*, CBB* out, CBB* out_compressible,
ssl_client_hello_type_t)`). The patched BoringSSL then **segfaults at
runtime**, so the vendored patch is disabled in Cargo.toml with a note.

What that means: a `kExtensions[]` entry is not the whole contract. BoringSSL
keeps per-handshake extension state (the `extensions.sent` bitset, the
parse/serialise paths, and the permute logic that indexes the table), and an
entry whose callbacks are null in the wrong slots, or whose value collides
with internal handling, faults. The next attempt should follow the fork's own
`record_size_limit` entry exactly (non-null parse callbacks that accept and
ignore), and check whether 0xca34 is already known to BoringSSL elsewhere.

Everything else stands: the captured bytes are exact, the patch is written,
and the client-side gap is measured.
