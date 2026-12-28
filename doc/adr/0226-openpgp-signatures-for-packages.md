# ADR-0226: OpenPGP signatures for packages, and whom the user trusts

- **Status:** Accepted (2026-12-24); all three stages built (2026-12-25)
- **Date:** 2026-12-24
- **Deciders:** the maintainer (OpenPGP as the default trust framework; an expired key warns and does not refuse; no signing with a key that never expires), with Claude (the rest).
- **Amends:** ADR-0165 (item 8 and step 7: `WAP.SIG`, `wap keygen`, an ID keeps its key)
- **Sources:**
  - [RFC 9580](https://www.rfc-editor.org/rfc/rfc9580.html) (OpenPGP);
  - GnuPG's manual page `gpg(1)`;
  - as a design to learn from: Debian's archive signing, `apt-secure(8)`, `sources.list(5)`;
  - the crates [`pgp`](https://github.com/rpgp/rpgp) (rPGP) and [`sequoia-openpgp`](https://gitlab.com/sequoia-pgp/sequoia), their documentation.

## Context

A `.WAP` package may be signed (ADR-0165): `WAP.SIG` holds a raw Ed25519 key and its signature over a digest of the package's files.
Warpine records the first key it sees for each package ID, and refuses a later package of that ID with another key or none. What is missing:

- **No life cycle of a key.** It cannot expire, be revoked or be replaced. A publisher who loses the key can never update the package; one whose key is stolen cannot say so.
- **No trust.** The first key is recorded without a word, so "signed" says only "by the same key as before", never by whom.
- **A key format of Warpine's own,** a secret in a plain file, which no smartcard or key agent knows.

OpenPGP has public answers to the first and the third, and many publishers of Free Software have such a key already.

**How Debian does it.** APT checks one OpenPGP signature on a repository's `InRelease` file, whose hashes cover the indexes, whose hashes cover each `.deb`.
The packages themselves carry no signature that is checked, so `dpkg -i` of a file from elsewhere checks nothing.
A `.WAP` is a single file from anywhere, and there is no Warpine repository: the signature has to stay in the package. Three of APT's ideas do fit:
a key that is good only for the source it was named for (`Signed-By`), a checker that only verifies, and the refusal of weak algorithms.

**GnuPG and the standard have parted.** RFC 9580 defines version 6 keys; GnuPG follows LibrePGP with a version 5 of its own. Version 4 keys are what both read.

## Decision

### 1. OpenPGP is the format; GnuPG is one way to make it

A package is signed with an OpenPGP detached signature.
`wap sign` runs the publisher's `gpg`, so the secret key stays with its agent or smartcard and neither `wap` nor Warpine sees it.
Warpine itself needs no `gpg` on the user's machine:
the check is built in, the same code in `wap verify` and in Warpine (twelve-factor II, dependencies declared and brought along; X, both sides alike).

### 2. In the package

- **`WAP.KEY`:** the signer's certificate (the public key with its self-signatures, subkeys and revocations), binary, at most 64 KB. An ordinary entry, covered by the signature.
- **`WAP.PGP`:** the detached signature, binary, at most 8 KB, exactly one signature.
- **What is signed:** the bytes `Warpine Application Package, signature 2\0` followed by ADR-0165's digest, taken over every entry but `WAP.PGP` and `WAP.SIG`.
  The manifest is among the entries, so the ID, version and permissions are signed.
- `WAP.KEY` without `WAP.PGP`, or the reverse, is a damaged package and refused.

The certificate travels with the package so that nothing has to be fetched. It proves nothing by itself: trust is item 5.

### 3. What is accepted

A verifier with rules of its own, not whatever the library can read:

- **Keys:** version 4 only at first; Ed25519, RSA of 3072 bits or more, NIST P-256 and P-384. Version 6 is added once a signing tool in wide use makes such keys and there are tests for it; version 5 is refused.
- **Hashes:** SHA-256, SHA-384 and SHA-512, for the package's signature and for every self-signature it depends on. RFC 9580 (9.5) forbids accepting recent signatures that depend on MD5, SHA-1 or RIPEMD-160.
- **The signing key** is the primary key or a subkey bound to it, with the signing flag; a subkey needs the embedded binding signature made by itself (5.2.1.8), or another's subkey could be claimed.
- **An unknown critical subpacket** makes a signature invalid.
- **Expiry warns, it does not refuse** (the maintainer's decision).
  When the signing key, its primary key or the signature itself has expired, the signature is still checked in full; if it holds, the package is shown as *not to be trusted:
  the key expired on DATE*, and the user may run it all the same.
  It makes no difference whether the signature claims to be older than the expiry, as that time is the signer's own word. Warpine's clock is the host's.
- **An extended key ends the warning.** A publisher extends a key by a new self-signature with a later date.
  Warpine keeps one certificate for each primary key it has recorded and adds to it what a newer package of the ID or an import (item 5) brings; the newest self-signature that holds decides the date.
  So packages signed long ago are good again without being signed anew, an old copy of the certificate cannot shorten an extended key, and a revocation once seen is never lost.
- **A key that never expires is not for signing packages** (the maintainer's decision).
  The key that makes the signature must have an expiry date, its own or its primary key's, so a publisher may keep a primary key without one and sign with a subkey that expires.
  - `wap sign` refuses such a key before it signs, and names the `gpg --quick-set-expire` command that gives it a date.
  - Warpine warns of a package signed with one as of an expired key's, *not to be trusted: the key never expires*, and the user may run it.
    To refuse it would again be harsher than for an unsigned package. An extended certificate with a date ends this warning too.
- **Revocation:** a key revoked as compromised, or without a reason, makes all its signatures bad. One superseded or retired keeps its earlier ones (5.2.3.31).
- **A signature that does not hold** refuses the package, as today. It is never treated as unsigned.

### 4. An ID keeps its key

As today, but what is recorded is the primary key, so signing subkeys may be changed freely.
The record holds the SHA-256 of the primary key's packet beside its fingerprint, as a version 4 fingerprint is SHA-1.
It is made at the first start, with or without trust, and a later package of the ID signed by another key, or unsigned, is refused.

Changing the primary key needs the user: `warpine --forget-package-key ID`, whose text says what it gives up. A key that vouches for its successor is left open.

### 5. Trust is the user's, for one package ID

- **Warpine's own record,** beside the keys it holds now (`$XDG_STATE_HOME/warpine-package-keys`, which packages may only read).
  `~/.gnupg` is neither read nor written, and its trust values mean nothing here: a key good for a friend's mail is not thereby good for a program.
- **Trust is for a key and an ID together,** as `Signed-By` ties a key to a source. A publisher trusted for `org.example.notes` cannot sign `org.other.bank`.
- **An unknown key is asked about once,** with the full fingerprint, the package's ID and the name in the certificate marked as the signer's own claim. Three answers: trust it for this package, run it this time, do not run it.
- **Where Warpine cannot ask** (no terminal, before stage 3's box), the package runs marked as signed by an unknown key, exactly as an unsigned one runs marked as unsigned.
  To refuse it would make signing worse than not signing, and an attacker would simply remove the signature.
- **An expired key, or one that never expires** (item 3), keeps the trust it was given, but every start warns until a newer certificate mends it:
  on the terminal, and from stage 3 on the desktop. The warning asks nothing, so nothing stops waiting for an answer.
- **By command:**
  `warpine --trust-package ID FINGERPRINT`, `--untrust-package ID`, `--list-package-keys`, and `--import-package-key FILE` for a certificate from `gpg --export`, which is how an extension or a revocation published elsewhere reaches Warpine.
- **No web of trust, and no key server is asked.** Asking one would tell it which programs a user runs. So an extension or a revocation is known only from a newer package or an import; the manual says so.

### 6. What a signature does not do

It says who published a package, not that the package is safe. Unsigned packages still run. Permissions, namespaces and the other rules for packages are the same for all, trusted or not.

### 7. The old signatures

`WAP.SIG` (ADR-0165) is still checked. Its raw keys can have no expiry date, so a package signed only with one draws the warning of a key that never expires.
Its digest covers `WAP.KEY` and `WAP.PGP` like any entry, so a package may carry both: signed with OpenPGP first, then with the old key.
When both hold, an ID recorded with the old key moves to the OpenPGP key, and never back.
`wap sign --old-key KEYFILE` makes such a package; `wap keygen` goes, and nothing else makes new `WAP.SIG` files.

### 8. The library

`pgp` (rPGP), pinned exactly, without default features. Checked on 2026-12-24 with version 0.23.1 and Warpine's own `deny.toml`:
licences, sources and advisories pass.
It is MIT or Apache-2.0, forbids `unsafe` in its own code, and was audited in 2019 and 2024; the second audit's two findings, panics and memory use on malformed input, are fixed.

Its costs, accepted with this record:

- **Size:** its dependency tree has 144 packages, 109 of them new to Warpine, which has 128 now. Most are ciphers that checking a signature never uses. Three are pre-releases.
- **Meaning is ours:** the library gives packets and signature arithmetic and says plainly that expiry, revocation and key flags are the application's work. Item 3 is code of Warpine's own, where a mistake is a security hole.
- **`rsa`'s known timing weakness** concerns secret keys, of which Warpine has none here.

Input is bounded before the library sees it (item 2), a panic in it refuses the package, and the certificate and signature readers get a fuzz target (ADR-0112).

## Alternatives

- **`sequoia-openpgp`:** does item 3's work itself and is what APT's checker is built on.
  LGPL-2.0-or-later, which fits the GPL but not `deny.toml`'s present list; by default it needs the C library Nettle, and its all-Rust backend is an option it does not choose by default.
  The first alternative if the library's rules turn out better than ours could be.
- **Running `gpgv` or `sqv`:** little code, but a host tool that may be missing or differ between hosts, against twelve-factor II, and one more program inside the sandbox's rules.
- **Reading only what is needed ourselves,** over the `ed25519-dalek` and `sha2` Warpine has: no new crates, but Ed25519 keys only, and a packet parser of our own.
- **Keeping the raw keys and adding expiry and revocation:** a second OpenPGP, known to nobody.
- **A signed repository, as APT:** answers another question, which packages exist and which are newest. If Warpine gets one, its index is signed and expires (`Valid-Until`), beside the packages' own signatures and not instead of them.

## Stages

1. **The checker:** `src/wap/pgp.rs` shared by `wap` and Warpine, `wap sign` through `gpg`, `wap verify`, the fuzz target.
   Tests with fixed certificates and signatures for each rule of item 3 (expired, never expiring, a subkey that expires under a primary key that does not, extended by a newer certificate, an older certificate brought after it, revoked for each reason, a subkey without its binding, SHA-1, a short RSA key, version 5), and one that signs with a real `gpg` in a home of its own.
2. **Keys and trust:** the record per ID, the move from old keys, the commands, the question on a terminal.
3. **The desktop:** the question in a box of Warpine's own that no package can reach or imitate (shared with the open item on packages starting packages), the Shell's Package page, `WrpQueryPackageSigner` with the longer fingerprint.

## Consequences

- Publishers sign with the key they have, change subkeys and revoke; users see who signed and decide once. A publisher who lets a key expire does not stop installed programs, only draws a warning on them.
- Expiry does not protect against a stolen key, whose thief can extend it; only a revocation does.
- The user has one more question to answer. It is asked once for a package, and never for an unsigned one, which stays the weaker case: marked, not stopped.
- Earlier versions of Warpine see a package with `WAP.PGP` alone as unsigned.
- Warpine's dependencies nearly double in number, for one check.
- How a newer version replaces an installed one, its data kept, is not decided here (since decided by [ADR-0232](0232-package-updates.md)).

## Warpine's choices (unverified)

`WAP.KEY`, `WAP.PGP`, their limits and what is signed; the accepted keys and hashes beyond the RFC's own rules; an expired key, or one that never expires, warned of and not refused, and the certificates kept and added to; trust for a key and an ID together, the three answers and the behaviour where nobody can be asked; the commands' names; the move from `WAP.SIG`.

## Addendum: stage 1, the checker (2026-12-25)

Built:
`src/wap/pgp.rs` (the rules), `src/wap/sig.rs` (the package's side of both signatures), `wap sign` over `src/bin/wap/gpg.rs`, `wap verify`, the fuzz target `wap_pgp`, and fixtures GnuPG 2.4 made for each rule (`tests/pgp/make_fixtures.sh`).
The digest of one of them is worked out in Python from this record, apart from Warpine's code.

Settled while building:

- **Packets are framed by Warpine,** each given to the library alone: its reader can lose its place after a packet it cannot read.
  Partial and indeterminate lengths are refused.
  A subkey or signature that cannot be read is passed over, but an unreadable revocation of a key refuses the certificate, as it might be the one that matters.
- **A panic of the library** refuses the package only because Warpine's panic hook, which ends the process, asks `pgp::guarding()` first. Without that a crafted package would have ended the Workplace Shell that reads its manifest.
- **Which self-signature speaks for the primary key:**
  the newest that holds, over a name not revoked or over the key alone; one over the key alone counts only when it names flags or an expiry date, as adding a designated revoker makes one with neither.
  A self-signature that expires itself ends the key with it.
- **A key is read in one spelling only,** the one the library hashes. Otherwise a revoked subkey written with another count of bits is a second subkey, whose old binding holds and which nothing revokes (found in review).
- **Revocations** count whatever their hash, a weaker rule than for other self-signatures and on the safe side.
  One that cannot be judged, as the library does not check a weak hash but for RSA, refuses the certificate like an unreadable one.
  One by a designated revoker cannot be checked, as that key is not in the certificate, and does not count.
- **`wap sign` picks the key itself** from `gpg`'s list, the newest that signs, is of an accepted kind and has a date to come, and tells `gpg` to use that one alone; with keys of several people it asks for `--key`, and a subkey named there is the one that signs.
  It checks its own result as Warpine would before it replaces the file.
- **`wap verify --key FILE`** (not planned) judges a package by a newer copy of the certificate too, so a publisher can see what an extension or a revocation does. A package without an OpenPGP signature fails it.
- **Limits:** 256 signatures by its own key in a certificate, those by others left out; RSA up to 8192 bits, the library's own limit.
  Of signatures that say the same one is kept when copies are merged, as anybody can make variants, and a merged certificate over 64 KB is refused.
- **A certificate's name** is printed without control, invisible and direction-changing characters.

Until stage 2 records OpenPGP keys, Warpine checks such a signature, refuses the package when it does not hold and names the signer in its log.
For everything that depends on the ID's key a package signed with OpenPGP alone is as unsigned, and refused where the ID was recorded with an old key.
Publishers of such an ID sign with `--old-key` as well.

Left to stage 2, from the review:
an old key must not be recorded for an ID whose package has an OpenPGP signer, as anybody can add a `WAP.SIG` to it; a package signed with an old key alone draws the never-expires warning in Warpine as well as in `wap verify`; and what is kept of a certificate that would grow past the limit.

Unverified, beside the list above: the names and order of `wap sign`'s and `wap verify`'s options, and everything under "Settled while building".

## Addendum: stage 2, keys and trust (2026-12-25)

Built: `src/loader/package_keys.rs` (the records and the rule), `src/package_trust.rs` (the question and the commands). What stage 1's addendum says of the time until then no longer holds.

- **The record** of an ID is a small text file: the primary key's SHA-256, its fingerprint, and whether the user trusts it. An old key keeps the form it had. An earlier Warpine refuses the new form, and so the package.
- **Certificates are kept once for each primary key,** apart from the IDs, and stay when an ID is forgotten, so a revocation is not lost with it.
  Every reading of a package judges it with the one kept, the Workplace Shell's too. One that cannot be read refuses, as it may hold a revocation.
- **A certificate kept is condensed** to what decides:
  for the key, each name and each subkey, the newest signature that holds and the revocation that counts; of a key revoked for good, that revocation alone.
  What anybody can add to a signature (its unhashed part) is not kept, but for the subkey's own signature in a binding. So the size limit costs no revocation.
  Judged as the whole one is; a test over all fixtures and the fuzz target compare the two.
- **No old key is recorded beside an OpenPGP signer,** as anybody can add a `WAP.SIG` to a package.
- **What the user granted moves** with an ID from its old key: the old key has signed that very package.
- **The question** is put only where the user started the package at a terminal:
  standard input and standard error both are one, and no program of the session started it. Saying no, or nothing, records nothing.
  *Run it this time* records the key, as item 4 has it, without trust, and the next start at a terminal asks again.
  What was typed or pasted before the question is dropped, as it is no answer to it; the answer is read byte by byte, so what follows it is the program's.
  The name is quoted and cut to less than a line, and no run of spaces or blank character is left in it, so it cannot look like another line of the question.
- **An old key is neither trusted nor asked about.** It has no life cycle, and a package can leave it only for an OpenPGP key.
- **Found on the way:** the key of a package that another package started was recorded before that start was refused, so the second try passed.
  A package could start one of its own making under another's ID, and so reach that ID's data. Now nothing is recorded before all is allowed:
  the starter, the user's answer, the dangerous grants, and that no grant reaches Warpine's own records.
  A refused package leaves neither a key nor a change in the grants of another of its ID.
- **A subkey's binding without the subkey's own signature** counts only where there is no other: gpg keeps that signature where anybody can take it out, and a stripped newer binding, once imported, refused the key's packages.
- **A kept certificate that cannot be read** refuses its key's packages, as it may hold a revocation. The message names the file; removing it is the user's way out, and gives up what was known of that key.

**The processes of this** (twelve-factor III and XII): what the user decided is state beside the other keys, not configuration, and the commands are one-off processes of the same program over the same records.

Unverified, beside the lists above: the record's form, the question's wording and conditions, and the rules of this addendum.

## Addendum: stage 3, the desktop (2026-12-25)

Built: the question and the warnings on the desktop, the signer on the Shell's Package page, one reading of the file.

- **Where the user is asked.**
  A package the user started, or a program outside packages did, is asked about at the terminal it was started from, else in a box of the Workplace Shell (`org.warpine.Shell`'s `ConfirmSigner`), with the same three answers; *Do not run* is the default button.
  Closing the box, or no answer in time, does not run it.
  Nor does anything that goes wrong on the way, such as a full bus, or a Shell that does not start in time or ends with its box open:
  a package could bring that about to have another one start unasked.
  Only where no Shell is installed, or none can be started as the user switched the bus's launcher off, can nobody be asked:
  the package runs and the log says so, as item 5 has it. The broker tells the two apart (`DONE_NOT_STARTED`, protocol 4). A notification starts no Shell:
  without one running it is a line in the log. A package that another package starts is never asked about, as nobody but the user may start what they do not know.
- **One question at a time.** While a box is open, the start of another package that would ask is refused, and a notification says why. A queue would let a program pile up boxes until one is answered without reading.
- **A letter does not answer.** The box takes the keys the moment it shows, so what the user types for another window may land in it.
  *Trust* and *Run once* have no mnemonic, and what Enter and Space press is *Do not run*.
  The question about dangerous grants (ADR-0211 decision 5) had one, `Y`, and is asked the same way now.
- **What a package claims has a line of its own**, filtered as the signer's name is, and marked where it is cut.
- **No package can reach the box.** It is system-modal and the Shell's; a package's process can send it no message, activate or cover no window of another program, make no system-modal window, and the bus refuses it the call.
- **No package can imitate it.**
  While a system-modal box is open, the desktop server darkens everything else, the Task Bar too, and draws the box over all of it, menus and the input method's bar included (the list of candidates stays above only for what is typed into the box's own program).
  A package can paint a dark picture in its own windows, but cannot reach the Task Bar: a box beside a Task Bar that is not dark is not Warpine's.
  Every system-modal box gets this, the question about dangerous grants and those of programs outside packages among them, which run with the user's rights as it is.
- **Warnings** (an expired key, or one that never expires) are in the box when it is shown, else in a notification of the Shell's, once a start. They stop nothing.
- **One reading decides.** The package file is read once to be judged and again inside its namespaces.
  The second reading must have the first one's SHA-256, else the package is not started: the question may stay open for long, and the file be exchanged meanwhile.
- **`WrpQueryPackageSigner`** gives the primary key's whole fingerprint in groups (`WRP_FINGERPRINT_SIZE` is 50 now, it was 20), and an old key's only where there is no OpenPGP signature, as anybody can add a `WAP.SIG`.
  A program built with the old size gets `ERROR_BUFFER_OVERFLOW` for a package signed with OpenPGP.

**The processes of this** (twelve-factor VI and XI): the start of a package keeps nothing of the question but the record of stage 2, and what is not asked goes to the log.

Unverified, beside the lists above: the box, its wording and default, the veil and its strength (half black), one question at a time, the buttons without mnemonics, and the notifications.

Left open: a box whose package is gone stays until it is answered, and refuses the others meanwhile (`doc/TODOs.md`).
