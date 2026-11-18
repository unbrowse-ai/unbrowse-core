# Unbrowse fork of Obscura

The Unbrowse node's browser engine. Upstream: `h4ckf0r0day/obscura`, vendored here as a squashed subtree at
`e3eeed5` (`git subtree add --prefix=unbrowse-obscura … --squash`). Changes stay in Unbrowse: nothing is sent upstream
(Lewis, 18 Nov 2026).

Why Obscura: the node drives the browser as an agent does, and Obscura is a browser built for that (Rust, V8, its own
DOM and CDP server, no window). The node is moving off Chrome entirely.

## What the fork changes

| Change | Where | Why |
| --- | --- | --- |
| A script's request reports what it was sent with: `headers`, `postData`, `hasPostData`, `postDataEntries`; `Network.getRequestPostData` answers from a bounded store | `obscura-js/src/ops.rs` (`op_fetch_url`), `obscura-browser/src/page.rs`, `obscura-cdp/src/domains/{page,network}.rs` | Every `requestWillBeSent` carried `headers: {}` and no body, so the node's learner saw that a call happened but not what it asked |
| fetch()/XHR send the client's User-Agent (overrides included), and `requestWillBeSentExtraInfo` carries every header on the wire, Cookie included | `ops.rs`, `domains/page.rs` | Scripts sent a built-in UA whatever the override, and no event said which cookies a call carried |
| `DOMStorage` domain (`enable`, `getDOMStorageItems`, `setDOMStorageItem`, `removeDOMStorageItem`, `clear`) over the page's localStorage and sessionStorage | `obscura-cdp/src/domains/domstorage.rs` | "Unknown domain: DOMStorage": a walk handed back cookies but not the tokens a site keeps in Web Storage |

Each change has a test that fails on upstream: `tests/js_fetch_reports_request_sent.rs`, `tests/domstorage_items.rs`
(registered in `crates/obscura-cdp/tests/integration.rs`).

## Build and test

```sh
cd unbrowse-obscura
CARGO_INCREMENTAL=0 cargo build --release -p obscura-cli --bins --features render   # ~5 min cold
cargo test --release --features render -p obscura-cdp --test integration -- --exact <module>::<test>
```

The engine holds one V8 isolate per process: run tests one per process (upstream uses `cargo nextest`), never the
whole binary in one `cargo test`.

## Taking upstream changes

`git subtree pull --prefix=unbrowse-obscura <upstream> <ref> --squash`, then rerun the tests above.
