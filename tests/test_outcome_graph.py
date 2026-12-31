import copy
import unittest

from tools.outcome_graph import validate


def outcome(case, source, observed, settled):
    return {
        "case": case, "source": source * 64, "observed_at": observed,
        "settled_at": settled, "production_authorized": False,
    }


class OutcomeGraphTests(unittest.TestCase):
    def setUp(self):
        self.train = outcome("early", "a", 1, 9)
        self.evaluation = outcome("late", "b", 10, 12)

    def test_boundaries_and_purity(self):
        train = [self.train, outcome("other", "C", 8, 8)]
        evaluation = [outcome("last", "d", 11, 11), self.evaluation]
        train[1]["extra"] = {"labels": [1, 2]}
        before = copy.deepcopy((train, evaluation))
        self.assertIs(validate(train, evaluation, 10), True)
        self.assertEqual((train, evaluation), before)
        for cutoff in (8, 9, 11, 12):
            self.assertIs(validate(train, evaluation, cutoff), False)

    def test_no_overlap_even_with_different_times(self):
        for change in ({"case": "early"}, {"source": "a" * 64}, {"source": "A" * 64}):
            other = dict(self.evaluation, **change)
            with self.subTest(change=change):
                self.assertIs(validate([self.train], [other], 10), False)

    def test_repeated_and_conflicting_evidence_within_either_split(self):
        for row in (self.train, self.evaluation):
            for change in ({}, {"case": "new"}, {"source": "c" * 64}, {"label": "new"}):
                duplicate = dict(row, **change)
                train, evaluation = [self.train], [self.evaluation]
                rows = train if row is self.train else evaluation
                rows.append(duplicate)
                with self.subTest(row=row, change=change):
                    self.assertIs(validate(train, evaluation, 10), False)
                    rows.reverse()
                    self.assertIs(validate(train, evaluation, 10), False)

    def test_invalid_splits_and_cutoff(self):
        for rows in (None, {}, (), [], [None], [1], [[]], [{}]):
            self.assertIs(validate(rows, [self.evaluation], 10), False)
            self.assertIs(validate([self.train], rows, 10), False)
        for cutoff in (None, "10", 10.0, True, 0, -1):
            self.assertIs(validate([self.train], [self.evaluation], cutoff), False)

    def test_invalid_records(self):
        invalid = {
            "case": ("", " ", "early ", "\ud800", 1, []),
            "source": ("c" * 63, "d" * 65, "z" * 64, None, []),
            "observed_at": (True, 0, -1, "1", 1.0, 10),
            "settled_at": (True, 0, -1, "9", 9.0),
            "production_authorized": (True, 0, None, "false"),
        }
        for key, values in invalid.items():
            row = dict(self.train)
            del row[key]
            with self.subTest(missing=key):
                self.assertIs(validate([row], [self.evaluation], 10), False)
            for value in values:
                row = dict(self.train, **{key: value})
                with self.subTest(key=key, value=value):
                    self.assertIs(validate([row], [self.evaluation], 10), False)
        self.assertIs(validate([self.train], [dict(self.evaluation, settled_at=9)], 10), False)
        for key in (1, "", " "):
            self.assertIs(validate([{**self.train, key: 1}], [self.evaluation], 10), False)
