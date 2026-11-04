"""Every name the package keeps so code written against an earlier release still runs, in one place.

Deprecated, each warning through ``deprecated`` and going in ``REMOVED_IN``:

- ``do(pays_usd=, pays=)`` and ``call(pays_usd=, pays=)``: ignored, since the node pays a route's fee itself
- ``UnbrowseOwner.agent_create(cap_unb=)``: ``cap_usdc``; until then ``agent_create`` also sends the cap as
  ``cap_unb``, the name a node from before the rename reads
- ``CallResult.paid_unb``: ``paid_usdc``
- ``unbrowse.start.bring()``: ``ensure_node()``; ``Started.said()``: ``recent_output()``
- ``unbrowse.cli.route()``: ``program_for()``; ``unbrowse.cli.missing()``: ``programs.missing_programs_hint()``;
  ``unbrowse.cli.make_runnable()``: ``make_programs_runnable()``
- ``unbrowse.adapters.chosen()``: ``tool_specs()``; ``unbrowse.adapters.node_of()``: ``make_tools`` makes the default
  client itself

Kept for good, and so never warned about: ``unbrowse.client``'s error classes, ``CODES`` and ``DEFAULT_NODE`` (the
import paths they were first published under), and ``CallResult.remote`` (a field, always False: removing it would
change the dataclass every caller unpacks).

A deprecated name is left out of its module's ``__all__``: it stays importable by name only.

Read for nodes from before a field or a code, with no release of their own to drop at: ``paid_unb`` (fees before
USDC), a 422 without ``browser_missing`` (the adapters' legacy wording match), a whoami without ``browser``, a node
that ignores ``pages`` or ``browser``. These go with the oldest node the SDK supports, which the node's release notes
set; the README's "Older nodes and older code" lists each and what the client does."""

from __future__ import annotations

import warnings

REMOVED_IN = "0.2.0"
"""The release that takes the deprecated names out."""


def deprecated(old: str, instead: str, stacklevel: int = 3) -> None:
    """Warns, as a ``DeprecationWarning`` pointing at the caller's line, that ``old`` is deprecated, goes in
    ``REMOVED_IN``, and what to do ``instead``. ``stacklevel`` counts from here: 3 is the caller of the function that
    calls this."""
    warnings.warn(f"{old} is deprecated and goes in unbrowse {REMOVED_IN}: {instead}", DeprecationWarning, stacklevel=stacklevel)
