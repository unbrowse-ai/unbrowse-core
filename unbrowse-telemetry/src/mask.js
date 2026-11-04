// How a host, a path and a URL go public in a report: by the same rules as the node's report.rs (mask_host,
// template_path), and counted, by kind, in a tally.

/** What a scrub can mask.
 *  @typedef {"vault" | "email" | "ip" | "number" | "hex" | "token" | "query" | "login" | "url" | "secret" | "subdomain" | "internal" | "path"} MaskKind */
/** What a scrub masked, by kind (`{ email: 1, query: 2 }`). The node's scrub counts it to say what it took out; the
 *  relay's loops keep the count so they stay line for line the node's, though the relay (whose pass is the second)
 *  reads none. maskHost, templatePath and scrub make their own when none is passed.
 *  @typedef {Partial<Record<MaskKind, number>>} Tally */

/** @param {string} c */
function isHex(c) {
  return /^[0-9A-Fa-f]$/.test(c);
}

/** @param {Tally} tally @param {MaskKind} kind */
export function countMask(tally, kind) {
  tally[kind] = (tally[kind] ?? 0) + 1;
}

/** @param {string} s */
export function isIpv4(s) {
  const bare = s.replace(/:[0-9]+$/, "");
  const parts = bare.split(".");
  return parts.length === 4 && parts.every((p) => /^[0-9]{1,3}$/.test(p));
}

/** An IPv6 address: groups of 1 to 4 hex digits split by `:`, eight of them, or fewer with one `::`.
 *  @param {string} s */
export function isIpv6(s) {
  const halves = s.split("::");
  if (halves.length > 2) return false;
  const groups = (/** @type {string} */ h) => (h === "" ? [] : h.split(":"));
  const all = halves.flatMap(groups);
  if (!all.every((g) => g.length >= 1 && g.length <= 4 && Array.from(g).every(isHex))) return false;
  return halves.length === 2 ? all.length < 8 : all.length === 8;
}

/** A host as a report keeps it, read from the name alone: an address is `[ip]`; a single name, or a host on a port
 *  other than the web's (80, 443), is a machine's, `[internal]`; and the labels left of the site's own name (the
 *  last two, or three under a short second level such as co.uk) are `*`, since a company's or a person's name is
 *  what goes there. Masks are kept. `withPort`: whether a trailing `:digits` is read as a port (false when the caller
 *  has split the host from what follows it already).
 *  @param {string} host @param {Tally} [tally] @param {{ withPort?: boolean }} [how] */
export function maskHost(host, tally = {}, { withPort = true } = {}) {
  let h = host.toLowerCase().replace(/\.$/, "");
  if (!h) return h;
  if (/^\[[a-z]+\]$/.test(h)) return h;
  if (h.startsWith("[")) {
    countMask(tally, "ip");
    return "[ip]";
  }
  let port = "";
  const m = withPort ? /^(.*):([0-9]+)$/.exec(h) : null;
  if (m) {
    h = m[1];
    port = m[2];
  }
  if (isIpv4(h) || isIpv6(h)) {
    countMask(tally, "ip");
    return "[ip]";
  }
  const labels = h.split(".");
  if (labels.length === 1 || labels.some((l) => !l) || (port && port !== "80" && port !== "443")) {
    countMask(tally, "internal");
    return "[internal]";
  }
  const keep = labels.length >= 3 && labels[labels.length - 2].length <= 3 ? 3 : 2;
  if (labels.length > keep) {
    if (labels[0] !== "*" || labels.length > keep + 1) countMask(tally, "subdomain");
    return `*.${labels.slice(-keep).join(".")}`;
  }
  return h;
}

/** A URL's parts: its scheme, its authority (login and host), its path, and the rest (query and fragment); null when
 *  it isn't `scheme://…`.
 *  @param {string} u @returns {{ scheme: string, host: string, path: string, rest: string } | null} */
export function splitUrl(u) {
  const m = /^([A-Za-z][A-Za-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(.*)$/s.exec(u);
  return m ? { scheme: m[1], host: m[2], path: m[3], rest: m[4] } : null;
}

const DICTIONARY_SEGMENT = /^[a-z]+(?:[-_.][a-z]+)*$/;

/** A path as a report keeps a route's or a page's: each segment kept only when it is a template (`{name}`), a mask,
 *  a version (`v2`) or plain lowercase words of 32 characters or fewer; else `{number}` or `{id}`. A handle, a
 *  name with digits, an id or a file named for someone never reads through.
 *  @param {string} path @param {Tally} [tally] */
export function templatePath(path, tally = {}) {
  return path
    .split("/")
    .map((seg) => {
      if (!seg || /^\{[A-Za-z0-9_.\-[\]]+\}$/.test(seg) || /^\[[a-z]+\]$/.test(seg) || /^v[0-9]{1,3}$/.test(seg)) return seg;
      if (seg.length <= 32 && DICTIONARY_SEGMENT.test(seg)) return seg;
      countMask(tally, "path");
      return /^[0-9]+$/.test(seg) ? "{number}" : "{id}";
    })
    .join("/");
}
