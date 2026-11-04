"""The names kept so code written for an older node or an earlier SDK still runs: ``do``'s and ``call``'s ``pays_usd``
and ``pays``, ``agent_create``'s ``cap_unb`` and ``CallResult.paid_unb``. The package is published, so a name it has
shipped stays until a release says it goes; each says so, in one shape, through ``deprecated``."""

from __future__ import annotations

import warnings


def deprecated(old: str, instead: str, stacklevel: int = 3) -> None:
    """Warns, as a ``DeprecationWarning`` pointing at the caller's line, that ``old`` is deprecated and what to do
    ``instead``. ``stacklevel`` counts from here: 3 is the caller of the function that calls this."""
    warnings.warn(f"{old} is deprecated: {instead}", DeprecationWarning, stacklevel=stacklevel)
