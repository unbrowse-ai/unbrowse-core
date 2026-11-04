import { UnbrowseError, errorFor } from "./errors.js";
import { sendRaw, type Transport } from "./http.js";
import type { OwnerEvents } from "./owner-types.js";

type Listener = (payload: unknown) => void;

/** How long to wait before reconnecting: from the first retry, doubling to the longest. */
const RETRY_FIRST_MS = 500;
const RETRY_LONGEST_MS = 10_000;

/**
 * The node's live events over `GET /owner/events` (server-sent events), on one connection that comes back by itself
 * when the node restarts. Each (re)connect fires `open`: refetch what you show then, since events sent while the line
 * was down are gone. A failure to connect goes to `onError`; without one it is reported (as a listener's failure is),
 * once until the stream connects again. A node that restarted holds a new owner token: give the owner client
 * `token: () => ownerToken()` and each reconnect reads the current one.
 */
export class EventStream {
  private listeners = new Map<string, Set<Listener>>();
  private aborter = new AbortController();
  /** The last failure reported without an `onError`, so a stream retrying the same failure says it once. */
  private lastReported: string | null = null;
  /** Whether the line open now (or last) carried an event. */
  private carried = false;

  constructor(
    private transport: Transport,
    private onError?: (e: UnbrowseError) => void,
  ) {
    void this.loop();
  }

  /** Listen for one event. Returns the function that stops listening. */
  on<K extends keyof OwnerEvents>(name: K, fn: (payload: OwnerEvents[K]) => void): () => void;
  on(name: string, fn: (payload: unknown) => void): () => void;
  on(name: string, fn: Listener): () => void {
    let set = this.listeners.get(name);
    if (!set) this.listeners.set(name, (set = new Set()));
    set.add(fn);
    return () => void set.delete(fn);
  }

  /** Close the connection for good. */
  close(): void {
    this.aborter.abort();
    this.listeners.clear();
  }

  get closed(): boolean {
    return this.aborter.signal.aborted;
  }

  private emit(name: string, payload: unknown) {
    for (const fn of [...(this.listeners.get(name) ?? [])]) {
      try {
        fn(payload);
      } catch (e) {
        report(e);
      }
    }
  }

  private async loop() {
    let wait = RETRY_FIRST_MS;
    while (!this.closed) {
      try {
        const res = await sendRaw(this.transport, "GET", "/owner/events", { accept: "text/event-stream", signal: this.aborter.signal, timeoutMs: 0 });
        if (!res.body) throw errorFor("the node's event stream had no body", res.status, "bad_response");
        this.lastReported = null;
        this.emit("open", null);
        this.carried = false;
        await this.read(res.body);
      } catch (e) {
        if (this.closed) return;
        this.failed(e instanceof UnbrowseError ? e : errorFor(`the node's event stream broke: ${(e as Error).message}`, 0, "unreachable", undefined, { cause: e }));
      }
      // The wait starts over once the line carried an event, however it ended: one that opens and drops at once (or
      // fails to open) backs off.
      if (this.carried) wait = RETRY_FIRST_MS;
      this.carried = false;
      if (this.closed) return;
      await this.pause(wait);
      wait = Math.min(wait * 2, RETRY_LONGEST_MS);
    }
  }

  private failed(e: UnbrowseError) {
    if (this.onError) return this.onError(e);
    const failureKey = `${e.code}: ${e.message}`;
    if (failureKey === this.lastReported) return;
    this.lastReported = failureKey;
    report(e);
  }

  /** Waits `ms` before the next try, or less when the stream is closed meanwhile, so nothing holds the process open. */
  private pause(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const done = () => {
        clearTimeout(timer);
        this.aborter.signal.removeEventListener("abort", done);
        resolve();
      };
      const timer = setTimeout(done, ms);
      this.aborter.signal.addEventListener("abort", done, { once: true });
    });
  }

  /** Reads the stream's events until it ends, noting when one came (`carried`). */
  private async read(body: ReadableStream<Uint8Array>): Promise<void> {
    const reader = body.getReader();
    const lines = new LineEnds();
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        for (const block of lines.blocks(value)) {
          const event = parseEvent(block);
          if (event) {
            this.carried = true;
            this.emit(event.name, event.payload);
          }
        }
      }
    } finally {
      reader.releaseLock();
    }
  }
}

/**
 * The stream's bytes as blocks of lines, one per event. A line ends in `\r\n`, `\r` or `\n`; a `\r` that ends a chunk is
 * held until the next, since the `\n` that may follow it belongs to the same line end.
 */
export class LineEnds {
  private decoder = new TextDecoder();
  private buf = "";
  private heldCr = false;

  /** The blocks the bytes complete, in order. */
  blocks(bytes: Uint8Array): string[] {
    let text = this.decoder.decode(bytes, { stream: true });
    if (this.heldCr) {
      // The held \r ends a line, with the \n that follows it if one does.
      text = "\n" + (text.startsWith("\n") ? text.slice(1) : text);
      this.heldCr = false;
    }
    if (text.endsWith("\r")) {
      this.heldCr = true;
      text = text.slice(0, -1);
    }
    this.buf += text.replace(/\r\n?/g, "\n");
    const out: string[] = [];
    let end: number;
    while ((end = this.buf.indexOf("\n\n")) >= 0) {
      out.push(this.buf.slice(0, end));
      this.buf = this.buf.slice(end + 2);
    }
    return out;
  }
}

/**
 * One server-sent event from its block of lines: its name (`message` when it names none) and its data, read as JSON
 * when it is JSON and passed on as text when not. `undefined` for a block with no data (a comment, a keep-alive).
 */
export function parseEvent(block: string): { name: string; payload: unknown } | undefined {
  let name = "message";
  const data: string[] = [];
  for (const line of block.split("\n")) {
    if (!line || line.startsWith(":")) continue;
    const colon = line.indexOf(":");
    const field = colon < 0 ? line : line.slice(0, colon);
    let value = colon < 0 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    if (field === "event") name = value;
    else if (field === "data") data.push(value);
  }
  if (!data.length) return undefined;
  const raw = data.join("\n");
  try {
    return { name, payload: JSON.parse(raw) };
  } catch {
    return { name, payload: raw };
  }
}

/**
 * One listener's failure is its own: the stream and the other listeners carry on. A browser reports it as it would any
 * page error; elsewhere it is written to stderr, never rethrown, since an uncaught error ends a Node process.
 */
function report(e: unknown): void {
  const reportError = (globalThis as { reportError?: (e: unknown) => void }).reportError;
  if (reportError) reportError(e);
  else console.error(e);
}
