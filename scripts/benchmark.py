"""Produce the same 48 kHz mono diagnostic input on each runner and collect timings."""
from pathlib import Path
import math
import os
import struct
import subprocess
import wave

root = Path(__file__).resolve().parents[1]
output = root / "target" / "benchmark.wav"
exe = root / "target" / "release" / ("onda.exe" if os.name == "nt" else "onda")
with wave.open(str(output), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", ""))
    block = bytearray()
    for i in range(48000):
        t = i / 48000
        pulse = math.sin(math.pi * 4 * t) ** 2
        value = pulse * sum(math.sin(2 * math.pi * 150 * n * t) / n for n in range(1, 12))
        block.extend(struct.pack("<h", round(value * 6000)))
    wav.writeframes(block * 10 + bytes(48000 * 2 * 2))
csv = Path(str(output) + ".csv")
csv.unlink(missing_ok=True)
subprocess.run([exe, output], check=True, cwd=root)
print(csv.read_text())
