// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenPGP checker of package signatures (ADR-0226): a certificate and
//! a signature from any download. The first two bytes say how long the
//! certificate is; the signature follows. What parses is written, read
//! again and added to itself without a change; condensed it judges the
//! same; no signature is accepted over a message its key never signed.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/wap/pgp.rs"]
#[allow(dead_code)]
mod pgp;

/// `tests/pgp/message`, which the seeds' signatures are over.
const MESSAGE: &[u8] = b"The message the test signatures are over.\n";
/// 2025-06-15, when the seeds' keys are good.
const NOW: u64 = 1_750_000_000;

fuzz_target!(|data: &[u8]| {
    let Some((len, rest)) = data.split_first_chunk::<2>() else { return };
    let len = usize::from(u16::from_be_bytes(*len)).min(rest.len());
    let Ok(mut cert) = pgp::Certificate::parse(&rest[..len]) else { return };
    let bytes = cert.to_bytes();
    // Headers may grow where they are written again.
    if bytes.len() > pgp::MAX_CERTIFICATE { return; }
    let again = pgp::Certificate::parse(&bytes).expect("a written certificate parses");
    assert_eq!(again.to_bytes(), bytes);
    if cert.add(&again).is_ok() { assert_eq!(cert.to_bytes(), bytes, "nothing new"); }
    let sig = &rest[len..];
    let seen = cert.check(sig, MESSAGE, NOW);
    if let Ok(short) = cert.condensed() {
        assert_eq!(short.check(sig, MESSAGE, NOW).ok(), seen.as_ref().ok().cloned(), "condensed");
        let bytes = short.to_bytes();
        let kept = pgp::Certificate::parse(&bytes).expect("a condensed certificate parses");
        assert_eq!(kept.condensed().map(|c| c.to_bytes()), Ok(bytes), "nothing more to leave out");
        assert_eq!(kept.standing(NOW), cert.standing(NOW));
    }
    assert!(cert.check(sig, b"another message", NOW).is_err() || seen.is_err());
});
