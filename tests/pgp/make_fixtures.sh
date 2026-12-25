#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Makes this folder's certificates and signatures with GnuPG (2.4), for the
# tests of src/wap/pgp.rs (ADR-0226): one for each rule on keys. The secret
# keys are made for one run and thrown away with their home, so a second
# run makes other files that must pass the same tests. NAME.key is a
# certificate, NAME.sig a detached signature over `message`, NAME.rev a
# revocation.
#
#   tests/pgp/make_fixtures.sh
set -euo pipefail
out=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
export GNUPGHOME=$work/home
mkdir -m 700 "$GNUPGHOME"
trap 'gpgconf --kill all 2>/dev/null || true; rm -rf -- "$work"' EXIT
# The moments of the tests (src/wap/pgp.rs names them too).
made=20250101T000000 signed=20250201T000000 revoked=20250601T000000 late=20250801T000000 extended=20251001T000000
g() { local at=$1; shift; gpg --batch --yes --quiet --no-tty --pinentry-mode loopback --passphrase '' --faked-system-time "$at!" "$@" 2>>"$work/log" || { tail -20 "$work/log" >&2; exit 1; }; }
fpr() { gpg --batch --with-colons --list-keys "=$1" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }'; }
key() { g "$made" --quick-gen-key "$1" "$2" "$3" "$4"; }                   # name, algorithm, usage, life
cert() { g "$extended" --export-options export-minimal --output "$out/$2.key" --export "$(fpr "$1")"; }
sign() { local at=$1 who=$2 file=$3; shift 3; g "$at" --digest-algo SHA512 "$@" --local-user "$(fpr "$who")" --detach-sign --output "$out/$file.sig" "$out/message"; }
printf 'The message the test signatures are over.\n' > "$out/message"

# A primary key that signs, valid for a year; the same extended later.
key good ed25519 cert,sign 1y; cert good good; sign $signed good good; sign $late good good-late
# The signature of a small package (src/wap/sig.rs's test): what is signed
# is worked out here on its own, by ADR-0165's digest and ADR-0226.
python3 -I - "$out/good.key" > "$work/package" <<'P'
import hashlib, struct, sys
sha = lambda b: hashlib.sha256(b).digest()
entries = {b"WAP.TOML": b"[package]\n", b"APP.EXE": b"MZ program", b"LIB/A.DLL": b"MZ dll", b"WAP.KEY": open(sys.argv[1], "rb").read()}
digest = sha(b"".join(struct.pack("<I", len(n)) + n + sha(c) for n, c in sorted(entries.items())))
sys.stdout.buffer.write(b"Warpine Application Package, signature 2\0" + digest)
P
g $signed --digest-algo SHA512 --local-user "$(fpr good)" --detach-sign --output "$out/package.sig" "$work/package"
sign $signed good sha1 --digest-algo SHA1 --allow-weak-digest-algos
sign $signed good text --textmode
sign $signed good critical --sig-notation '!test@example.org=unknown'
sign $signed good notation --sig-notation 'test@example.org=known to nobody'
sign $signed good short-lived --default-sig-expire 1m
# Revoked, for each of gpg's reasons: 0 none, 1 compromised, 2 superseded, 3 no longer used.
for r in 0 1 2 3; do
    printf 'y\n%s\n\ny\n' $r | gpg --no-tty --quiet --yes --pinentry-mode loopback --passphrase '' --faked-system-time "$revoked!" \
        --command-fd 0 --status-fd 2 --output "$work/revoke$r" --gen-revoke "$(fpr good)" 2>>"$work/log"
    cp -r "$GNUPGHOME" "$work/copy"
    GNUPGHOME=$work/copy g "$revoked" --import "$work/revoke$r"
    GNUPGHOME=$work/copy cert good revoked$r
    GNUPGHOME=$work/copy gpgconf --kill all; rm -rf -- "$work/copy"
done
# A signature older than its key.
sign 20241201T000000 good too-early --ignore-time-conflict --ignore-valid-from
g "$extended" --quick-set-expire "$(fpr good)" 3y; cert good extended

# A primary key without an expiry date and a signing subkey with one; the
# subkey revoked (compromised, superseded).
key subkey ed25519 cert never; g "$made" --quick-add-key "$(fpr subkey)" ed25519 sign 1y; cert subkey subkey; sign $signed subkey subkey
for r in 1 2; do
    cp -r "$GNUPGHOME" "$work/copy"
    printf 'key 1\nrevkey\ny\n%s\n\ny\nsave\n' $r | GNUPGHOME=$work/copy gpg --no-tty --quiet --yes --pinentry-mode loopback --passphrase '' \
        --faked-system-time "$revoked!" --command-fd 0 --status-fd 2 --edit-key "$(fpr subkey)" 2>>"$work/log"
    GNUPGHOME=$work/copy cert subkey subkey-revoked$r
    GNUPGHOME=$work/copy gpgconf --kill all; rm -rf -- "$work/copy"
done
# Neither has one.
key never ed25519 cert,sign never; cert never never; sign $signed never never
# A subkey that only encrypts beside a primary key that only certifies:
# nothing here may sign.
key no-signing ed25519 cert 1y; cert no-signing no-signing
# The other algorithms accepted, and one key too short.
for a in rsa3072 nistp256 nistp384 rsa2048; do key $a $a cert,sign 1y; cert $a $a; sign $signed $a $a; done
# Revocations made with SHA-1 (compromised), which gpg makes but does not
# import: NAME.rev is the packet alone.
for k in good rsa3072; do
    printf 'y\n1\n\ny\n' | gpg --no-tty --quiet --yes --pinentry-mode loopback --passphrase '' --faked-system-time "$revoked!" \
        --cert-digest-algo SHA1 --allow-weak-digest-algos --command-fd 0 --status-fd 2 --output "$work/$k.asc" --gen-revoke "$(fpr $k)" 2>>"$work/log"
    gpg --batch --quiet --dearmor < "$work/$k.asc" > "$out/sha1-$k.rev"
done
# Curves and versions that are not: a key of LibrePGP's version 5.
g "$made" --compliance gnupg --quick-gen-key v5 ed448 cert,sign 1y; cert v5 v5; sign $signed v5 v5 --compliance gnupg
# A certificate that binds itself with SHA-1.
g "$made" --cert-digest-algo SHA1 --allow-weak-digest-algos --quick-gen-key sha1-self ed25519 cert,sign 1y; cert sha1-self sha1-self; sign $signed sha1-self sha1-self
# Subkeys bound with SHA-1 (gpg makes no signing one so), and of a kind
# too short.
key sha1-subkey ed25519 cert 1y; g "$made" --cert-digest-algo SHA1 --allow-weak-digest-algos --quick-add-key "$(fpr sha1-subkey)" ed25519 auth 1y
cert sha1-subkey sha1-subkey
key rsa2048-subkey ed25519 cert 1y; g "$made" --quick-add-key "$(fpr rsa2048-subkey)" rsa2048 sign 1y
cert rsa2048-subkey rsa2048-subkey; sign $signed rsa2048-subkey rsa2048-subkey
# A key that signed, and was then made one that only certifies.
key certify-only ed25519 cert,sign 1y; sign $signed certify-only certify-only
printf 'change-usage\ns\nq\nsave\n' | gpg --no-tty --quiet --yes --pinentry-mode loopback --passphrase '' --faked-system-time "$revoked!" \
    --command-fd 0 --status-fd 2 --edit-key "$(fpr certify-only)" 2>>"$work/log"
cert certify-only certify-only
# Its first name revoked for another; the certificate before that too.
key old-name ed25519 cert,sign 1y; g "$signed" --quick-add-uid "$(fpr old-name)" new-name; cert new-name two-names
g "$revoked" --quick-revoke-uid "$(fpr new-name)" old-name; cert new-name renamed; sign $signed new-name renamed
ls -l "$out"
