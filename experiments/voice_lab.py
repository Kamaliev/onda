"""Offline two-speaker evaluation using local spectral dictionaries. Requires NumPy."""
import argparse
import time
import wave
from pathlib import Path

import numpy as np

N = 512
HOP = N // 2
WINDOW = np.sin(np.pi * (np.arange(N) + 0.5) / N)


def read(path):
    with wave.open(str(path), "rb") as wav:
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (16000, 1, 2):
            raise ValueError(f"{path} requires mono PCM16, 16 kHz")
        x = np.frombuffer(wav.readframes(16000 * 30), dtype="<i2").astype(float)
    if len(x) < 16000 or np.std(x) < 1:
        raise ValueError(f"{path} needs at least one second of audible speech")
    return (x - x.mean()) / np.std(x)


def spectrum(x):
    padded = np.pad(x, (HOP, N))
    frames = np.lib.stride_tricks.sliding_window_view(padded, N)[::HOP]
    return np.fft.rfft(frames * WINDOW)


def reconstruct(spec, length):
    out = np.zeros(len(spec) * HOP + HOP)
    for i, block in enumerate(np.fft.irfft(spec) * WINDOW):
        out[i * HOP:i * HOP + N] += block
    return out[HOP:HOP + length]


def dictionary(x):
    rows = np.abs(spectrum(x))
    power = np.linalg.norm(rows, axis=1)
    rows = rows[power > power.max() * 0.03]
    rows /= np.linalg.norm(rows, axis=1, keepdims=True)
    # Select diverse spectra, with a fixed memory bound per speaker.
    atoms = [rows[0]]
    similarity = rows @ atoms[0]
    for _ in range(min(len(rows), 80) - 1):
        atoms.append(rows[similarity.argmin()])
        similarity = np.maximum(similarity, rows @ atoms[-1])
    return np.array(atoms)


def separate(mixed, owner, other):
    atoms = np.vstack((owner, other))
    spec = spectrum(mixed)
    # Nonnegative least squares with multiplicative updates.
    projection = np.abs(spec) @ atoms.T
    weights = projection.copy()
    gram = atoms @ atoms.T
    for _ in range(25):
        weights *= projection / (weights @ gram + 1e-8)
    wanted = weights[:, :len(owner)] @ owner
    rest = weights[:, len(owner):] @ other
    mask = wanted**2 / (wanted**2 + rest**2 + 1e-8)
    return reconstruct(spec * mask, len(mixed))


def score(y, clean):
    aligned = clean * ((clean @ y) / (clean @ clean))
    return 10 * np.log10((aligned @ aligned + 1e-10) / (np.sum((y - aligned)**2) + 1e-10))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("owner_ref", "other_ref", "owner_test", "other_test"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    if len({p.resolve() for p in vars(args).values()}) != 4:
        parser.error("Use four different clips")
    a, b, x, y = map(read, vars(args).values())
    n = min(len(x), len(y))
    clean, other = x[:n], y[:n]
    mix = clean + other
    assert np.allclose(mix, reconstruct(spectrum(mix), n))
    dictionaries = dictionary(a), dictionary(b)
    start = time.perf_counter()
    out = separate(mix, *dictionaries)
    elapsed = time.perf_counter() - start
    before, after = score(mix, clean), score(out, clean)
    print(f"SI-SDR {before:.2f} -> {after:.2f} dB, delta {after-before:+.2f} dB, RTF {elapsed*16000/n:.3f}")


if __name__ == "__main__":
    main()
