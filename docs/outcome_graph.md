# Offline outcome splits

`tools/outcome_graph.py:validate(train, evaluation, cutoff)` takes two nonempty
lists of unchanged bodies from CLAW's outcome verifier and a positive integer
cutoff in epoch seconds. It returns `False` on invalid input without modifying
the lists. Each body must be offline-only and satisfy:

- Training: `0 < observed_at <= settled_at < cutoff`.
- Evaluation: `0 < cutoff <= observed_at <= settled_at`.

Each case ID (exact string) and source digest (case-insensitive hex) must occur
only once across both lists. Exact repeats and conflicting records both fail.
This check uses the supplied timestamps, not a wall clock. It does not verify
pins, authenticate provenance, inspect arbitrary labels, or authorize deployment.
