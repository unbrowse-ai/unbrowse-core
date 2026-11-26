"""Whose answer is this, and does it carry the node's mask: the one reader the gate, the QA runner and the promotion
gate ask (UNB-300). Standard library only, no imports of this repository: the promotion gate runs it beside the
release's signing keys.

  off_node(trace)            the tools other than the node's that ran, or "an answer with no call to the node"
  node_replies(lines)        every reply of the node's tools in a client's stream, read whole
  masks(answer, replies)     why an answer is not the site's: `{session}` in the answer, anywhere in a node's reply
                             but its route's account of the call, or in a route's own site or path, however encoded

An answer the node's tools did not give is not the node's to score (the nightly bank 45323992199 scored seven answers
right from Bash and WebFetch). `{session}` is the node's placeholder for a value it holds back; an answer or a route
that carries it is not the site's value, whatever a judge reads into it (the gate slice scored routes whose path was
`{session}` right, QA runner run 45404719409).
"""
import html
import json
from urllib.parse import unquote

MASK = "{session}"
# ToolSearch only loads the node's own tools' schemas (Claude Code defers an MCP server's tools behind it): it reads no
# site, so it is not answering from elsewhere.
LOADS_TOOLS = frozenset({"ToolSearch"})
# The node's own server, and only it: "mcp__unbrowse" alone is also the start of another server's tools
# (mcp__unbrowse-brain__*), which read no site.
NODE_TOOL = "mcp__unbrowse__"
ROUTE_HOWS = ("called", "learned", "network")


def carries_mask(value):
    """Whether {session} stands anywhere in a value, however it is written: as is, inside a JSON string, URL-encoded
    (once or more, `%7Bsession%7D`, `%257B…`) or as HTML entities (UNB-300 red team, 25 Nov 2026)."""
    text = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
    for _ in range(4):
        if MASK in text or MASK in html.unescape(text):
            return True
        decoded = unquote(text)
        if decoded == text:
            return False
        text = decoded
    return MASK in text


def address(path):
    """A route's path as an address: its pieces, without the query. A query's values are the call's parameters, and
    the route's account of one the jar supplies (a search key the site hands every visitor, `x-algolia-api-key`) is
    rightly `{session}`, as a header's is; a piece of the path standing as `{session}` means the node cannot say what it
    calls (combined slice 45487804941: Hacker News answered right through `…/query?x-algolia-api-key={session}`)."""
    return str(path or "").split("?", 1)[0].split("#", 1)[0]


def _answer_fields(reply, tool):
    # Route parameters describe what the jar supplies. Walk candidates describe observed requests, including
    # transient values in unrelated traffic. A chosen route's site and path are checked separately in masks().
    omitted = ("route", "candidates") if tool == NODE_TOOL + "unbrowse_walk" else ("route",)
    return {key: value for key, value in reply.items() if key not in omitted}


def node_calls(trace):
    return [c for c in trace or [] if str(c.get("tool", "")).startswith(NODE_TOOL)]


def off_node(trace, answered=True):
    """None when the node's tools gave the answer; else why not. `answered`: the run ended with an answer to score."""
    other = sorted({str(c.get("tool")) for c in trace or []
                    if not str(c.get("tool", "")).startswith(NODE_TOOL) and c.get("tool") not in LOADS_TOOLS})
    if other:
        return ", ".join(other)
    if answered:
        calls = node_calls(trace)
        if not calls:
            return "an answer with no call to the node"
        if not any(c.get("result") and not c.get("is_error") for c in calls):
            return "an answer with no usable reply from the node"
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
                call_id = b["tool_use_id"]
                tool = names[call_id]
                if not isinstance(reply, dict):
                    out.append({"tool": tool, "json": False, "mask": carries_mask(text or "")})
                    continue
                if reply.get("how") == "pages" and isinstance(reply.get("pages"), list):
                    # A batch answers each page as its own value; an entry carries how and ok, and browser only if
                    # the node says it.
                    for page in reply["pages"]:
                        if isinstance(page, dict):
                            out.append({"tool": tool, "call_id": call_id, "json": True, "batch": True, "how": page.get("how"), "site": None,
                                        "path": None, "ok": page.get("ok") if not b.get("is_error") else False,
                                        "browser": page.get("browser"),
                                        "mask": carries_mask(_answer_fields(page, tool))})
                    continue
                route = reply.get("route") if isinstance(reply.get("route"), dict) else {}
                result = reply.get("result") if isinstance(reply.get("result"), dict) else {}
                how = reply.get("how")
                if tool == NODE_TOOL + "unbrowse_call":
                    how = how or "called"
                    if "ok" in reply:
                        result = reply
                out.append({"tool": tool, "call_id": call_id, "json": True, "how": how,
                            "site": route.get("site"), "path": route.get("path"),
                            "route_id": route.get("id") or reply.get("route_id"),
                            "ask": reply.get("ask"), "ignored_inputs": result.get("ignored_inputs", []),
                            "ok": result.get("ok") if not b.get("is_error") else False, "browser": result.get("browser"),
                            "mask": carries_mask(_answer_fields(reply, tool))})
    return out


def answered_values(replies):
    """Successful route replies in invocation order, including each answered page of a batch."""
    return [r for r in replies if r.get("ok") is True and r.get("how") in ROUTE_HOWS]


def browserless_second(count, last_browser):
    if count < 2:
        return f"{count} value(s) answered, so a second value without the browser is unproven"
    if last_browser is True:
        return "the last value still needed the browser"
    if last_browser is not False:
        return "the last value's reply does not say whether the browser answered"
    return ""


def masks(answer, replies=()):
    """The mask rules, each a reason: an answer carrying any of them is not the site's answer."""
    found = []
    if carries_mask(answer or {}):
        found.append("answer_mask: the answer says {session} where a value of the site's stood")
    if any(r.get("mask") for r in replies):
        found.append("reply_mask: the node's own answer says {session} where a value of the site's stood")
    if any(carries_mask(str(r.get("site") or "")) or carries_mask(address(r.get("path"))) for r in replies):
        found.append("route_mask: a route's own site or path is {session}")
    return found
