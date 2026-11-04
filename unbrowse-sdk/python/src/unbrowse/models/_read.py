"""Reading one field of a wire record as the type the manifest gives it: anything else reads as left out."""

from __future__ import annotations

from typing import Any, Mapping, Optional


def text_of(d: Mapping[str, Any], key: str) -> Optional[str]:
    """``d[key]`` when it's a string; None when it's missing or anything else."""
    v = d.get(key)
    return v if isinstance(v, str) else None


def flag_of(d: Mapping[str, Any], key: str) -> Optional[bool]:
    """``d[key]`` when it's a bool; None when it's missing or anything else."""
    v = d.get(key)
    return v if isinstance(v, bool) else None


def number_of(d: Mapping[str, Any], key: str) -> Optional[float]:
    """``d[key]`` as a float when it's a number (never a bool); None when it's missing or anything else."""
    v = d.get(key)
    return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else None
