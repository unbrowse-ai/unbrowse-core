"""Unbrowse as tools for agent frameworks, each the node's MCP tool of the same name with its description and input
schema:

- ``unbrowse.adapters.langchain.unbrowse_tools()``: LangChain ``StructuredTool``s (``pip install unbrowse[langchain]``);
- ``unbrowse.adapters.openai_agents.unbrowse_tools()``: OpenAI Agents ``FunctionTool``s
  (``pip install unbrowse[openai-agents]``).

A tool answers what the MCP server would: the node's JSON, as text, or ``{"error", "code"}`` when a call fails, so the
model reads what went wrong instead of the run crashing. Nothing here imports a framework until its module is.

What every adapter shares is here: which tools to give, and running one against the node. Each adapter only wraps
these in its framework's tool type."""

from __future__ import annotations

import json
import re
from typing import Any, Callable, Dict, Iterable, List, Optional, TypeVar

from .._deprecated import deprecated
from .._args import input_string, page_arg
from ..client import UnbrowseNode
from ..errors import BrowserMissingError, UnbrowseError
from ._tools import TOOLS

T = TypeVar("T")

# The tools an adapter gives when ``include`` is left out. ``browse`` (driving the node's browser by hand) and
# ``report`` come only when ``include`` names them.
DEFAULT_TOOLS = ("do", "search", "call", "logins", "whoami")

# A node without a browser can still call the routes it has and other contributors' routes; only walking a page it
# hasn't learned needs one. A node that has the browser add-on names the case itself (``"code": "browser_missing"``,
# which the client raises as BrowserMissingError) and says how to get the browser (``install``). A node from before the
# add-on says it only in its words, which this pattern catches: its one use is that legacy case.
_LEGACY_NO_BROWSER = re.compile(r"has no browser|downloading its browser", re.I)
_WORKS_WITHOUT_BROWSER = "unbrowse_do still calls the routes the node has, and routes other contributors list for the site"


def _browser_hint(e: UnbrowseError) -> str:
    if not isinstance(e, BrowserMissingError):
        # A node from before the add-on, which says it only in words: the hint can only name the way it had then.
        return (
            f"This node has no browser, so it can't walk a page it hasn't learned. {_WORKS_WITHOUT_BROWSER}; ask the owner "
            "to install Chrome, or to download Chrome for Testing in the Unbrowse app's Settings, for the rest."
        )
    if e.browser == "installing":
        return f"The node is fetching its browser now: try again in a minute. Meanwhile {_WORKS_WITHOUT_BROWSER}."
    return (
        f"This node has no browser, so it can't walk a page it hasn't learned. {_WORKS_WITHOUT_BROWSER}; the owner gets "
        f"the browser with `{e.install}` on the node's machine."
    )


def tool_specs(include: Optional[Iterable[str]] = None) -> List[Dict[str, Any]]:
    """The tools ``include`` asks for, by name with or without ``unbrowse_``, in its order (default ``DEFAULT_TOOLS``).
    An unknown name raises, naming the ones there are."""
    out = []
    for n in include if include is not None else DEFAULT_TOOLS:
        short = n[len("unbrowse_"):] if n.startswith("unbrowse_") else n
        if short not in TOOLS:
            raise ValueError(f"no Unbrowse tool {n}: there are {', '.join(TOOLS)}")
        out.append(TOOLS[short])
    return out


def _is_browser_missing(e: UnbrowseError) -> bool:
    return isinstance(e, BrowserMissingError) or bool(_LEGACY_NO_BROWSER.search(str(e)))


def tool_error(e: BaseException) -> Dict[str, Any]:
    """A raised error as the tool's answer, so the model reads what went wrong instead of the run crashing."""
    if not isinstance(e, UnbrowseError):
        return {"error": str(e), "code": "error"}
    if not _is_browser_missing(e):
        return {"error": str(e), "code": e.code}
    return {"error": str(e), "code": "browser_missing", "hint": _browser_hint(e)}


def _is_string_map(schema: Optional[Dict[str, Any]]) -> bool:
    if not schema or schema.get("type") != "object":
        return False
    return (schema.get("additionalProperties") or {}).get("type") == "string"


def _tool_args(node: UnbrowseNode, spec: Dict[str, Any], given: Optional[Dict[str, Any]]) -> Dict[str, Any]:
    """The arguments the model gave, as the node takes them."""
    props = spec["input_schema"]["properties"]
    args: Dict[str, Any] = {}
    for k, v in (given or {}).items():
        # Only the tool's own arguments; a model in non-strict mode may send None for one it leaves out.
        if k not in props or v is None:
            continue
        args[k] = _model_inputs_as_strings(v) if _is_string_map(props[k]) and isinstance(v, dict) else v
    # do's pages carry inputs of their own, which go as the client's do_pages sends them.
    if isinstance(args.get("pages"), list):
        args["pages"] = [_model_page(p) for p in args["pages"]]
    # Every page this client opens is in its own session, as the MCP server keeps each client's: a session the model
    # names is one of this client's.
    if "session" in props:
        args["session"] = f"{node.session}:{args['session']}" if args.get("session") else node.session
    return args


def run_tool(node: UnbrowseNode, spec: Dict[str, Any], given: Optional[Dict[str, Any]]) -> Any:
    """Runs one tool against the node and answers what the MCP server would: the node's own JSON, in its snake case, or
    ``{"error", "code"}`` when the call fails. It never raises for a failed call."""
    try:
        args = _tool_args(node, spec, given)
        # As the MCP server answers a call missing an argument it needs.
        for k in spec["input_schema"].get("required", []):
            if args.get(k) in (None, ""):
                return {"error": f"{spec['name']} needs {k}", "code": "bad_request"}
        return node.primitive(spec["name"], args)
    except Exception as e:  # noqa: BLE001 - every failure is the tool's answer
        return tool_error(e)


def _model_inputs_as_strings(given: Dict[str, Any]) -> Dict[str, str]:
    # A map of strings (a route's inputs): a scalar the model wrote goes as the client sends it (input_string), a list
    # or a record as its JSON.
    return {n: input_string(x) if isinstance(x, (str, int, float, bool)) else json.dumps(x) for n, x in given.items()}


def _model_page(page: Any) -> Any:
    # A page the model wrote, as do_pages sends one: its inputs as strings, and a page that isn't one raises ValueError.
    if isinstance(page, dict) and isinstance(page.get("inputs"), dict):
        page = {**page, "inputs": _model_inputs_as_strings(page["inputs"])}
    return page_arg(page)


def make_tools(make: Callable[[UnbrowseNode, Dict[str, Any]], T], node: Optional[UnbrowseNode] = None, include: Optional[Iterable[str]] = None) -> List[T]:
    """Each tool ``include`` asks for, made by an adapter's ``make`` against ``node`` (default ``Unbrowse()``, which
    reads UNBROWSE_NODE and UNBROWSE_AGENT_TOKEN)."""
    client = node if node is not None else UnbrowseNode()
    return [make(client, spec) for spec in tool_specs(include)]


def chosen(include: Optional[Iterable[str]] = None) -> List[Dict[str, Any]]:
    """Deprecated: ``tool_specs``, under the name it had before."""
    deprecated("unbrowse.adapters.chosen()", "call tool_specs()")
    return tool_specs(include)


def node_of(node: Optional[UnbrowseNode] = None) -> UnbrowseNode:
    """Deprecated: ``make_tools`` makes the default client itself."""
    deprecated("unbrowse.adapters.node_of()", "pass node to make_tools, or leave it out for Unbrowse()")
    return node if node is not None else UnbrowseNode()


def as_text(v: Any) -> str:
    """The answer as text, for frameworks whose tools answer a string."""
    return v if isinstance(v, str) else json.dumps(v)


__all__ = ["DEFAULT_TOOLS", "TOOLS", "tool_specs", "run_tool", "tool_error", "make_tools", "as_text"]
