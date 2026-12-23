"""Cargo's version requirements, enough to resolve the crates.io index and read
RustSec's affected ranges: ``^``, ``~``, ``=``, ``>``, ``>=``, ``<``, ``<=``,
wildcards (``*``, ``1.*``, ``1.2.x``), a bare version as a caret, and
comparators joined by commas. Pre-release versions follow the ``semver``
crate's rule: one matches a requirement only if some comparator names a
pre-release on the same ``major.minor.patch``.

Standard library only. ``python3 semver_req.py`` runs the self-test.
"""

from __future__ import annotations

import re
from functools import cache

_VERSION = re.compile(r"^\s*v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?\s*$")
_COMPARATOR = re.compile(
    r"^\s*(>=|<=|>|<|=|\^|~)?\s*v?"
    r"(\d+|\*|x|X)(?:\.(\d+|\*|x|X))?(?:\.(\d+|\*|x|X))?"
    r"(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?\s*$"
)


def _pre_key(pre: str | None) -> tuple:
    # A release sorts after its pre-releases; numeric identifiers sort before
    # alphanumeric ones, and numerically among themselves.
    if not pre:
        return (1,)
    parts = []
    for p in pre.split("."):
        parts.append((0, int(p), "") if p.isdigit() else (1, 0, p))
    return (0, tuple(parts))


@cache
def parse_version(text: str) -> tuple | None:
    """A sort key for a version, ``(major, minor, patch, pre_key, pre)``, or None."""
    m = _VERSION.match(text)
    if not m:
        return None
    major, minor, patch, pre = int(m[1]), int(m[2]), int(m[3]), m[4]
    return (major, minor, patch, _pre_key(pre), pre)


def _full(major: int, minor: int, patch: int, pre: str | None = None) -> tuple:
    return (major, minor, patch, _pre_key(pre), pre)


def _wild(x: str | None) -> bool:
    return x is None or x in ("*", "x", "X")


@cache
def parse_req(text: str) -> tuple | None:
    """A requirement as a tuple of comparators ``(lo, lo_incl, hi, hi_incl, pre_at)``.

    ``lo``/``hi`` are version keys or None (unbounded); ``pre_at`` is the
    ``(major, minor, patch)`` a pre-release comparator names, else None.
    Returns None for text that is not a requirement.
    """
    text = text.strip()
    if text in ("", "*"):
        return ((None, True, None, False, None),)
    out = []
    for part in text.split(","):
        m = _COMPARATOR.match(part)
        if not m:
            return None
        op, smaj, smin, spat, pre = m[1] or "^", m[2], m[3], m[4], m[5]
        if _wild(smaj):
            out.append((None, True, None, False, None))
            continue
        major = int(smaj)
        minor = None if _wild(smin) else int(smin)
        patch = None if minor is None or _wild(spat) else int(spat)
        if (smin is not None and _wild(smin)) or (spat is not None and _wild(spat)):
            op = "=" if op in ("^", "~", "=") else op  # 1.* and 1.2.x are = partials
        pre_at = (major, minor, patch) if pre and patch is not None else None
        lo = hi = None
        lo_incl, hi_incl = True, False
        if op == "=":
            if patch is not None:
                lo = hi = _full(major, minor, patch, pre)
                hi_incl = True
            elif minor is not None:
                lo, hi = _full(major, minor, 0), _full(major, minor + 1, 0, "0")
            else:
                lo, hi = _full(major, 0, 0), _full(major + 1, 0, 0, "0")
        elif op == "^":
            lo = _full(major, minor or 0, patch or 0, pre)
            if major > 0 or minor is None:
                hi = _full(major + 1, 0, 0, "0")
            elif minor > 0 or patch is None:
                hi = _full(0, minor + 1, 0, "0")
            else:
                hi = _full(0, 0, patch + 1, "0")
        elif op == "~":
            lo = _full(major, minor or 0, patch or 0, pre)
            hi = _full(major + 1, 0, 0, "0") if minor is None else _full(major, minor + 1, 0, "0")
        elif op == ">=":
            lo = _full(major, minor or 0, patch or 0, pre)
        elif op == ">":
            if patch is not None:
                lo, lo_incl = _full(major, minor, patch, pre), False
            elif minor is not None:
                lo = _full(major, minor + 1, 0)
            else:
                lo = _full(major + 1, 0, 0)
        elif op == "<":
            hi = _full(major, minor or 0, patch or 0, pre if patch is not None else "0")
        elif op == "<=":
            if patch is not None:
                hi, hi_incl = _full(major, minor, patch, pre), True
            elif minor is not None:
                hi = _full(major, minor + 1, 0, "0")
            else:
                hi = _full(major + 1, 0, 0, "0")
        out.append((lo, lo_incl, hi, hi_incl, pre_at))
    return tuple(out)


def matches(req: tuple, v: tuple) -> bool:
    """Whether version key ``v`` meets every comparator of ``req``."""
    for lo, lo_incl, hi, hi_incl, _ in req:
        if lo is not None and (v < lo if lo_incl else v <= lo):
            return False
        if hi is not None and (v > hi if hi_incl else v >= hi):
            return False
    if v[4]:  # a pre-release: only if a comparator names one on its major.minor.patch
        return any(c[4] == v[:3] for c in req)
    return True


def _test() -> None:
    V = parse_version

    def ok(req: str, ver: str) -> bool:
        return matches(parse_req(req), V(ver))

    cases = [
        ("^1.2.3", "1.2.3", True),
        ("^1.2.3", "1.9.0", True),
        ("^1.2.3", "2.0.0", False),
        ("^1.2.3", "1.2.2", False),
        ("^0.2.3", "0.2.9", True),
        ("^0.2.3", "0.3.0", False),
        ("^0.0.3", "0.0.3", True),
        ("^0.0.3", "0.0.4", False),
        ("^0.0", "0.0.9", True),
        ("^0.0", "0.1.0", False),
        ("^0", "0.9.9", True),
        ("^0", "1.0.0", False),
        ("1.2", "1.3.0", True),
        ("1", "1.99.0", True),
        ("0.1", "0.1.40", True),
        ("0.1", "0.2.0", False),
        ("~1.2.3", "1.2.9", True),
        ("~1.2.3", "1.3.0", False),
        ("~1", "1.9.0", True),
        ("=1.2.3", "1.2.3", True),
        ("=1.2.3", "1.2.4", False),
        ("=0.2", "0.2.7", True),
        (">= 0.2.23", "0.2.23", True),
        (">= 0.2.23", "0.2.22", False),
        ("< 0.4", "0.3.9", True),
        ("< 0.4", "0.4.0", False),
        ("<= 1.2", "1.2.9", True),
        ("<= 1.2", "1.3.0", False),
        ("> 1.2", "1.2.9", False),
        ("> 1.2", "1.3.0", True),
        (">=1.0, <1.5", "1.4.0", True),
        (">=1.0, <1.5", "1.5.0", False),
        ("*", "3.0.0", True),
        ("1.*", "1.7.0", True),
        ("1.*", "2.0.0", False),
        ("1.2.x", "1.2.5", True),
        ("^1.2.3", "1.3.0-alpha", False),
        ("^1.2.3-rc.1", "1.2.3-rc.2", True),
        ("^1.2.3-rc.1", "1.2.3", True),
        (">= 1.0.0", "1.1.0-beta", False),
        ("^1.0.0-alpha.1", "1.0.0-alpha.beta", True),
        ("^1.0.0-beta.2", "1.0.0-beta.11", True),
        ("^1.0.0-beta.11", "1.0.0-beta.2", False),
    ]
    for req, ver, want in cases:
        assert ok(req, ver) == want, (req, ver, want)
    assert V("1.0.0-alpha") < V("1.0.0-alpha.1") < V("1.0.0-beta") < V("1.0.0")
    assert parse_req("not a req") is None
    print(f"semver_req: {len(cases)} cases ok")


if __name__ == "__main__":
    _test()
