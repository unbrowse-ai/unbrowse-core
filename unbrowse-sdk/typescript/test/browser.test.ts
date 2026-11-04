// The Browser on its own, against a client that records each command and answers as the node does: the words each
// method sends, the site and goal it keeps, the routes it gathers, and how long it lets a slow command take.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Browser, type BrowseClient } from "../src/browser.js";
import type { BrowseReply, LearnedRoute } from "../src/types.js";

type Sent = { args: string[]; site?: string; goal?: string; session?: string; signal?: AbortSignal; timeoutMs?: number };

const reply = (over: Partial<BrowseReply> = {}): BrowseReply => ({
  site: "",
  output: "done",
  learned: [],
  routeForGoal: null,
  note: null,
  owner: null,
  url: null,
  needsOwner: false,
  next: null,
  ...over,
});

/** A client that records what each command sent and answers `answers[i]` to the i-th (an empty reply past them). */
function client(answers: Partial<BrowseReply>[] = []): BrowseClient & { sent: Sent[] } {
  const sent: Sent[] = [];
  return {
    session: "client-session",
    sent,
    async browse(args, opts) {
      sent.push({ args, ...opts });
      return reply(answers[sent.length - 1]);
    },
  };
}

const SEND: LearnedRoute = { routeId: "send-message", what: "send a message", inputs: ["text"], write: true };

test("each method sends the browser's words for it", async () => {
  const c = client();
  const b = new Browser(c, { site: "shop.example" });
  const words = (f: () => Promise<BrowseReply>) => f().then(() => c.sent[c.sent.length - 1]?.args);
  assert.deepEqual(await words(() => b.click("@e1")), ["click", "@e1"]);
  assert.deepEqual(await words(() => b.dblclick("@e1")), ["dblclick", "@e1"]);
  assert.deepEqual(await words(() => b.fill("@e2", "hi")), ["fill", "@e2", "hi"]);
  assert.deepEqual(await words(() => b.type("@e2", "more")), ["type", "@e2", "more"]);
  assert.deepEqual(await words(() => b.press("Enter")), ["press", "Enter"]);
  assert.deepEqual(await words(() => b.select("#size", "L")), ["select", "#size", "L"]);
  assert.deepEqual(await words(() => b.check("@e3")), ["check", "@e3"]);
  assert.deepEqual(await words(() => b.uncheck("@e3")), ["uncheck", "@e3"]);
  assert.deepEqual(await words(() => b.hover("@e4")), ["hover", "@e4"]);
  assert.deepEqual(await words(() => b.focus("@e4")), ["focus", "@e4"]);
  assert.deepEqual(await words(() => b.scrollIntoView("@e5")), ["scrollintoview", "@e5"]);
  assert.deepEqual(await words(() => b.upload("input[type=file]", "/a.png", "/b.png")), ["upload", "input[type=file]", "/a.png", "/b.png"]);
  assert.deepEqual(await words(() => b.get("title")), ["get", "title"]);
  assert.deepEqual(await words(() => b.get("text", "@e1")), ["get", "text", "@e1"]);
  assert.deepEqual(await words(() => b.attr("@e2", "href")), ["get", "attr", "@e2", "href"]);
  assert.deepEqual(await words(() => b.is("visible", "@e2")), ["is", "visible", "@e2"]);
  assert.deepEqual(await words(() => b.back()), ["back"]);
  assert.deepEqual(await words(() => b.forward()), ["forward"]);
  assert.deepEqual(await words(() => b.reload()), ["reload"]);
  assert.deepEqual(await words(() => b.close()), ["close"]);
  assert.deepEqual(await words(() => b.run("get", "attr", "@e2", "src")), ["get", "attr", "@e2", "src"]);
});

test("options become the browser's flags, and only the ones given", async () => {
  const c = client();
  const b = new Browser(c);
  const words = (f: () => Promise<BrowseReply>) => f().then(() => c.sent[c.sent.length - 1]?.args);
  assert.deepEqual(await words(() => b.snapshot()), ["snapshot"]);
  assert.deepEqual(await words(() => b.snapshot({ interactive: true, compact: true, depth: 0, selector: "main" })), ["snapshot", "-i", "-c", "-d", "0", "-s", "main"]);
  assert.deepEqual(await words(() => b.scroll("down")), ["scroll", "down"]);
  assert.deepEqual(await words(() => b.scroll("up", 0, { selector: "#feed" })), ["scroll", "up", "0", "--selector", "#feed"]);
  assert.deepEqual(await words(() => b.screenshot()), ["screenshot"]);
  assert.deepEqual(await words(() => b.screenshot({ path: "/tmp/p.png", full: true, annotate: true })), ["screenshot", "/tmp/p.png", "--full", "--annotate"]);
});

test("wait takes a time, a target, or one condition with its own timeout", async () => {
  const c = client();
  const b = new Browser(c);
  const words = (f: () => Promise<BrowseReply>) => f().then(() => c.sent[c.sent.length - 1]?.args);
  assert.deepEqual(await words(() => b.wait(250)), ["wait", "250"]);
  assert.deepEqual(await words(() => b.wait("#done")), ["wait", "#done"]);
  assert.deepEqual(await words(() => b.wait({ text: "Sent" })), ["wait", "--text", "Sent"]);
  assert.deepEqual(await words(() => b.wait({ url: "**/inbox", timeoutMs: 0 })), ["wait", "--url", "**/inbox", "--timeout", "0"]);
  assert.deepEqual(await words(() => b.wait({ load: "networkidle" })), ["wait", "--load", "networkidle"]);
  assert.deepEqual(await words(() => b.wait({ fn: "window.ready === true", timeoutMs: 900 })), ["wait", "--fn", "window.ready === true", "--timeout", "900"]);
});

test("find takes one object, and the older words in order still work", async () => {
  const c = client();
  const b = new Browser(c);
  const words = (f: () => Promise<BrowseReply>) => f().then(() => c.sent[c.sent.length - 1]?.args);
  assert.deepEqual(await words(() => b.find({ by: "role", value: "button", action: "click", name: "Send", exact: true })), ["find", "role", "button", "click", "--name", "Send", "--exact"]);
  assert.deepEqual(await words(() => b.find({ by: "label", value: "Email", action: "fill", actionValue: "me@example.com" })), ["find", "label", "Email", "fill", "me@example.com"]);
  assert.deepEqual(await words(() => b.find({ by: "text", value: "", action: "text", name: "" })), ["find", "text", "", "text", "--name", ""], "an empty name is still a name");
  assert.deepEqual(await words(() => b.find("role", "button", "click", undefined, { name: "Send" })), ["find", "role", "button", "click", "--name", "Send"]);
  assert.deepEqual(await words(() => b.find("label", "Email", "fill", "me@example.com")), ["find", "label", "Email", "fill", "me@example.com"]);
});

test("a browser drives its own session, else its client's, and keeps to the site the node names", async () => {
  const c = client([{ site: "chat.example.com" }, {}, { site: "other.example" }]);
  const b = new Browser(c, { goal: "send a message" });
  assert.equal(b.session, "client-session");
  await b.open("https://chat.example.com/inbox");
  assert.deepEqual(c.sent[0], { args: ["open", "https://chat.example.com/inbox"], site: "", goal: "send a message", session: "client-session", signal: undefined, timeoutMs: undefined });
  assert.equal(b.site, "chat.example.com");
  await b.snapshot();
  assert.equal(c.sent[1]?.site, "chat.example.com", "the next command names the site the node said");
  assert.equal(b.site, "chat.example.com", "a reply naming no site leaves it");
  await b.click("@e1");
  assert.equal(b.site, "other.example");
  assert.equal(new Browser(c, { session: "mine" }).session, "mine");
});

test("open can set the goal, and says which route already does it", async () => {
  const c = client([{ routeForGoal: SEND }, {}, {}]);
  const b = new Browser(c);
  await b.open("https://chat.example.com/", { goal: "send a message" });
  assert.equal(b.goal, "send a message");
  assert.equal(c.sent[0]?.goal, "send a message");
  assert.deepEqual(b.routeForGoal, SEND);
  await b.click("@e1");
  assert.deepEqual(b.routeForGoal, SEND, "a step that names none leaves the route for the goal");
  await b.open("https://chat.example.com/settings");
  assert.equal(b.routeForGoal, null, "a new page clears it");
});

test("each route learned is gathered once, newest last", async () => {
  const other: LearnedRoute = { routeId: "list-chats", what: "list chats", inputs: [], write: false };
  const c = client([{ learned: [SEND] }, { learned: [SEND, other] }]);
  const b = new Browser(c);
  await b.click("@e1");
  await b.click("@e1");
  assert.deepEqual(b.learned.map((r) => r.routeId), ["send-message", "list-chats"]);
});

test("a long script and an ask of the owner wait longer than the node's own limit", async () => {
  const c = client();
  const b = new Browser(c);
  await b.eval("document.title");
  assert.deepEqual([c.sent[0]?.args, c.sent[0]?.timeoutMs], [["eval", "document.title"], undefined]);
  await b.eval("await slow()", { timeoutMs: 120_000 });
  assert.deepEqual([c.sent[1]?.args, c.sent[1]?.timeoutMs], [["eval", "--timeout", "120000", "await slow()"], 180_000]);
  await b.askOwner("sign in");
  assert.deepEqual([c.sent[2]?.args, c.sent[2]?.timeoutMs], [["ask_owner", "sign in"], 330_000], "five minutes, and half a minute more");
  await b.askOwner("pass the check", { timeoutS: 600 });
  assert.deepEqual([c.sent[3]?.args, c.sent[3]?.timeoutMs], [["ask_owner", "pass the check", "--timeout", "600"], 630_000]);
  await b.askOwner("enter the code", { timeoutS: 99_999 });
  assert.equal(c.sent[4]?.timeoutMs, 1_830_000, "the node waits at most half an hour");
  await b.askOwner("sign in", { timeoutMs: 90_500 });
  assert.deepEqual([c.sent[5]?.args, c.sent[5]?.timeoutMs], [["ask_owner", "sign in", "--timeout", "91"], 121_000], "milliseconds, as every other timeout here, in whole seconds to the node");
});

test("a browser's signal goes with every command it sends", async () => {
  const c = client();
  const stop = new AbortController();
  const b = new Browser(c, { signal: stop.signal });
  await b.click("@e1");
  await b.askOwner("sign in");
  assert.deepEqual(c.sent.map((s) => s.signal), [stop.signal, stop.signal]);
});
