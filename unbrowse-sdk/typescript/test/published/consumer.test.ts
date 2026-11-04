// Type-checked against the built declarations (dist/*.d.ts), as a package consumer reads them: npm test compiles this
// after the build, so a public type that the build strips or loses fails here. It is never run.
import Unbrowse, { Browser, UnbrowseNode, UnbrowseOwner, type BrowserOptions, type FindOptions, type NewAgentKey } from "../../dist/index.js";
import { TOOLS, runTool, selectTools, type ToolSpec } from "../../dist/adapters/core.js";
import type { BrowseClient } from "../../dist/index.js";

const node = new Unbrowse({ token: "t" });
const client: BrowseClient = new UnbrowseNode({ token: "t" });
const opts: BrowserOptions = { goal: "send a message" };
export const browser = new Browser(node, opts);
const find: FindOptions = { by: "role", value: "button", action: "click", name: "Send" };
export const found = browser.find(find);
const key: NewAgentKey = { name: "claude", capUsdc: 5, days: 30 };
export const agent = new UnbrowseOwner({ token: () => "owner" }).createAgent(key);
const spec: ToolSpec = selectTools({ include: ["do"] })[0] ?? TOOLS.do;
export const answered = runTool(node, spec, { goal: "x" });
export const raw = client.browse(["get", "url"], {});
// The client's plumbing for the framework tools isn't part of what it publishes.
// @ts-expect-error primitive() is internal
export const internal = node.primitive;
