# The challenge channel, measured (2026-10-19)

Artifacts: `challenge-hooks{,2,3,4}.js`, `fingerprint-noise.js`, samples in
`/tmp/orch2.js`; captures in `~/unbrowse/captures/` (fresh file per run —
the tracer appends per session name, so counts from mixed runs lie).

## What is known, in order of certainty

1. **The wire protocol** (`fo`, `ci`, flow): `$`-separated pairs of 16-byte
   blocks (24-char base64url), 49 static literals in the orchestrate. The
   serializer is function `e` at offset 166424 of the per-run orchestrate;
   the string decoders are `aj` (idx <= 718) and `du` (idx <= 1262). The
   `fo` payload for one session was 3191 bytes — the Stage-2 plaintext target.

2. **The `ci` channel**: images under
   `/cdn-cgi/challenge-platform/h/b/ci/<ray>/<ts>/<slug>`, `sec-fetch-dest:
   image`, referer the Turnstile widget's inner frame
   (`.../turnstile/f/.../normal`). Cadence ~130s; a burst follows an
   interactive-phase click.

3. **The unit** (measured): a `ci` PNG is `51x86` (or `1x71`), its IDAT is
   4477 bytes of which **5 are non-zero** (`01 78 11 87 ee`), and its tEXt
   carries a **4-byte seed** (`16 a3 97 4b`). Entropy 0.015 bits/byte. The
   PNG framing is cover; the payload is a handful of bytes.

   Consequence: the channel does **not** stream a 1262-entry string table
   (that would need thousands of fetches at this cadence). It is consistent
   with **periodic session-key/state rotation**: a 4-byte seed plus a 5-byte
   update per rotation.

4. **Trigger**: an OS-level click (CGEvent, `click3.js`) on the widget's
   checkbox fires the fetches within seconds — deterministic, no waiting for
   the 130s tick.

## Where the ladder stands

- Stage 1 (schema): format and seams known; the table itself lives with the
  orchestrate and the wire blocks, not in `ci`.
- Stage 2 (keys): target the rotation feed — the tEXt seed and the 5-byte
  update — against the 3191-byte `fo` pair already captured.
- Stage 3 (PoW): capture `WebAssembly.instantiate` in the widget frame
  (hooks are in place now that init-scripts reach OOPIFs).

## Instrumentation notes

- Init scripts must reach every browsing context: page, iframe, worker and
  "other" attach buckets, injected before `prepare_domains_pub` (the resume).
- The tracer skips image bodies in text mode; `is_challenge_channel` keeps
  the `ci` channel's bytes.
- Cross-origin frames exfil via `postMessage` to the top collector.

## Stage 2's unlock: a second CDP client (2026-10-19)

The fork launches Chrome with `--remote-debugging-port=0`; the ephemeral port
is discoverable and the endpoint answers:

```
lsof -nP -iTCP -sTCP:LISTEN -a -p <chrome-pid>   # -> 127.0.0.1:<port>
curl http://127.0.0.1:<port>/json/version        # -> Browser: Chrome/155…
```

So a debugger can attach alongside the daemon:

1. `GET /json/list` → the page target's `webSocketDebuggerUrl`
2. `Debugger.enable`; `Debugger.setBreakpointByUrl` on the orchestrate script
   (line 2, column ≈166424 — function `e`, the `fo` sender found from the
   stack trace)
3. On `Debugger.paused`, walk `callFrames[1].scopeChain` and
   `Runtime.getProperties` the caller's locals: that frame built the payload,
   so its scope holds the **plaintext fields** before the hand-rolled encoder
   ran. One pause gives the schema; repeated pauses give plaintext/ciphertext
   pairs.

Why the JS hooks cannot do this: the encoder is hand-rolled end to end — no
`btoa`, no `TextEncoder`, no `crypto.subtle`, no `JSON.stringify` at payload
scale, and the alphabet (`$`, `-`, `_`) is their own base64. Breakpoints read
the state the code itself holds, so none of that matters.
