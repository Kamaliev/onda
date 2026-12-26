"""Align Onda and delay-compensated DeepFilterNet3 mono PCM16 outputs for blind listening."""
from pathlib import Path
import math
import random
import sys
import wave
import array

source, deep, dest = map(Path, sys.argv[1:])
dest.mkdir(parents=True, exist_ok=False)

def read(path, skip):
    with wave.open(str(path), "rb") as wav:
        if (wav.getframerate(), wav.getnchannels(), wav.getsampwidth()) != (48000, 1, 2):
            raise ValueError(f"{path} must be 48 kHz mono PCM16")
        wav.setpos(skip)
        return array.array("h", wav.readframes(wav.getnframes()))

signals = [
    (name, read(f"{source}.{i}.wav", delay))
    for i, (name, delay) in enumerate([("Eco", 480), ("Balanced", 2400), ("Studio", 2400)])
]
signals.append(("DeepFilterNet3", read(deep, 0)))
length = min(len(x) for _, x in signals)
if length == 0:
    raise ValueError("Empty signal")
normalized = []
for name, data in signals:
    x = data[:length]
    rms = math.sqrt(sum(v*v for v in x)/length)
    if rms == 0:
        raise ValueError(f"Silent output from {name}")
    normalized.append((name, [v/rms for v in x]))
gain = min(3000, 32000/max(abs(v) for _, x in normalized for v in x))
random.SystemRandom().shuffle(normalized)
with (dest / "key.txt").open("w") as key:
    for label, (name, x) in zip("ABCD", normalized):
        print(label, name, file=key)
        with wave.open(str(dest / f"{label}.wav"), "wb") as wav:
            wav.setparams((1, 2, 48000, 0, "NONE", ""))
            wav.writeframes(array.array("h", (round(gain*v) for v in x)).tobytes())
