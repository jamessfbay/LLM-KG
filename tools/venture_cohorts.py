"""Validate cohort separation without pretending cohort dates are disclosure times."""


def validate(train, queries, cutoff):
    if not train or not queries or type(cutoff) is not int:
        raise ValueError("empty cohort or invalid cutoff")
    seen = set()
    for part, before in ((train, True), (queries, False)):
        last = 0
        for cohort, key, _, _ in part:
            if (type(cohort) is not int or cohort < last or (cohort < cutoff) != before
                    or not isinstance(key, str) or not key or key in seen):
                raise ValueError("overlapping, unordered or misplaced entity")
            last = cohort
            seen.add(key)
