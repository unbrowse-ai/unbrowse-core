"""Whose answer is this, and does it carry the node's mask: the one reader the gate, the QA runner and the promotion
gate ask (UNB-300). Standard library only, no imports of this repository: the promotion gate runs it beside the
release's signing keys.

  off_node(trace)            the tools other than the node's that ran, or "an answer with no call to the node"
  node_replies(lines)        every reply of the node's tools in a client's stream, read whole
  masks(answer, replies)     why an answer is not the site's: `{session}` in the answer, in the node's answer data,
                             or in a route's own site or path

An answer the node's tools did not give is not the node's to score (the nightly bank 45323992199 scored seven answers
right from Bash and WebFetch). `{session}` is the node's placeholder for a value it holds back; an answer or a route
that carries it is not the site's value, whatever a judge reads into it (the gate slice scored routes whose path was
`{session}` right, QA runner run 45404719409).
"""
import json

MASK = "{session}"
# ToolSearch only loads the node's own tools' schemas (Claude Code defers an MCP server's tools behind it): it reads no
# site, so it is not answering from elsewhere.
LOADS_TOOLS = frozenset({"ToolSearch"})
NODE_TOOL = "mcp__unbrowse"
ROUTE_HOWS = ("called", "learned", "network")


def node_calls(trace):
    return [c for c in trace or [] if str(c.get("tool", "")).startswith(NODE_TOOL)]


def off_node(trace, answered=True):
    """None when the node's tools gave the answer; else why not. `answered`: the run ended with an answer to score."""
    other = sorted({str(c.get("tool")) for c in trace or []
                    if not str(c.get("tool", "")).startswith(NODE_TOOL) and c.get("tool") not in LOADS_TOOLS})
    if other:
        return ", ".join(other)
    if answered and not node_calls(trace):
        return "an answer with no call to the node"
    return None


def _text(content):
    if isinstance(content, str):
        return content
    return "".join(x.get("text", "") for x in (content or []) if isinstance(x, dict))


def node_replies(lines):
    """Every reply of the node's tools in a client's stream, read whole (the gate's trace keeps 4000 characters, and a
    reply's `result.browser` sits after its data): its how, route site and path, and whether the browser answered."""
    names, out = {}, []
    for line in lines:
        try:
            ev = json.loads(line)
        except (json.JSONDecodeError, TypeError):
            continue
        if not isinstance(ev, dict):
            continue
        for b in (ev.get("message") or {}).get("content") or []:
            if not isinstance(b, dict):
                continue
            if b.get("type") == "tool_use":
                names[b.get("id")] = b.get("name", "")
            elif b.get("type") == "tool_result" and names.get(b.get("tool_use_id"), "").startswith(NODE_TOOL):
                text = _text(b.get("content"))
                try:
                    reply = json.loads(text)
                except (json.JSONDecodeError, TypeError):
                    reply = None
                tool = names[b["tool_use_id"]]
                if not isinstance(reply, dict):
                    out.append({"tool": tool, "json": False, "mask": MASK in (text or "")})
                    continue
                if reply.get("how") == "pages" and isinstance(reply.get("pages"), list):
                    # A batch answers each page as its own value; an entry carries how and ok, and browser only if
                    # the node says it.
                    for page in reply["pages"]:
                        if isinstance(page, dict):
                            out.append({"tool": tool, "json": True, "how": page.get("how"), "site": None,
                                        "path": None, "ok": page.get("ok"), "browser": page.get("browser"),
                                        "mask": MASK in json.dumps(page.get("data"))})
                    continue
                route = reply.get("route") if isinstance(reply.get("route"), dict) else {}
                result = reply.get("result") if isinstance(reply.get("result"), dict) else {}
                out.append({"tool": tool, "json": True, "how": reply.get("how"),
                            "site": route.get("site"), "path": route.get("path"),
                            "ok": result.get("ok"), "browser": result.get("browser"),
                            "mask": MASK in json.dumps(result.get("data"))})
    return out


def masks(answer, replies=()):
    """The mask rules, each a reason: an answer carrying any of them is not the site's answer."""
    found = []
    if MASK in json.dumps(answer or {}, ensure_ascii=False):
        found.append("answer_mask: the answer says {session} where a value of the site's stood")
    if any(r.get("mask") for r in replies):
        found.append("reply_mask: the node's own answer says {session} where a value of the site's stood")
    if any(MASK in str(r.get("site") or "") or MASK in str(r.get("path") or "") for r in replies):
        found.append("route_mask: a route's own site or path is {session}")
    return found
