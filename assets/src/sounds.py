#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-SA-4.0
#
# sounds.py - synthesizes Warpine's alarm sounds (ADR-0141) into
# assets/sounds/: WinAlarm's WA_WARNING, WA_NOTE and WA_ERROR.
#
# Warpine's own sounds: each is a few sine tones with their overtones, a
# soft attack and an exponential fade, written as 16-bit mono PCM at
# RATE Hz. Run it from the repository root after changing one:
# python3 assets/src/sounds.py (the standard library only); commit the
# WAVs it writes with it. The output is the same on every run.
import math
import os
import struct
import wave

RATE = 22050
OUT = os.path.join(os.path.dirname(__file__), "..", "sounds")
PEAK = 0.45            # of full scale: alarms are not loud
ATTACK = 0.004         # seconds to full level
OVERTONES = ((1, 1.0), (2, 0.35), (3, 0.12))


def tone(freq, start, length, decay):
    """(start, length, sample function) of a tone that fades by `decay` per second."""
    def sample(t):
        if t < 0 or t >= length:
            return 0.0
        env = min(1.0, t / ATTACK) * math.exp(-decay * t)
        return env * sum(a * math.sin(2 * math.pi * freq * k * t) for k, a in OVERTONES)
    return start, length, sample


def write(name, tones):
    total = max(s + l for s, l, _ in tones)
    n = int(total * RATE)
    mix = [sum(f(i / RATE - s) for s, _, f in tones) for i in range(n)]
    top = max(abs(v) for v in mix) or 1.0
    pcm = b"".join(struct.pack("<h", round(v / top * PEAK * 32767)) for v in mix)
    with wave.open(os.path.join(OUT, name + ".wav"), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(pcm)


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    # Note: one bright chime.
    write("note", [tone(1046.5, 0.0, 0.35, 9.0)])
    # Warning: two chimes falling a fourth.
    write("warning", [tone(880.0, 0.0, 0.25, 10.0), tone(659.3, 0.14, 0.35, 8.0)])
    # Error: two low tones, short and close, the second lower.
    write("error", [tone(311.1, 0.0, 0.16, 6.0), tone(233.1, 0.17, 0.3, 6.0)])
