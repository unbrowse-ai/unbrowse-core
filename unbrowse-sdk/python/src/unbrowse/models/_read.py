"""Reading one field of a wire record as the type the manifest gives it. Every model's ``of`` takes the record as a
``Mapping[str, Any]`` and reads each field through these, so a field missing, renamed or of another type reads as left
out (None, or the field's empty value), never as a wrong type in a typed field, and never as a raw Python error. A
nested record the parent may lack is read with ``optional_of``, the one shape for every optional nested model."""

from __future__ import annotations

from typing import Any, Callable, Collection, List, Mapping, Optional, TypeVar

T = TypeVar("T")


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


def int_of(d: Mapping[str, Any], key: str) -> int:
    """``d[key]`` as a whole number when it's a number; 0 when it's missing or anything else."""
    v = number_of(d, key)
    return int(v) if v is not None else 0


def record_of(d: Mapping[str, Any], key: str) -> Mapping[str, Any]:
    """``d[key]`` when it's a record; an empty one when it's missing or anything else."""
    v = d.get(key)
    return v if isinstance(v, dict) else {}


def records_in(v: Any) -> List[Mapping[str, Any]]:
    """The records in the list ``v``, passing over anything in it that isn't one; none when ``v`` isn't a list."""
    return [x for x in v if isinstance(x, dict)] if isinstance(v, list) else []


def records_of(d: Mapping[str, Any], key: str) -> List[Mapping[str, Any]]:
    """The records in the list ``d[key]``, passing over anything in it that isn't one."""
    return records_in(d.get(key))


def texts_of(d: Mapping[str, Any], key: str) -> List[str]:
    """The strings in the list ``d[key]``, passing over anything in it that isn't one."""
    v = d.get(key)
    return [x for x in v if isinstance(x, str)] if isinstance(v, list) else []


def optional_of(read: Callable[[Mapping[str, Any]], Optional[T]], d: Mapping[str, Any], key: str) -> Optional[T]:
    """``d[key]`` read with ``read`` (a model's ``of``) when it's a record with something in it; None when it's
    missing, empty or anything else."""
    v = d.get(key)
    return read(v) if isinstance(v, dict) and v else None


def choice_of(d: Mapping[str, Any], key: str, choices: Collection[T]) -> Optional[T]:
    """``d[key]`` when it's one of ``choices``; None when it's missing or anything else."""
    v = d.get(key)
    for c in choices:
        if v == c:
            return c
    return None
