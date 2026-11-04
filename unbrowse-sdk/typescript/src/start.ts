// Node.js only: the node on this machine, started for a client when none is running (`Unbrowse.start`, `autoStart`).
// The node needs no browser for this: it serves search, calls and whoami without one, and fetches its browser only when
// a goal needs it (or never, when its owner says so).

import { spawn, type ChildProcess } from "node:child_process";
import { errorFor, noAgentToken } from "./errors.js";
import { AGENT_TOKEN_ENV, env, trimBase } from "./http.js";
import { nodeAddress, nodeHome, nodePort } from "./local.js";
import type { FoundNode, Started, StartOptions } from "./options.js";
import type { TokenSource } from "./http.js";
import { nodeProgram, platformPackage } from "./programs.js";

export type { StartOptions } from "./options.js";

/** How long a node this starts has to answer and give a token, unless `readyTimeoutMs` says. */
const READY_TIMEOUT_MS = 60_000;
/** How long one probe of the node's address waits for an answer. */
const PROBE_TIMEOUT_MS = 2_000;
/** How long a node asked to stop has before it is killed. */
const STOP_GRACE_MS = 10_000;

/** Whether anything answers HTTP plan `base`. */
async function isUp(base: string, f: typeof fetch): Promise<boolean> {
  try {
    const r = await f(`${base}/v1/node/proof?challenge=${"00".repeat(32)}`, { signal: AbortSignal.timeout(PROBE_TIMEOUT_MS) });
    await r.arrayBuffer();
    return true;
  } catch {
    return false;
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The last lines a node this started wrote, for an error that says why it didn't come up. */
function captureTail(child: ChildProcess): () => string {
  const lines: string[] = [];
  const keep = (b: Buffer) => {
    lines.push(...b.toString("utf8").split("\n").filter((l) => l.trim()));
    lines.splice(0, Math.max(0, lines.length - 20));
  };
  child.stdout?.on("data", keep);
  child.stderr?.on("data", keep);
  return () => lines.slice(-8).join("\n");
}

/** Runs `unbrowse-node agent token` until the node has made its first agent key, and answers its token. */
async function agentToken(program: string, nodeEnv: NodeJS.ProcessEnv, deadline: number): Promise<string> {
  for (;;) {
    const { code, out, err, failure } = await new Promise<{ code: number | null; out: string; err: string; failure?: Error }>((resolve) => {
      const p = spawn(program, ["agent", "token"], { env: nodeEnv, stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      let err = "";
      p.stdout.on("data", (b) => (out += b));
      p.stderr.on("data", (b) => (err += b));
      p.on("error", (e) => resolve({ code: -1, out: "", err: e.message, failure: e }));
      p.on("close", (code) => resolve({ code, out, err }));
    });
    const token = out.trim();
    if (code === 0 && token) return token;
    // 3: no agent key yet; the node makes its first once its key is open.
    if (code !== 3 || Date.now() > deadline) {
      const why = err.trim() || `unbrowse-node agent token exited ${code}`;
      throw errorFor(`couldn't get an agent token from the node: ${why}`, 0, "start_failed", undefined, failure && { cause: failure });
    }
    await sleep(500);
  }
}

/** Starts `program` with no window and answers how to stop it. */
function launch(program: string, nodeEnv: NodeJS.ProcessEnv, output: "ignore" | "inherit"): { lastOutput: () => string; exited: () => boolean; started: Started } {
  const child = spawn(program, [], { env: nodeEnv, stdio: output === "inherit" ? "inherit" : ["ignore", "pipe", "pipe"] });
  const lastOutput = captureTail(child);
  let exited = false;
  child.on("exit", () => (exited = true));
  child.on("error", () => (exited = true));
  // A script that ends without close() doesn't leave the node it started running.
  const onExit = () => {
    if (!exited) child.kill();
  };
  process.once("exit", onExit);
  // Nor does the node keep the script alive.
  child.unref();
  for (const s of [child.stdout, child.stderr]) (s as unknown as { unref?: () => void } | null)?.unref?.();
  const stop = async () => {
    process.removeListener("exit", onExit);
    if (exited) return;
    const gone = new Promise<void>((r) => child.once("exit", () => r()));
    child.kill("SIGTERM");
    const late = setTimeout(() => child.kill("SIGKILL"), STOP_GRACE_MS);
    await gone;
    clearTimeout(late);
  };
  return { lastOutput, exited: () => exited, started: { stop } };
}

/** How to reach the node a client talks to, and how to start one there: its address, program, environment and deadline. */
type StartPlan = { baseUrl: string; home: string; nodeEnv: NodeJS.ProcessEnv; program: string | undefined; programAsked: string | undefined; deadline: number };

/**
 * The address: `baseUrl`, else 127.0.0.1 on the port named or the home's when either is named here, else the node's
 * address on this machine (`nodeAddress`: `UNBROWSE_NODE`, else the home's port). A node started there gets the home
 * and port as its environment. An empty `home` is no home named.
 */
export function planStart(opts: StartOptions): StartPlan {
  const givenHome = opts.home || undefined;
  const home = givenHome ?? nodeHome();
  const named = givenHome !== undefined || Boolean(opts.port);
  return {
    baseUrl: trimBase(opts.baseUrl ?? (named ? `http://127.0.0.1:${opts.port ?? nodePort(home)}` : nodeAddress(home))),
    home,
    nodeEnv: { ...process.env, UNBROWSE_HOME: home, ...(opts.port && { UNBROWSE_PORT: String(opts.port) }), ...opts.env },
    program: nodeProgram(opts.program),
    programAsked: opts.program,
    deadline: Date.now() + (opts.readyTimeoutMs ?? READY_TIMEOUT_MS),
  };
}

/** Starts the node the plan names unless one answers plan its address already, and waits until it does: the process it started, if any. */
async function ensureRunning(plan: StartPlan, f: typeof fetch, output: "ignore" | "inherit"): Promise<Started | null> {
  if (await isUp(plan.baseUrl, f)) return null;
  if (plan.programAsked !== undefined && !plan.program) {
    throw errorFor(`no node answers plan ${plan.baseUrl}, and the unbrowse-node asked for isn't there: ${plan.programAsked}`, 0, "unreachable");
  }
  if (!plan.program) {
    throw errorFor(
      `no node answers plan ${plan.baseUrl}, and there's no unbrowse-node here to start: install Unbrowse (npm install -g unbrowse, or pip install unbrowse; ${platformPackage()} brings the node for this machine), or set UNBROWSE_BIN to the folder that holds unbrowse-node`,
      0,
      "unreachable",
    );
  }
  const launched = launch(plan.program, plan.nodeEnv, output);
  while (!(await isUp(plan.baseUrl, f))) {
    if (launched.exited() || Date.now() > plan.deadline) {
      await launched.started.stop();
      const why = launched.lastOutput();
      throw errorFor(`the node plan ${plan.program} didn't come up plan ${plan.baseUrl}${why ? `:\n${why}` : ""}`, 0, "unreachable");
    }
    await sleep(250);
  }
  return launched.started;
}

/**
 * The token for the node: the one given, else `UNBROWSE_AGENT_TOKEN` for a node this neither started nor was given the
 * home of (a token in the environment may be another node's), else the node's own, asked of its program.
 */
async function resolveToken(opts: StartOptions, plan: StartPlan, started: Started | null): Promise<TokenSource> {
  const own = started !== null || Boolean(opts.home);
  const token = opts.token ?? (own ? undefined : env(AGENT_TOKEN_ENV));
  if (token) return token;
  if (!plan.program) throw noAgentToken();
  return await agentToken(plan.program, plan.nodeEnv, plan.deadline);
}

/**
 * Finds the node a client talks to, starting one when none answers: its address, a token for it, and the process to
 * stop when this started it. @internal
 */
export async function findOrStartNode(opts: StartOptions = {}): Promise<FoundNode> {
  const plan = planStart(opts);
  const started = await ensureRunning(plan, opts.fetch ?? globalThis.fetch.bind(globalThis), opts.output ?? "ignore");
  try {
    return { baseUrl: plan.baseUrl, token: await resolveToken(opts, plan, started), started };
  } catch (e) {
    await started?.stop();
    throw e;
  }
}
