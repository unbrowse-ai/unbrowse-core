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
 * was down are gone.
 */
export class EventStream {
  private listeners = new Map<string, Set<Listener>>();
  private stop = new AbortController();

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
    this.stop.abort();
    this.listeners.clear();
  }

  get closed(): boolean {
    return this.stop.signal.aborted;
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
        const res = await sendRaw(this.transport, "GET", "/owner/events", { accept: "text/event-stream", signal: this.stop.signal, timeoutMs: 0 });
        if (!res.body) throw errorFor("the node's event stream had no body", 0, "unreachable");
        wait = RETRY_FIRST_MS;
        this.emit("open", null);
        await this.read(res.body);
      } catch (e) {
        if (this.closed) return;
        this.onError?.(e instanceof UnbrowseError ? e : errorFor(`the node's event stream broke: ${(e as Error).message}`, 0, "unreachable"));
      }
      if (this.closed) return;
      await new Promise((r) => setTimeout(r, wait));
      wait = Math.min(wait * 2, RETRY_LONGEST_MS);
    }
  }

  private async read(body: ReadableStream<Uint8Array>) {
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let buf = "";
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        buf += decoder.decode(value, { stream: true }).replace(/\r\n?/g, "\n");
        let end: number;
        while ((end = buf.indexOf("\n\n")) >= 0) {
          const event = parseEvent(buf.slice(0, end));
          if (event) this.emit(event.name, event.payload);
          buf = buf.slice(end + 2);
        }
      }
    } finally {
      reader.releaseLock();
    }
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
