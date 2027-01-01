"""Validate every archive row before collapsing identical source records."""
from datetime import date
import re


def distinct(groups):
    lines, seen, result = set(), {}, {}
    if not groups:
        raise ValueError("empty archive")
    for m, rows in groups.items():
        if type(m) is not int or not rows:
            raise ValueError("invalid bucket")
        bucket = {}
        for r in rows:
            if (type(r.day) is not int or type(r.settled) is not int or r.day > r.settled
                    or type(r.line) is not int or r.line <= 0 or r.line in lines
                    or not re.fullmatch("[a-f0-9]{64}", r.source)
                    or type(r.label) is not int or r.label not in (0, 1)):
                raise ValueError("invalid case")
            day = date.fromordinal(r.day)
            if day.year*12+day.month-1 != m:
                raise ValueError("booking month mismatch")
            signature = r.day, r.settled, r.features, r.label
            if seen.setdefault(r.source, signature) != signature:
                raise ValueError("conflicting source")
            lines.add(r.line)
            bucket[r.source] = r
        result[m] = list(bucket.values())
    return result
