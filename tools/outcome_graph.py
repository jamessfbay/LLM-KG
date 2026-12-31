"""Pure split validation for previously verified offline outcome bodies."""

import re


def validate(train: list[dict], evaluation: list[dict], cutoff: int) -> bool:
    """Require two nonempty, time-separated sets with globally unique evidence."""
    if type(cutoff) is not int or cutoff <= 0:
        return False

    cases, sources = set(), set()
    for rows, training in ((train, True), (evaluation, False)):
        if type(rows) is not list or not rows:
            return False
        for row in rows:
            if type(row) is not dict or row.get("production_authorized") is not False:
                return False
            if any(type(key) is not str or not key.strip() for key in row):
                return False
            case = row.get("case")
            source = row.get("source")
            observed = row.get("observed_at")
            settled = row.get("settled_at")
            if type(case) is not str or not case or case != case.strip() or re.search(r"[\ud800-\udfff]", case):
                return False
            if type(source) is not str or not re.fullmatch(r"[0-9a-fA-F]{64}", source):
                return False
            if type(observed) is not int or type(settled) is not int or not 0 < observed <= settled:
                return False
            if (training and settled >= cutoff) or (not training and observed < cutoff):
                return False

            digest = source.lower()
            if case in cases or digest in sources:
                return False
            cases.add(case)
            sources.add(digest)
    return True
