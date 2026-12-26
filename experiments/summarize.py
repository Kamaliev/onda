"""Combine measurements, rejecting missing trials and inconsistent mixtures."""
import csv
import itertools
from statistics import median
import sys


def combine(files):
    rows = []
    for path in files:
        with open(path, newline="") as f:
            rows.extend(csv.DictReader(f))
    keys = {(r["owner"], r["other"], r["model"], int(r["other_db"])) for r in rows}
    names = {r["owner"] for r in rows}
    models = ("gentle", "strong", "10m", "22m")
    expected = {(a, b, m, db) for a, b in itertools.permutations(names, 2)
                for m in models for db in (-6, 0, 6)}
    if len(names) != 5 or keys != expected or len(keys) != len(rows):
        raise ValueError("Expected 240 distinct trials for five speakers")
    inputs = {}
    for r in rows:
        k = r["owner"], r["other"], r["other_db"]
        v = float(r["before_db"])
        if abs(inputs.setdefault(k, v) - v) > 0.02:
            raise ValueError(f"Different input mixtures for {k}")
    for m in models:
        trials = [r for r in rows if r["model"] == m]
        def med(key, db=None):
            return round(median(float(r[key]) for r in trials
                                if db is None or int(r["other_db"]) == db), 3)
        print(m, [med("delta_db", db) for db in (-6, 0, 6)],
              sum(float(r["delta_db"]) > 0 for r in trials),
              {k: med(k) for k in ("solo_si_sdr_db", "solo_gain_db", "other_gain_db", "p99_ms", "rtf")},
              file=sys.stderr)
    return rows


if __name__ == "__main__":
    data = combine(sys.argv[1:])
    writer = csv.DictWriter(sys.stdout, fieldnames=data[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(data)
