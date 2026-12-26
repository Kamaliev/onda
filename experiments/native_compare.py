"""Check Rust and reference outputs across the ten-second attention wrap."""
import sys
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from neural_lab import runtime, apply, pair, read, score, np

samples = Path(sys.argv[1])
model = runtime(Path("target/isolator"), "10m", False)
binary = Path("target/release/examples/voice_compare")
with TemporaryDirectory() as temp:
    ref, mix, result = [Path(temp) / name for name in ("ref.f32", "mix.f32", "result.f32")]
    for owner, other in [("Samantha", "Daniel"), ("Milena", "Kathy"), ("Daniel", "Fred")]:
        enrollment = (read(samples / f"{owner}-ref.wav")[:96000] * 0.05).astype("<f4")
        clean, x = pair(read(samples / f"{owner}.wav"), read(samples / f"{other}.wav"), 0)
        clean = np.resize(clean, 192013)
        x = np.resize(x, len(clean)).astype("<f4")
        enrollment.tofile(ref)
        x.tofile(mix)
        subprocess.run([binary, ref, mix, result], check=True)
        native = np.fromfile(result, dtype="<f4").astype(float)
        expected, _, _ = apply(model, enrollment, x)
        a, b = score(native, clean), score(expected, clean)
        if not (abs(a-b) < 0.5 and score(native, expected) > 25 and
                0.95 < np.linalg.norm(native) / np.linalg.norm(expected) < 1.05):
            raise AssertionError(f"Native parity failed for {owner} with {other}")
        print(owner, other, f"SI-SDR Rust {a:.2f} Python {b:.2f}, agreement {score(native,expected):.2f} dB")
