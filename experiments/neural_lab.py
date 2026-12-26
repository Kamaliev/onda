"""Measure single-owner isolation locally with a pinned Scicom CPU runtime."""
import argparse
import csv
import hashlib
import importlib.util
import sys
import time
from pathlib import Path
from urllib.request import urlopen

import numpy as np
from voice_lab import read, score

REVISION = "e5799ee4a33539658cc349a6d1b063694e382e87"
BASE = f"https://huggingface.co/Scicom-intl/voice-isolator-cpu/resolve/{REVISION}/"
NAMES = ("Samantha", "Daniel", "Fred", "Kathy", "Milena")
MODELS = {"10m": "10m/int8", "22m": "int8"}


def runtime(root, model, fetch):
    manifest = Path(__file__).with_name("isolator.sha256")
    for line in manifest.read_text().splitlines():
        digest, name = line.split()
        if not name.startswith((MODELS[model] + "/", "voice_isolator/")):
            continue
        path = root / name
        if not path.exists() and fetch:
            path.parent.mkdir(parents=True, exist_ok=True)
            with urlopen(BASE + name, timeout=90) as response:
                data = response.read()
            if hashlib.sha256(data).hexdigest() != digest:
                raise ValueError(f"Unexpected download for {name}")
            path.write_bytes(data)
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"Unexpected file {path}")
    spec = importlib.util.spec_from_file_location("onnx_stream", root / "voice_isolator/onnx_stream.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod.OnnxStream(root / MODELS[model], num_threads=1, live_enroll=False)


def apply(stream, enrollment, samples):
    stream.reset()
    stream.set_enrollment(enrollment)
    hop, delay = stream.hop, stream.delay
    padded = np.pad(samples.astype(np.float32), (0, delay + (-(len(samples) + delay)) % hop))
    output = np.empty_like(padded)
    times = []
    for i in range(0, len(padded), hop):
        start = time.perf_counter_ns()
        output[i:i + hop] = stream.push(padded[i:i + hop])
        times.append((time.perf_counter_ns() - start) / 1e6)
    y = output[delay:delay + len(samples)].astype(float)
    if not np.isfinite(y).all():
        raise ValueError("Non-finite model output")
    return y, np.percentile(times, 99), sum(times) * 16 / len(samples)


def rms(x):
    return np.sqrt(np.mean(x ** 2))


def gain(y, x):
    return 20 * np.log10(max(1e-8, rms(y) / rms(x)))


def pair(x, y, db):
    n = min(len(x), len(y))
    clean = x[:n] / rms(x[:n])
    other = y[:n] / rms(y[:n]) * 10 ** (db / 20)
    scale = 0.9 / np.max(np.abs(clean + other))
    return clean * scale, (clean + other) * scale


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("samples", type=Path)
    parser.add_argument("model", choices=MODELS)
    parser.add_argument("--root", type=Path, default=Path("target/isolator"))
    parser.add_argument("--fetch", action="store_true", help="Download pinned runtime and model")
    args = parser.parse_args()
    stream = runtime(args.root, args.model, args.fetch)
    tests = {name: read(args.samples / f"{name}.wav") * 0.05 for name in NAMES}
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow("owner other model other_db before_db after_db delta_db solo_si_sdr_db solo_gain_db other_gain_db p99_ms rtf".split())
    for owner, x in tests.items():
        ref = read(args.samples / f"{owner}-ref.wav") * 0.05
        solo, _, _ = apply(stream, ref, x)
        for other, y in tests.items():
            if owner == other:
                continue
            leak, _, _ = apply(stream, ref, y)
            for db in (0, -6, 6):
                clean, mix = pair(x, y, db)
                result, p99, rtf = apply(stream, ref, mix)
                before, after = score(mix, clean), score(result, clean)
                metrics = [before, after, after-before, score(solo, x), gain(solo, x), gain(leak, y), p99, rtf]
                out.writerow([owner, other, args.model, db, *(round(float(z), 4) for z in metrics)])
                sys.stdout.flush()


if __name__ == "__main__":
    main()
