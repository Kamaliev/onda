"""Compare equal-length PresentMon captures for one game process."""
import csv
import math
import statistics
import sys

def summary(path):
    with open(path, encoding="utf-8-sig", newline="") as stream:
        samples = []
        applications = set()
        for row in csv.DictReader(stream):
            applications.add((row.get("Application"), row.get("ProcessID")))
            value = row.get("MsBetweenPresents") or row.get("FrameTime")
            if value and value != "NA":
                ms = float(value)
                if math.isfinite(ms) and ms > 0:
                    samples.append(ms)
    if len(applications) != 1 or len(samples) < 100:
        raise ValueError(f"{path} requires at least 100 frame times from one process")
    slow = sorted(samples, reverse=True)[:math.ceil(len(samples) / 100)]
    return 1000 / statistics.mean(samples), 1000 / statistics.mean(slow)

if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("python3 experiments/frame_times.py baseline.csv isolation.csv")
    base, voice = map(summary, sys.argv[1:])
    for name, a, b in zip(("FPS", "1% low"), base, voice):
        print(f"{name} {a:.2f} -> {b:.2f} ({(b/a-1)*100:+.2f}%)")
