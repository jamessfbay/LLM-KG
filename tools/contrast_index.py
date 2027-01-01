"""Exact sparse changes for frozen filing-choice rules. No outcomes required."""
from collections import Counter, defaultdict


def signatures(queries, mask, policies):
    """Return a multiplicity per exact vector of (case position, changed answer).

    Each key has a posting for every matching option, even when two options
    of the same case match. Such ambiguity preserves the parent answer.
    """
    if type(mask) is not int or not 0 < mask < 1<<27 or not mask&1 or not policies:
        raise ValueError("missing parent or policies")
    wanted = set().union(*policies)
    if (0,0) in wanted:
        raise ValueError("unchanged pair cannot qualify")
    postings = defaultdict(list)
    for i,xs in enumerate(queries):
        if not 2<=len(xs)<=64 or any(type(x) is not int or not 0<=x<1<<27 for x in xs):
            raise ValueError("options")
        base = next((x for x in xs if x&1),xs[0]) & mask
        for j,x in enumerate(xs):
            key = ((x&mask)&~base,base&~x)
            if key in wanted:
                postings[key].append((i,j))
    output = Counter()
    for keys,n in Counter(map(frozenset,policies)).items():
        match = {}
        for key in keys:
            for i,j in postings[key]:
                match[i] = None if i in match else j
        signature = tuple(sorted((i,j) for i,j in match.items() if j is not None))
        output[signature]+=n
    return output
