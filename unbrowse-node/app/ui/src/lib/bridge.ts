// The app's bridge (nanoui's webview) as a `fetch` for /owner/*: how the window reaches the node inside the Unbrowse app.

/** The app's bridge, present when the window runs inside the Unbrowse app. */
export type Nanoui = {
  call: (method: string, ...args: unknown[]) => Promise<unknown>;
  on: (event: string, fn: (payload: any) => void) => () => void;
};
export type Reply = { id: number; status: number; body: string; base64: boolean };

const aborted = () => new DOMException("The request was aborted.", "AbortError");

/**
 * A `fetch` for /owner/* over the app's bridge. A request goes out as `Owner.request` and its answer comes back as an
 * `owner_reply` event; the node's events come back as `owner_event`, written into the stream the SDK reads as if the
 * node had sent it. The stream opens when the app's line to the node is up and ends when it drops, as the node's own
 * would.
 */
export function bridgeFetch(bridge: Nanoui): typeof fetch {
  let next = 1;
  const waiting = new Map<number, (r: Reply) => void>();
  bridge.on("owner_reply", (r: Reply) => {
    waiting.get(r.id)?.(r);
    waiting.delete(r.id);
  });

  let up = false;
  let opened: (() => void)[] = [];
  const streams = new Set<ReadableStreamDefaultController<Uint8Array>>();
  const encoder = new TextEncoder();
  const open = () => {
    up = true;
    opened.splice(0).forEach((go) => go());
  };
  bridge.on("owner_event", ({ name, data }: { name: string; data: string }) => {
    if (name === "open") return open();
    if (name === "closed") {
      up = false;
      for (const c of streams) c.close();
      streams.clear();
      return;
    }
    const chunk = encoder.encode(`event: ${name}\n${data.split("\n").map((l) => `data: ${l}`).join("\n")}\n\n`);
    for (const c of streams) c.enqueue(chunk);
  });
  // A page that loads after the line came up missed its `open`. An app too old to answer this still sends `open` when
  // its line comes up, so a refusal here changes nothing.
  bridge.call("Owner.connected").then((now) => now && open(), () => {});

  return async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    const signal = init?.signal ?? undefined;
    if (signal?.aborted) throw aborted();

    if (url.pathname === "/owner/events") {
      if (!up) {
        await new Promise<void>((resolve, reject) => {
          opened.push(resolve);
          signal?.addEventListener("abort", () => {
            opened = opened.filter((go) => go !== resolve);
            reject(aborted());
          });
        });
      }
      let controller!: ReadableStreamDefaultController<Uint8Array>;
      const body = new ReadableStream<Uint8Array>({
        start: (c) => void streams.add((controller = c)),
        cancel: () => void streams.delete(controller),
      });
      signal?.addEventListener("abort", () => {
        if (streams.delete(controller)) controller.error(aborted());
      });
      return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
    }

    const id = next++;
    const answered = new Promise<Reply>((resolve, reject) => {
      waiting.set(id, resolve);
      signal?.addEventListener("abort", () => {
        waiting.delete(id);
        reject(aborted());
      });
    });
    const body = typeof init?.body === "string" ? init.body : "";
    try {
      await bridge.call("Owner.request", id, init?.method ?? "GET", url.pathname + url.search, body);
    } catch (e) {
      waiting.delete(id);
      throw new TypeError(`the app refused the request: ${(e as Error).message}`);
    }
    const r = await answered;
    // Status 0: the app couldn't reach the node. A network error, as fetch would give.
    if (r.status === 0) throw new TypeError(r.body || "can't reach the node on this machine");
    const bytes = r.base64 ? Uint8Array.from(atob(r.body), (c) => c.charCodeAt(0)) : r.body;
    const type = r.base64 ? "image/jpeg" : "application/json";
    return new Response(r.status === 204 ? null : bytes, { status: r.status, headers: { "content-type": type } });
  };
}
