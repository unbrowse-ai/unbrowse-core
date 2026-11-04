"""What the agent client takes, as the node takes it: the enums of its arguments, an input's value as a string, and
``do``'s and ``do_pages``' arguments checked and put the node's way."""

from __future__ import annotations

from typing import Any, Dict, Literal, Mapping, Optional, Sequence, Union, get_args

from . import _generated as wire

Value = Union[str, int, float, bool]
"""An input's value: sent as a string, a bool as JavaScript writes it."""

BrowserMode = Literal["auto", "if_present", "never"]
"""Whether ``do`` may use the node's browser (see ``do``)."""

_BROWSER_MODES = get_args(BrowserMode)

Verdict = Literal["right", "wrong"]
"""What ``judge`` says of a route's answer."""

ReportKind = Literal["wrong_data", "false_success", "failed", "slow", "confusing", "other"]
"""What kind of problem ``report`` is about (see ``report``)."""

ReportTool = Literal["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"]
"""The tool a ``report`` is about.

``BrowserMode``, ``Verdict``, ``ReportKind`` and ``ReportTool`` are the manifest's own enums (``wire.DoArgs.browser``,
``wire.JudgeArgs.verdict``, ``wire.ReportArgs.kind`` and ``.tool``), which the generator writes inline rather than by
name; tests/test_wire.py checks each against them, so they can't drift."""


def _check_browser(browser: Optional[str]) -> None:
    # Checked here as well as typed: a caller without a type checker gets the reason, not the node's. A wrong value is
    # a mistake in the calling code, so it's a ValueError, never an UnbrowseError (see errors.UnbrowseError).
    if browser is not None and browser not in _BROWSER_MODES:
        raise ValueError(f"browser is auto, if_present or never, not {browser!r}")


def add_do_options(args: wire.DoArgs, browser: Optional[BrowserMode], fields: Optional[Sequence[str]]) -> None:
    """``do``'s and ``do_pages``' options, checked and sent only when they say something: ``auto`` is what the node does
    unasked. ``primitive`` refuses ``never`` on a node that can't honour it."""
    _check_browser(browser)
    if browser == "if_present" or browser == "never":
        args["browser"] = browser
    if fields:
        args["fields"] = list(fields)


def page_arg(p: Union[str, Mapping[str, Any]]) -> wire.DoArgsPagesItem:
    """One of ``do_pages``' pages as the node takes it: a url alone, or with a goal and inputs of its own."""
    if isinstance(p, str) and p:
        return {"url": p}
    if not isinstance(p, Mapping) or not isinstance(p.get("url"), str) or not p["url"]:
        raise ValueError(f"each page is a url, or a mapping with a url, not {p!r}")
    page: wire.DoArgsPagesItem = {"url": p["url"]}
    if p.get("goal"):
        page["goal"] = str(p["goal"])
    if p.get("inputs"):
        page["inputs"] = input_strings(p["inputs"])
    return page


def input_strings(inputs: Optional[Mapping[str, Value]]) -> Dict[str, str]:
    return {k: input_string(v) for k, v in (inputs or {}).items()}


def input_string(v: Value) -> str:
    """An input's value as the node takes it, a string. A bool goes as JavaScript writes it, so both SDKs and the
    framework adapters send the same thing."""
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)


__all__ = ["Value", "BrowserMode", "Verdict", "ReportKind", "ReportTool", "input_string", "add_do_options", "page_arg", "input_strings"]
