#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""words.txt from the word list of Android's PinyinIME (ADR-0230):

    git clone https://android.googlesource.com/platform/packages/inputmethods/PinyinIME
    python3 -I make_words.py PinyinIME/jni/data/rawdict_utf16_65105_freq.txt > words.txt

A line of the original is a word, how often it was found, whether it has a
character past GB 2312, and its reading. A line here is a reading and its
words, the most frequent first, each with its frequency as a whole number.
"""
import hashlib
import sys
from collections import defaultdict

COMMIT = "49aebad1c1cfbbcaa9288ffed5161e79e57c3679"
SHA256 = "408700f28a56091fa07f3b849a0f134fbfc71e6b2ae9b3f52973a5b076f599ff"
HEAD = f"""\
# The word list of the Pinyin input method engine (ADR-0230).
# Copyright (c) 2009, The Android Open Source Project
# Licensed under the Apache License, Version 2.0: APACHE2.TXT in the package,
# or http://www.apache.org/licenses/LICENSE-2.0
# Changed by the Warpine project in December 2026 (make_words.py): UTF-8, by
# reading, the frequencies as whole numbers. From
# https://android.googlesource.com/platform/packages/inputmethods/PinyinIME
# jni/data/rawdict_utf16_65105_freq.txt, commit {COMMIT}
"""


def main():
    raw = open(sys.argv[1], "rb").read()
    if hashlib.sha256(raw).hexdigest() != SHA256:
        sys.exit("make_words.py: not the file of the commit it names")
    by_reading = defaultdict(list)
    for line in raw.decode("utf-16").splitlines():
        if line.strip():
            word, frequency, _, *reading = line.split()
            by_reading[tuple(reading)].append((-float(frequency), word))
    out = [HEAD]
    for reading in sorted(by_reading):
        words = " ".join(f"{w} {max(1, round(-f))}" for f, w in sorted(by_reading[reading]))
        out.append(f"{' '.join(reading)}\t{words}\n")
    sys.stdout.buffer.write("".join(out).encode())


main()
