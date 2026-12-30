"""Pure, fail-closed resolution of claim evidence; no KG reads or writes."""

import re


_FIELDS = frozenset({
    "case", "scope", "receipt", "source", "claim", "observed_at", "expires_at",
})
_DIGEST = re.compile(r"[0-9a-f]{64}")


def _nonempty_string(value):
    return isinstance(value, str) and bool(value.strip())


def resolve(rows, case, scope, now):
    """Resolve a nonempty list of exact-schema evidence dictionaries.

    Malformed inputs (including missing evidence or fields) raise ValueError.
    Times must be integers, excluding booleans. All rows are validated before
    resolution; unrelated rows are rejected rather than silently filtered.

    Hold reasons, in priority order, are receipt_conflict, case_mismatch,
    scope_mismatch, not_yet_valid, stale, and claim_conflict. Holds disclose no
    references. Exact repeats are deduplicated; success has reason "resolved"
    and sorted unique receipt IDs. Inputs are never modified.
    """
    if not _nonempty_string(case) or not _nonempty_string(scope):
        raise ValueError("case and scope must be nonempty strings")
    if type(now) is not int:
        raise ValueError("now must be an integer epoch second")
    if type(rows) is not list or not rows:
        raise ValueError("rows must be a nonempty list")

    for row in rows:
        if type(row) is not dict or row.keys() != _FIELDS:
            raise ValueError("each row must be a dictionary with exactly the required fields")
        for field in ("case", "scope", "source"):
            if not _nonempty_string(row[field]):
                raise ValueError(field + " must be a nonempty string")
        for field in ("receipt", "claim"):
            if not isinstance(row[field], str) or _DIGEST.fullmatch(row[field]) is None:
                raise ValueError(field + " must be a lowercase SHA256 digest")
        for field in ("observed_at", "expires_at"):
            if type(row[field]) is not int:
                raise ValueError(field + " must be an integer epoch second")

    receipts = {}
    conflicts = False
    for row in rows:
        receipt = row["receipt"]
        if receipt in receipts and receipts[receipt] != row:
            conflicts = True
        receipts[receipt] = row

    checks = (
        (conflicts, "receipt_conflict"),
        (any(row["case"] != case for row in rows), "case_mismatch"),
        (any(row["scope"] != scope for row in rows), "scope_mismatch"),
        (any(row["observed_at"] > now for row in rows), "not_yet_valid"),
        (any(row["expires_at"] <= now for row in rows), "stale"),
        (len({row["claim"] for row in rows}) != 1, "claim_conflict"),
    )
    for failed, reason in checks:
        if failed:
            return {"status": "hold", "reason": reason, "references": []}
    return {"status": "ok", "reason": "resolved", "references": sorted(receipts)}
