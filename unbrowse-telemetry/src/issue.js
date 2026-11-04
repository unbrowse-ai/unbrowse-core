// What GitHub is sent for a report: an issue's title and body, and the "seen again" comment. Every value a report
// carries goes in a block that renders as plain text, so nothing a sender wrote renders, links or mentions.

import { cap } from "./scrub.js";

/** @typedef {import("./report.js").Report} Report */

/** Text in a fenced block whose fence no run of backticks inside can close: nothing in it renders, links or mentions.
 *  @param {string} text */
function fenced(text) {
  const longest = Math.max(0, ...Array.from(text.matchAll(/`+/g), (m) => m[0].length));
  const fence = "`".repeat(Math.max(3, longest + 1));
  return `${fence}text\n${text}\n${fence}`;
}

// A zero-width space after every `@`: GitHub then sees no mention, and the title reads the same.
const ZWSP = "\u200b";

/** A title from the summary: no mention, no markdown that renders.
 *  @param {Report} r */
export function issueTitle(r) {
  return cap(`${r.kind}: ${r.summary}`.replace(/@/g, `@${ZWSP}`).replace(/[`*[\]<>]/g, ""), 160);
}

// What a report says of its source, and nothing more: anyone can send a report that says it is the node's.
/** @type {Record<import("./report.js").Source, string>} */
const SOURCE_SAYS = { agent: "an agent using the node", node: "the node itself (as the report says: the relay can't verify it)" };

/** The free-text sections, in the order the issue shows them. */
const SECTIONS = /** @type {const} */ ([
  ["expected", "Expected"],
  ["got", "Got"],
  ["goal", "Goal"],
  ["error", "Error"],
]);

/** The issue's body: a fixed template, every value the report carries in a block that renders as plain text.
 *  `previous`: the closed issue of the same problem this one follows.
 *  @param {Report} r @param {string} fp @param {number | null} [previous] */
export function issueBody(r, fp, previous = null) {
  const lines = [
    `Reported by ${SOURCE_SAYS[r.source]}${r.tool ? `, after \`${r.tool}\`` : ""}. Node ${r.version} on ${r.os}. Kind: \`${r.kind}\`.`,
    ...(previous !== null ? ["", `Seen again after #${previous} was closed.`] : []),
    "",
    "### Summary",
    fenced(r.summary),
  ];
  for (const [k, head] of SECTIONS) {
    const text = r[k];
    if (text) lines.push("", `### ${head}`, fenced(text));
  }
  if (r.url) lines.push("", "### Page", fenced(r.url));
  const { route } = r;
  if (route) {
    lines.push(
      "",
      "### Route",
      fenced(`${route.method} ${route.host}${route.path}\ninputs: ${route.inputs.length ? route.inputs.join(", ") : "none"}\nwrite: ${route.write}\nsteps: ${route.steps}`),
    );
  }
  if (r.last_error) {
    lines.push("", "### The agent's last failed call", fenced(`${r.last_error.tool}: ${r.last_error.class}${r.last_error.error ? `\n${r.last_error.error}` : ""}`));
  }
  lines.push(
    "",
    "---",
    `Filed by the Unbrowse report relay. Scrubbed on the node and again by the relay: no query strings, input values, cookies, headers, bodies, emails or tokens. Reports of the same problem are counted here instead of opening new issues. Fingerprint \`${fp}\`.`,
  );
  return lines.join("\n");
}

/** The comment a known problem gets, at most once a day: a count and the node's version, and no text a report
 *  carries, so a comment can't be made to say anything.
 *  @param {Report} r @param {number} reports */
export function seenAgainBody(r, reports) {
  return `Seen again: ${reports} reports so far. The latest from ${r.source === "node" ? "a node" : "an agent"}, node ${r.version} on ${r.os}.`;
}
