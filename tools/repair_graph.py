"""Pure reverse indexes for observed repair outcomes; no source or log storage."""

import re


_OUTCOMES = frozenset(
    {"first", "model_retry", "assisted_retry", "failed", "unverified"}
)
_TAG = re.compile(r"[a-z][a-z0-9_]*")


def _valid_tag(tag):
    return isinstance(tag, str) and _TAG.fullmatch(tag) is not None


def build_graph(rows):
    """Index validated rows, omitting unverified rows from every output map.

    Raise ValueError for duplicate case IDs or evidence digests across all input
    rows, invalid outcomes, or invalid/duplicate tags within a row. All other
    common-row schema checks belong to the central validator.
    """
    by_tag, by_repo, evidence = {}, {}, {}
    cases, digests = set(), set()
    for row in rows:
        case, digest = row["case"], row["evidence"]
        if case in cases:
            raise ValueError("duplicate case ID")
        if digest in digests:
            raise ValueError("duplicate evidence digest")
        cases.add(case)
        digests.add(digest)
        outcome = row["outcome"]
        if not isinstance(outcome, str) or outcome not in _OUTCOMES:
            raise ValueError("invalid outcome")
        tags = row["failure_tags"]
        seen_tags = set()
        for tag in tags:
            if not _valid_tag(tag):
                raise ValueError("invalid failure tag")
            if tag in seen_tags:
                raise ValueError("duplicate failure tag")
            seen_tags.add(tag)
        if outcome == "unverified":
            continue
        evidence[case] = digest
        by_repo.setdefault(row["repo"], []).append(case)
        for tag in seen_tags:
            by_tag.setdefault(tag, []).append(case)
    return {
        "by_tag": {tag: sorted(by_tag[tag]) for tag in sorted(by_tag)},
        "by_repo": {repo: sorted(by_repo[repo]) for repo in sorted(by_repo)},
        "evidence": {case: evidence[case] for case in sorted(evidence)},
    }


def related(graph, tags, exclude_repo):
    """Match any query tag, excluding a repository case-insensitively.

    Query tags are deduplicated and must follow the failure-tag syntax.
    Results have sorted shared tags and rank by descending shared count, then
    case ID. The graph must have the structure returned by build_graph.
    """
    query = set()
    for tag in tags:
        if not _valid_tag(tag):
            raise ValueError("invalid query tag")
        query.add(tag)
    excluded = {
        case
        for repo, cases in graph["by_repo"].items()
        if repo.casefold() == exclude_repo.casefold()
        for case in cases
    }
    matches = {}
    for tag in sorted(query):
        for case in graph["by_tag"].get(tag, ()):
            if case not in excluded:
                matches.setdefault(case, []).append(tag)
    return [
        {"case": case, "shared": matches[case], "evidence": graph["evidence"][case]}
        for case in sorted(matches, key=lambda case: (-len(matches[case]), case))
    ]
