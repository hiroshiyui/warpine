// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenPGP checker of package signatures (ADR-0226): a signer's
//! certificate, a detached signature, and what they are worth at a moment.
//! Shared by `wap` and Warpine, so both judge alike.
//!
//! The library (`pgp`, rPGP) reads packets and does the arithmetic. What a
//! signature means is decided here, by RFC 9580 and the ADR's item 3:
//! - **Accepted:** version 4 keys and signatures; Ed25519, RSA of
//!   [`MIN_RSA_BITS`] or more, NIST P-256 and P-384; SHA-256, SHA-384 and
//!   SHA-512, for the self-signatures too.
//! - **The signing key** is the primary key or a subkey that is bound to
//!   it, carries the signing flag and has signed its binding itself.
//! - **The newest self-signature that holds** gives a key's flags and its
//!   expiry date. One that does not hold is as if it were not there, as
//!   anybody can append one to a certificate.
//! - **A revocation** as compromised, or for a reason not known here, makes
//!   all the key's signatures bad; one as superseded or retired those made
//!   from its moment on. It counts whatever its hash, and is never undone.
//!   One by another key (a designated revoker) cannot be checked and does
//!   not count.
//! - **Expired, or never expiring:** a [`Warning`], not a refusal.

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};

use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{Packet, PacketParser, PublicKey, PublicSubkey, RevocationCode, Signature, SignatureType, SignatureVersion, SubpacketData, UserId};
use pgp::ser::Serialize;
use pgp::types::{EcdsaPublicParams, EddsaLegacyPublicParams, ExpirationDuration, KeyDetails, KeyVersion, PublicParams, Tag};
use sha2::{Digest, Sha256};

/// The largest certificate read (`WAP.KEY`).
pub const MAX_CERTIFICATE: usize = 64 * 1024;
/// The largest signature read (`WAP.PGP`).
pub const MAX_SIGNATURE: usize = 8 * 1024;
/// The shortest RSA key accepted.
pub const MIN_RSA_BITS: usize = 3072;

/// Packet types (RFC 9580, 5).
const SIGNATURE: u8 = 2;
const SECRET_KEY: u8 = 5;
const PUBLIC_KEY: u8 = 6;
const SECRET_SUBKEY: u8 = 7;
const MARKER: u8 = 10;
const TRUST: u8 = 12;
const USER_ID: u8 = 13;
const PUBLIC_SUBKEY: u8 = 14;
const USER_ATTRIBUTE: u8 = 17;
const PADDING: u8 = 21;
/// The first packet type a reader may pass over without knowing it (4.3).
const FIRST_NON_CRITICAL: u8 = 40;
/// The types of a version 4 signature that revoke a key or a subkey (5.2.1).
const REVOKES_A_KEY: [u8; 2] = [0x20, 0x28];
/// What precedes a key's packet where it is hashed (5.2.4).
const KEY_HASH_PREFIX: u8 = 0x99;
/// A new-format packet header's bits, and its mark of a four-byte length.
const NEW_FORMAT: u8 = 0xC0;
const FOUR_BYTE_LENGTH: u8 = 0xFF;
/// The longest part of a signer's name shown.
const MAX_NAME_SHOWN: usize = 200;
const SECONDS_PER_DAY: u64 = 86_400;

/// Why a signature that holds is still not to be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// The signing key or its primary key expired at this moment.
    KeyExpired(u64),
    /// The signature itself did.
    SignatureExpired(u64),
    /// Neither the signing key nor its primary key has an expiry date.
    NeverExpires,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeyExpired(at) => write!(f, "not to be trusted: the key expired on {}", date(*at)),
            Self::SignatureExpired(at) => write!(f, "not to be trusted: the signature expired on {}", date(*at)),
            Self::NeverExpires => write!(f, "not to be trusted: the key never expires"),
        }
    }
}

/// Who made a signature that holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// The primary key's fingerprint, in hexadecimal.
    pub fingerprint: String,
    /// The SHA-256 of the primary key as it is hashed: what a key is
    /// recorded by, as a version 4 fingerprint is SHA-1.
    pub primary: [u8; 32],
    /// The fingerprint of the key that signed: the primary key or a subkey.
    pub signing_key: String,
    /// The name in the certificate, the signer's own claim, made safe to
    /// print.
    pub name: Option<String>,
    /// When the signature says it was made.
    pub made: u64,
    pub warnings: Vec<Warning>,
}

/// A packet read, with its body as it came.
#[derive(Clone)]
struct Read<T> {
    packet: T,
    body: Vec<u8>,
}

/// A key or name and the signatures over it.
#[derive(Clone)]
struct Component<T> {
    of: Read<T>,
    signatures: Vec<Read<Signature>>,
}

/// An OpenPGP certificate: read, not yet judged.
#[derive(Clone)]
pub struct Certificate {
    primary: Component<PublicKey>,
    names: Vec<Component<UserId>>,
    subkeys: Vec<Component<PublicSubkey>>,
}

/// What a key's newest self-signature says: whether it signs, and until
/// when it is good (`None`: for ever).
struct Life {
    signs: bool,
    until: Option<u64>,
}

/// How a key is revoked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Revoked {
    No,
    /// Superseded or retired: from this moment on.
    From(u64),
    /// All its signatures are bad.
    Whole,
}

/// The packets of `data`: type and body. Only definite lengths, and
/// nothing left over.
fn packets(mut data: &[u8]) -> Result<Vec<(u8, &[u8])>, String> {
    let bad = || "not OpenPGP packets".to_string();
    let mut out = Vec::new();
    while let Some((&head, rest)) = data.split_first() {
        let number = |at: usize, bytes: usize| rest.get(at..at + bytes).map(|b| b.iter().fold(0usize, |n, &x| n << 8 | usize::from(x)));
        let (kind, header, len) = match head {
            0xC0..=0xFF => match rest.first().copied().ok_or_else(bad)? {
                n @ 0..=191 => (head & 0x3F, 1, usize::from(n)),
                n @ 192..=223 => (head & 0x3F, 2, (usize::from(n - 192) << 8) + number(1, 1).ok_or_else(bad)? + 192),
                FOUR_BYTE_LENGTH => (head & 0x3F, 5, number(1, 4).ok_or_else(bad)?),
                224..=254 => return Err("an OpenPGP packet in parts".into()),
            },
            0x80..=0xBF if head & 3 < 3 => {
                let bytes = 1 << (head & 3);
                (head >> 2 & 0x0F, bytes, number(0, bytes).ok_or_else(bad)?)
            }
            _ => return Err(bad()),
        };
        let end = len.checked_add(header).ok_or_else(bad)?;
        out.push((kind, rest.get(header..end).ok_or_else(bad)?));
        data = &rest[end..];
    }
    Ok(out)
}

/// A packet written with its header.
fn put_packet(out: &mut Vec<u8>, kind: u8, body: &[u8]) {
    out.push(NEW_FORMAT | kind);
    out.push(FOUR_BYTE_LENGTH);
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
}

/// One packet as the library reads it, alone, so one it cannot read costs
/// no other.
fn read(kind: u8, body: &[u8]) -> Option<Packet> {
    let mut one = Vec::with_capacity(body.len() + 6);
    put_packet(&mut one, kind, body);
    PacketParser::new(one.as_slice()).next()?.ok()
}

thread_local! {
    /// Whether this thread is in [`guarded`].
    static GUARDED: Cell<bool> = const { Cell::new(false) };
}

/// Whether a panic on this thread is one [`guarded`] answers: Warpine's
/// panic hook, which ends the process at any other, asks.
#[allow(dead_code)]
pub fn guarding() -> bool {
    GUARDED.get()
}

/// The library's work on data from anybody: a panic in it is an error.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let before = GUARDED.replace(true);
    let result = catch_unwind(AssertUnwindSafe(work));
    GUARDED.set(before);
    result.unwrap_or_else(|_| Err("OpenPGP data that cannot be read".into()))
}

/// The key's packet body as the library writes it.
fn body_of(key: &impl Serialize) -> Result<Vec<u8>, String> {
    key.to_bytes().map_err(|e| e.to_string())
}

/// Whether `key` is of an accepted version and kind.
fn accept_key(key: &(impl KeyDetails + Serialize)) -> Result<(), String> {
    if key.version() != KeyVersion::V4 { return Err("a key of a version other than 4".into()); }
    match key.public_params() {
        PublicParams::Ed25519(_) | PublicParams::EdDSALegacy(EddsaLegacyPublicParams::Ed25519 { .. })
            | PublicParams::ECDSA(EcdsaPublicParams::P256 { .. } | EcdsaPublicParams::P384 { .. }) => Ok(()),
        PublicParams::RSA(_) => {
            // The modulus follows version, time and algorithm, led by its
            // length in bits (3.2, 5.5.2.3).
            const MODULUS_BITS: std::ops::Range<usize> = 6..8;
            let bits = body_of(key)?.get(MODULUS_BITS).map_or(0, |b| usize::from(b[0]) << 8 | usize::from(b[1]));
            if bits < MIN_RSA_BITS { return Err(format!("an RSA key of {bits} bits, where {MIN_RSA_BITS} are the least accepted")); }
            Ok(())
        }
        _ => Err("a key of a kind not accepted".into()),
    }
}

/// Whether `sig` is of an accepted make: version, hash, a time, and no
/// critical part that is not understood here.
fn accept_signature(sig: &Signature) -> Result<(), String> {
    if sig.version() != SignatureVersion::V4 { return Err("a signature of a version other than 4".into()); }
    if !matches!(sig.hash_alg(), Some(HashAlgorithm::Sha256 | HashAlgorithm::Sha384 | HashAlgorithm::Sha512)) {
        return Err("a signature with a weak or unknown hash".into());
    }
    let config = sig.config().ok_or("a signature that cannot be read")?;
    if sig.created().is_none() { return Err("a signature without its time".into()); }
    let known = |d: &SubpacketData| matches!(d, SubpacketData::SignatureCreationTime(_) | SubpacketData::SignatureExpirationTime(_)
        | SubpacketData::KeyExpirationTime(_) | SubpacketData::IssuerKeyId(_) | SubpacketData::IssuerFingerprint(_)
        | SubpacketData::KeyFlags(_) | SubpacketData::IsPrimary(_) | SubpacketData::Features(_)
        | SubpacketData::PreferredSymmetricAlgorithms(_) | SubpacketData::PreferredHashAlgorithms(_)
        | SubpacketData::PreferredCompressionAlgorithms(_) | SubpacketData::PreferredAeadAlgorithms(_)
        | SubpacketData::PreferredEncryptionModes(_) | SubpacketData::KeyServerPreferences(_)
        | SubpacketData::PreferredKeyServer(_) | SubpacketData::PolicyURI(_) | SubpacketData::SignersUserID(_)
        | SubpacketData::RevocationReason(..) | SubpacketData::EmbeddedSignature(_) | SubpacketData::ExportableCertification(_));
    if config.hashed_subpackets().any(|p| p.is_critical && !known(&p.data)) {
        return Err("a signature with a critical part not known here".into());
    }
    Ok(())
}

/// The moment `sig` says it was made.
fn made(sig: &Signature) -> u64 {
    sig.created().map_or(0, |t| t.as_secs().into())
}

/// The end of a life of `life` that began at `from`.
fn end(from: u64, life: Option<ExpirationDuration>) -> Option<u64> {
    match life {
        Some(ExpirationDuration::Expiring { duration }) => Some(from + u64::from(duration.get())),
        Some(ExpirationDuration::NoExpiration) | None => None,
    }
}

/// The earlier of two ends, `None` being never.
fn earlier(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a.into_iter().chain(b).min()
}

/// What self-signature `sig` says of a key made at `created`. A
/// self-signature that expires itself ends the key's life with it.
fn life(sig: &Signature, created: u64) -> Life {
    Life { signs: sig.key_flags().sign(), until: earlier(end(created, sig.key_expiration_time()), end(made(sig), sig.signature_expiration_time())) }
}

/// What the revocations among `all` that `holds` come to.
fn revoked<'a>(all: impl Iterator<Item = &'a Read<Signature>>, kind: SignatureType, holds: impl Fn(&Signature) -> bool) -> Revoked {
    let mut state = Revoked::No;
    for sig in all.map(|s| &s.packet).filter(|s| s.typ() == Some(kind) && holds(s)) {
        let soft = matches!(sig.revocation_reason_code(), Some(RevocationCode::KeySuperseded | RevocationCode::KeyRetired));
        state = match (sig.created(), state) {
            (Some(at), Revoked::No) if soft => Revoked::From(at.as_secs().into()),
            (Some(at), Revoked::From(before)) if soft => Revoked::From(before.min(at.as_secs().into())),
            _ => return Revoked::Whole,
        };
    }
    state
}

impl Revoked {
    /// Whether a signature made at `at` still counts.
    fn allows(self, at: u64) -> Result<(), String> {
        match self {
            Self::No => Ok(()),
            Self::From(t) if at < t => Ok(()),
            Self::From(t) => Err(format!("its key was revoked on {}, before it was made", date(t))),
            Self::Whole => Err("its key is revoked".into()),
        }
    }
}

impl Certificate {
    /// The one certificate in `data`, binary (`WAP.KEY`).
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        if data.len() > MAX_CERTIFICATE { return Err("a certificate larger than one can be".into()); }
        guarded(|| Self::parse_packets(data))
    }

    fn parse_packets(data: &[u8]) -> Result<Self, String> {
        /// What the signatures being read are over.
        enum Over { Primary, Name, Subkey, Unknown }
        let mut all = packets(data)?.into_iter();
        let (PUBLIC_KEY, body) = all.next().ok_or("an empty certificate")? else {
            return Err("not a certificate: it does not begin with a public key".into());
        };
        let Some(Packet::PublicKey(key)) = read(PUBLIC_KEY, body) else { return Err("a certificate whose key cannot be read".into()) };
        let mut cert = Self {
            primary: Component { of: Read { packet: key, body: body.to_vec() }, signatures: Vec::new() },
            names: Vec::new(), subkeys: Vec::new(),
        };
        let mut over = Over::Primary;
        for (kind, body) in all {
            match kind {
                SIGNATURE => match (read(kind, body), &over) {
                    (Some(Packet::Signature(packet)), over) => {
                        let sig = Read { packet, body: body.to_vec() };
                        match over {
                            Over::Primary => cert.primary.signatures.push(sig),
                            Over::Name => cert.names.last_mut().expect("a name read").signatures.push(sig),
                            Over::Subkey => cert.subkeys.last_mut().expect("a subkey read").signatures.push(sig),
                            Over::Unknown => {}
                        }
                    }
                    // Not passed over: it may revoke a key that signs here.
                    (_, Over::Primary | Over::Subkey) if body.get(1).is_some_and(|t| REVOKES_A_KEY.contains(t)) =>
                        return Err("a certificate with a revocation that cannot be read".into()),
                    _ => {}
                },
                USER_ID => match read(kind, body) {
                    Some(Packet::UserId(packet)) => {
                        cert.names.push(Component { of: Read { packet, body: body.to_vec() }, signatures: Vec::new() });
                        over = Over::Name;
                    }
                    _ => over = Over::Unknown,
                },
                PUBLIC_SUBKEY => match read(kind, body) {
                    Some(Packet::PublicSubkey(packet)) => {
                        cert.subkeys.push(Component { of: Read { packet, body: body.to_vec() }, signatures: Vec::new() });
                        over = Over::Subkey;
                    }
                    // One of a later version, say: it cannot sign here.
                    _ => over = Over::Unknown,
                },
                USER_ATTRIBUTE => over = Over::Unknown,
                TRUST | MARKER | PADDING => {}
                PUBLIC_KEY => return Err("more than one certificate".into()),
                SECRET_KEY | SECRET_SUBKEY => return Err("a secret key, which must never be in a certificate".into()),
                kind if kind < FIRST_NON_CRITICAL => return Err(format!("a certificate with a packet of type {kind}")),
                _ => over = Over::Unknown,
            }
        }
        Ok(cert)
    }

    /// The primary key's fingerprint, in hexadecimal.
    pub fn fingerprint(&self) -> String {
        hex(self.primary.of.packet.fingerprint().as_bytes())
    }

    /// The SHA-256 of the primary key as it is hashed.
    fn primary_hash(&self) -> [u8; 32] {
        let body = &self.primary.of.body;
        let mut h = Sha256::new();
        h.update([KEY_HASH_PREFIX]);
        h.update((body.len() as u16).to_be_bytes());
        h.update(body);
        h.finalize().into()
    }

    /// The certificate's bytes, for the record of keys (ADR-0226, stage 2).
    #[allow(dead_code)]
    pub fn to_bytes(&self) -> Vec<u8> {
        fn component<T>(out: &mut Vec<u8>, kind: u8, c: &Component<T>) {
            put_packet(out, kind, &c.of.body);
            for s in &c.signatures { put_packet(out, SIGNATURE, &s.body); }
        }
        let mut out = Vec::new();
        component(&mut out, PUBLIC_KEY, &self.primary);
        for n in &self.names { component(&mut out, USER_ID, n); }
        for k in &self.subkeys { component(&mut out, PUBLIC_SUBKEY, k); }
        out
    }

    /// Add what `other`, a certificate of the same primary key, has and
    /// this one has not, whichever is the newer: names, subkeys, and those
    /// of its signatures that the primary key made. So a later expiry date
    /// and a revocation are learnt, and never lost to an older copy.
    pub fn add(&mut self, other: &Self) -> Result<(), String> {
        fn take<T>(mine: &mut Component<T>, theirs: &Component<T>, holds: impl Fn(&Signature) -> bool) {
            for s in &theirs.signatures {
                if !mine.signatures.iter().any(|m| m.body == s.body) && holds(&s.packet) { mine.signatures.push(s.clone()); }
            }
        }
        if self.primary.of.body != other.primary.of.body { return Err("a certificate of another key".into()); }
        guarded(|| {
            let key = &other.primary.of.packet;
            let mut sum = self.clone();
            take(&mut sum.primary, &other.primary, |s| s.verify_key(key).is_ok());
            for theirs in &other.names {
                let at = sum.names.iter().position(|m| m.of.body == theirs.of.body);
                let mut mine = at.map_or_else(|| Component { of: theirs.of.clone(), signatures: Vec::new() }, |at| sum.names[at].clone());
                take(&mut mine, theirs, |s| s.verify_certification(key, Tag::UserId, &theirs.of.packet).is_ok());
                match at {
                    Some(at) => sum.names[at] = mine,
                    None if !mine.signatures.is_empty() => sum.names.push(mine),
                    None => {}
                }
            }
            for theirs in &other.subkeys {
                let at = sum.subkeys.iter().position(|m| m.of.body == theirs.of.body);
                let mut mine = at.map_or_else(|| Component { of: theirs.of.clone(), signatures: Vec::new() }, |at| sum.subkeys[at].clone());
                take(&mut mine, theirs, |s| s.verify_subkey_binding(key, &theirs.of.packet).is_ok());
                match at {
                    Some(at) => sum.subkeys[at] = mine,
                    None if !mine.signatures.is_empty() => sum.subkeys.push(mine),
                    None => {}
                }
            }
            *self = sum;
            Ok(())
        })
    }

    /// The newest certification of `name` that holds, unless the name was
    /// revoked since.
    fn certification<'a>(&self, name: &'a Component<UserId>) -> Option<&'a Signature> {
        let key = &self.primary.of.packet;
        let holds = |s: &Signature| s.verify_certification(key, Tag::UserId, &name.of.packet).is_ok();
        let all = || name.signatures.iter().map(|s| &s.packet);
        let newest = all().filter(|s| s.is_certification() && s.typ() != Some(SignatureType::CertRevocation))
            .filter(|s| accept_signature(s).is_ok() && holds(s)).max_by_key(|s| made(s))?;
        let gone = all().any(|s| s.typ() == Some(SignatureType::CertRevocation) && made(s) >= made(newest) && holds(s));
        (!gone).then_some(newest)
    }

    /// The primary key, judged: accepted, bound to a name or to itself,
    /// and what its newest self-signature says.
    fn primary_life(&self) -> Result<Life, String> {
        let key = &self.primary.of.packet;
        accept_key(key)?;
        // A signature over the key alone counts when it says what the key
        // is for or how long; one that only names a revoker does not.
        let direct = self.primary.signatures.iter().map(|s| &s.packet)
            .filter(|s| s.typ() == Some(SignatureType::Key) && accept_signature(s).is_ok())
            .filter(|s| s.config().is_some_and(|c| c.hashed_subpackets()
                .any(|p| matches!(p.data, SubpacketData::KeyFlags(_) | SubpacketData::KeyExpirationTime(_)))))
            .filter(|s| s.verify_key(key).is_ok());
        let newest = self.names.iter().filter_map(|n| self.certification(n)).chain(direct).max_by_key(|s| made(s))
            .ok_or("its key has no signature of its own that holds")?;
        Ok(life(newest, key.created_at().as_secs().into()))
    }

    /// Subkey `sub`, judged likewise: bound by the primary key, and by
    /// itself, or another's subkey could be claimed (5.2.1.8).
    fn subkey_life(&self, sub: &Component<PublicSubkey>) -> Result<Life, String> {
        let (primary, key) = (&self.primary.of.packet, &sub.of.packet);
        accept_key(key)?;
        let newest = sub.signatures.iter().map(|s| &s.packet)
            .filter(|s| s.typ() == Some(SignatureType::SubkeyBinding) && accept_signature(s).is_ok())
            .filter(|s| s.verify_subkey_binding(primary, key).is_ok())
            .map(|s| (made(s), self.bound_back(s, key), s)).max_by_key(|(at, back, _)| (*at, *back))
            .ok_or("its subkey is not bound to the certificate")?;
        let life = life(newest.2, key.created_at().as_secs().into());
        if life.signs && !newest.1 { return Err("its subkey did not sign its binding to the certificate".into()); }
        Ok(life)
    }

    /// Whether subkey binding `sig` carries `key`'s own signature.
    fn bound_back(&self, sig: &Signature, key: &PublicSubkey) -> bool {
        sig.config().is_some_and(|c| c.hashed_subpackets().chain(c.unhashed_subpackets()).any(|p| match &p.data {
            SubpacketData::EmbeddedSignature(back) => accept_signature(back).is_ok()
                && back.verify_primary_key_binding(key, &self.primary.of.packet).is_ok(),
            _ => false,
        }))
    }

    /// The name to show: the newest one marked as the main one, else the
    /// newest.
    fn name(&self) -> Option<String> {
        self.names.iter().filter_map(|n| self.certification(n).map(|s| ((s.is_primary(), made(s)), n)))
            .max_by_key(|(rank, _)| *rank).map(|(_, n)| printable(n.of.packet.id()))
    }

    /// Whether `signature` (binary, `WAP.PGP`) over `message` holds, made
    /// by a key of this certificate that may sign, judged at `now`.
    pub fn check(&self, signature: &[u8], message: &[u8], now: u64) -> Result<Signer, String> {
        if signature.len() > MAX_SIGNATURE { return Err("a signature larger than one can be".into()); }
        guarded(|| self.check_signature(signature, message, now))
    }

    fn check_signature(&self, signature: &[u8], message: &[u8], now: u64) -> Result<Signer, String> {
        let [(SIGNATURE, body)] = packets(signature)?[..] else { return Err("not exactly one OpenPGP signature".into()) };
        let Some(Packet::Signature(sig)) = read(SIGNATURE, body) else { return Err("a signature that cannot be read".into()) };
        accept_signature(&sig)?;
        if sig.typ() != Some(SignatureType::Binary) { return Err("a signature that is not over a file's bytes".into()); }
        let primary = &self.primary.of.packet;
        // The key that made it, then what the certificate says of that key.
        if sig.verify(primary, message).is_ok() {
            return self.judge(&sig, primary, self.primary_life()?, Revoked::No, now);
        }
        let sub = self.subkeys.iter().find(|k| sig.verify(&k.of.packet, message).is_ok())
            .ok_or("the signature is not of this content by a key of the certificate")?;
        let state = revoked(sub.signatures.iter(), SignatureType::SubkeyRevocation, |s| s.verify_subkey_binding(primary, &sub.of.packet).is_ok());
        self.judge(&sig, &sub.of.packet, self.subkey_life(sub)?, state, now)
    }

    /// The signer of `sig`, which holds, by a key of life `own` revoked as
    /// `state` says.
    fn judge(&self, sig: &Signature, key: &impl KeyDetails, own: Life, state: Revoked, now: u64) -> Result<Signer, String> {
        let primary = &self.primary.of.packet;
        let whole = self.primary_life()?;
        let at = made(sig);
        revoked(self.primary.signatures.iter(), SignatureType::KeyRevocation, |s| s.verify_key(primary).is_ok()).allows(at)?;
        state.allows(at)?;
        if !own.signs { return Err("its key is not one for signing".into()); }
        if at < u64::from(key.created_at().as_secs()) { return Err("it says it was made before its key".into()); }
        let mut warnings = Vec::new();
        match earlier(own.until, whole.until) {
            None => warnings.push(Warning::NeverExpires),
            Some(t) if t <= now => warnings.push(Warning::KeyExpired(t)),
            Some(_) => {}
        }
        if let Some(t) = end(at, sig.signature_expiration_time()).filter(|t| *t <= now) { warnings.push(Warning::SignatureExpired(t)); }
        Ok(Signer {
            fingerprint: self.fingerprint(), primary: self.primary_hash(), signing_key: hex(key.fingerprint().as_bytes()),
            name: self.name(), made: at, warnings,
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// A fingerprint in groups of four, as people compare it.
pub fn grouped(fingerprint: &str) -> String {
    fingerprint.as_bytes().chunks(4).map(String::from_utf8_lossy).collect::<Vec<_>>().join(" ")
}

/// A name from a certificate as it may be printed: no control characters,
/// and none that hide or turn round what stands beside them.
fn printable(name: &[u8]) -> String {
    let hides = |c: char| matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}');
    String::from_utf8_lossy(name).chars().map(|c| if c.is_control() || hides(c) { '\u{FFFD}' } else { c }).take(MAX_NAME_SHOWN).collect()
}

/// The day of moment `at` (UTC) as `YYYY-MM-DD`.
pub fn date(at: u64) -> String {
    let mut days = at / SECONDS_PER_DAY;
    let leap = |y: u64| y.is_multiple_of(4) && !y.is_multiple_of(100) || y.is_multiple_of(400);
    let mut year = 1970;
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let mut month = 0;
    let lengths = [31, 28 + u64::from(leap(year)), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    while days >= lengths[month] {
        days -= lengths[month];
        month += 1;
    }
    format!("{year}-{:02}-{:02}", month + 1, days + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files of `tests/pgp`, made by GnuPG (`make_fixtures.sh` there).
    fn file(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/pgp/{name}", env!("CARGO_MANIFEST_DIR"))).expect(name)
    }

    fn cert(name: &str) -> Certificate {
        Certificate::parse(&file(&format!("{name}.key"))).expect(name)
    }

    /// Moments of `make_fixtures.sh`: the keys are made on 2025-01-01 and
    /// good for a year, the signatures on 2025-02-01.
    const SIGNED: u64 = 1_738_368_000;
    const GOOD: u64 = 1_750_000_000; // 2025-06-15
    const EXPIRED: u64 = 1_770_000_000; // 2026-02-02
    const YEARS_LATER: u64 = 1_900_000_000; // 2030
    const KEY_END: u64 = 1_735_689_600 + 365 * SECONDS_PER_DAY;

    fn judged(key: &Certificate, sig: &str, now: u64) -> Result<Signer, String> {
        key.check(&file(&format!("{sig}.sig")), &file("message"), now)
    }

    fn warnings(key: &str, sig: &str, now: u64) -> Vec<Warning> {
        judged(&cert(key), sig, now).unwrap_or_else(|e| panic!("{key} {sig}: {e}")).warnings
    }

    fn refusal(key: &str, sig: &str) -> String {
        judged(&cert(key), sig, GOOD).expect_err(&format!("{key} {sig}"))
    }

    /// Packet by packet, to take certificates apart and make bad ones.
    fn parts(name: &str) -> Vec<(u8, Vec<u8>)> {
        packets(&file(name)).unwrap().into_iter().map(|(k, b)| (k, b.to_vec())).collect()
    }

    fn joined(parts: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (k, b) in parts { put_packet(&mut out, *k, b); }
        out
    }

    #[test]
    fn a_good_signature_names_its_signer() {
        let s = judged(&cert("good"), "good", GOOD).unwrap();
        assert_eq!((s.name.as_deref(), s.made, s.warnings.len()), (Some("good"), SIGNED, 0));
        assert_eq!((s.fingerprint.len(), &s.signing_key), (40, &s.fingerprint));
        // Another content, another key, a flipped bit.
        assert!(cert("good").check(&file("good.sig"), b"another", GOOD).unwrap_err().contains("not of this content"));
        assert!(refusal("never", "good").contains("not of this content"));
        let mut bad = file("good.sig");
        *bad.last_mut().unwrap() ^= 1;
        assert!(cert("good").check(&bad, &file("message"), GOOD).is_err());
    }

    #[test]
    fn the_accepted_kinds_of_key_and_no_others() {
        for k in ["rsa3072", "nistp256", "nistp384"] { assert_eq!(warnings(k, k, GOOD), [], "{k}"); }
        assert!(refusal("rsa2048", "rsa2048").contains("2048 bits"));
        // LibrePGP's version 5: its key is not read or not accepted.
        assert!(Certificate::parse(&file("v5.key")).and_then(|c| judged(&c, "v5", GOOD)).is_err());
        assert!(judged(&cert("good"), "v5", GOOD).is_err());
    }

    /// The maintainer's decision: an expired key warns.
    #[test]
    fn an_expired_key_warns_and_an_extended_one_does_not() {
        assert_eq!(warnings("good", "good", KEY_END - 1), []);
        assert_eq!(warnings("good", "good", KEY_END), [Warning::KeyExpired(KEY_END)]);
        assert_eq!(warnings("good", "good", EXPIRED)[0].to_string(), "not to be trusted: the key expired on 2026-01-01");
        assert_eq!(warnings("extended", "good", EXPIRED), []);
        assert!(matches!(warnings("extended", "good", YEARS_LATER)[..], [Warning::KeyExpired(_)]));
        // One certificate added to the other, whichever came first.
        for (first, then) in [("good", "extended"), ("extended", "good")] {
            let mut sum = cert(first);
            sum.add(&cert(then)).unwrap();
            assert_eq!(judged(&sum, "good", EXPIRED).unwrap().warnings, [], "{first} and {then}");
            let again = Certificate::parse(&sum.to_bytes()).unwrap();
            assert_eq!(judged(&again, "good", EXPIRED).unwrap().warnings, []);
            // The same once more adds nothing.
            let size = sum.to_bytes().len();
            sum.add(&cert(then)).unwrap();
            assert_eq!(sum.to_bytes().len(), size);
        }
        assert!(cert("good").add(&cert("never")).is_err(), "another key's");
    }

    #[test]
    fn a_key_that_never_expires_warns_unless_its_subkey_does() {
        assert_eq!(warnings("never", "never", GOOD), [Warning::NeverExpires]);
        assert_eq!(warnings("never", "never", YEARS_LATER), [Warning::NeverExpires]);
        let s = judged(&cert("subkey"), "subkey", GOOD).unwrap();
        assert!(s.warnings.is_empty() && s.signing_key != s.fingerprint);
        assert_eq!(warnings("subkey", "subkey", EXPIRED), [Warning::KeyExpired(KEY_END)]);
    }

    #[test]
    fn an_expired_signature_warns() {
        assert_eq!(warnings("good", "short-lived", SIGNED + SECONDS_PER_DAY), []);
        assert_eq!(warnings("good", "short-lived", GOOD), [Warning::SignatureExpired(SIGNED + 30 * SECONDS_PER_DAY)]);
    }

    /// gpg's reasons: 0 none, 1 compromised, 2 superseded, 3 retired; the
    /// keys are revoked on 2025-06-01.
    #[test]
    fn a_revoked_key_loses_all_its_signatures_or_its_later_ones() {
        for whole in ["revoked0", "revoked1"] {
            assert!(refusal(whole, "good").contains("revoked"), "{whole}");
            assert!(refusal(whole, "good-late").contains("revoked"), "{whole}");
        }
        for soft in ["revoked2", "revoked3"] {
            assert_eq!(warnings(soft, "good", GOOD), [], "{soft}");
            assert!(refusal(soft, "good-late").contains("2025-06-01"), "{soft}");
        }
        assert!(refusal("subkey-revoked1", "subkey").contains("revoked"));
        assert_eq!(warnings("subkey-revoked2", "subkey", GOOD), []);
        // Learnt from another copy, and not lost to an extension or an
        // older one.
        let mut sum = cert("good");
        for more in ["revoked1", "extended", "good"] { sum.add(&cert(more)).unwrap(); }
        assert!(judged(&sum, "good", GOOD).unwrap_err().contains("revoked"));
        // Another key's revocation says nothing of this one.
        let mut mixed = parts("never.key");
        mixed.insert(1, parts("revoked1.key")[1].clone());
        let mixed = Certificate::parse(&joined(&mixed)).unwrap();
        assert_eq!(judged(&mixed, "never", GOOD).unwrap().warnings, [Warning::NeverExpires]);
        // One that cannot be read is not passed over.
        let mut torn = parts("revoked1.key");
        torn[1].1.truncate(20);
        assert!(Certificate::parse(&joined(&torn)).err().unwrap().contains("revocation"));
    }

    #[test]
    fn a_subkey_is_the_certificates_only_by_both_bindings() {
        // Another's subkey, with its own binding: not this primary key's.
        let mut claimed = parts("good.key");
        claimed.extend(parts("subkey.key").split_off(3));
        assert!(Certificate::parse(&joined(&claimed)).and_then(|c| judged(&c, "subkey", GOOD)).unwrap_err().contains("not bound"));
        // The binding without the subkey's own signature, which gpg puts in
        // the part that is not hashed (the last 2 + 118 bytes before the
        // hash's first two and the signature).
        let mut bare = parts("subkey.key");
        let body = &mut bare[4].1;
        let hashed = usize::from(body[4]) << 8 | usize::from(body[5]);
        let at = 6 + hashed;
        let unhashed = usize::from(body[at]) << 8 | usize::from(body[at + 1]);
        body.splice(at..at + 2 + unhashed, [0, 0]);
        assert!(Certificate::parse(&joined(&bare)).and_then(|c| judged(&c, "subkey", GOOD)).unwrap_err().contains("did not sign its binding"));
        // The primary key of that certificate may not sign.
        let life = cert("no-signing").primary_life().unwrap();
        assert!(!life.signs && cert("good").primary_life().unwrap().signs);
    }

    #[test]
    fn weak_hashes_and_unknown_parts_are_refused() {
        assert!(refusal("good", "sha1").contains("weak"));
        assert!(refusal("sha1-self", "sha1-self").contains("no signature of its own"));
        assert!(refusal("good", "critical").contains("critical"));
        assert_eq!(warnings("good", "notation", GOOD), [], "one not critical may stay unknown");
        assert!(refusal("good", "text").contains("bytes"));
    }

    #[test]
    fn a_revoked_name_is_not_shown_and_does_not_speak_for_the_key() {
        let s = judged(&cert("renamed"), "renamed", GOOD).unwrap();
        assert_eq!((s.name.as_deref(), s.warnings.len()), (Some("new-name"), 0));
        // Its only name revoked: nothing binds the key.
        let mut only = parts("renamed.key");
        only.truncate(3);
        assert!(Certificate::parse(&joined(&only)).and_then(|c| judged(&c, "renamed", GOOD)).unwrap_err().contains("no signature of its own"));
    }

    #[test]
    fn only_one_certificate_and_one_signature() {
        let (sig, key) = (file("good.sig"), file("good.key"));
        let check = |s: &[u8]| cert("good").check(s, &file("message"), GOOD);
        assert!(check(&[sig.clone(), sig.clone()].concat()).unwrap_err().contains("exactly one"));
        assert!(check(b"").is_err() && check(&sig[..50]).is_err() && check(&[sig.as_slice(), &[0]].concat()).is_err());
        assert!(check(&vec![0; MAX_SIGNATURE + 1]).unwrap_err().contains("larger"));
        let refused = |d: &[u8]| Certificate::parse(d).err().expect("refused");
        assert!(refused(&[key.clone(), key.clone()].concat()).contains("more than one"));
        assert!(refused(&vec![0; MAX_CERTIFICATE + 1]).contains("larger"));
        assert!(refused(&sig).contains("not a certificate") && refused(b"").contains("empty") && !refused(&key[..30]).is_empty());
        assert!(refused(b"-----BEGIN PGP PUBLIC KEY BLOCK-----").contains("not OpenPGP"));
        let with = |kind| { let mut p = parts("good.key"); p.push((kind, vec![4])); refused(&joined(&p)) };
        assert!(with(SECRET_SUBKEY).contains("secret") && with(11).contains("type 11"));
        let mut p = parts("good.key");
        p.push((60, vec![1, 2, 3]));
        assert!(Certificate::parse(&joined(&p)).is_ok(), "a private type is passed over");
        // A body in parts, and lengths of every form.
        assert!(packets(&[0xC2, 0xE1, 0, 0, 0]).unwrap_err().contains("in parts"));
        assert_eq!(packets(&[0x89, 0, 1, 7, 0xC2, 1, 8]).unwrap(), [(SIGNATURE, &[7][..]), (SIGNATURE, &[8][..])]);
        let long = [&[0xC2, 192, 0][..], &[5; 192]].concat();
        assert_eq!(packets(&long).unwrap(), [(SIGNATURE, &[5; 192][..])]);
        assert!(packets(&[0xC2, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]).is_err() && packets(&[0x8B, 1]).is_err());
    }

    /// A panic of the library's refuses, and only while it works.
    #[test]
    fn a_panic_in_the_library_is_a_refusal() {
        let saw = guarded::<()>(|| { assert!(guarding()); panic!("a test's panic") });
        assert!(saw.unwrap_err().contains("cannot be read") && !guarding());
    }

    #[test]
    fn names_are_safe_to_print_and_dates_right() {
        assert_eq!(printable("A\u{1B}[2J \u{202E}b\n\u{200B}".as_bytes()), "A\u{FFFD}[2J \u{FFFD}b\u{FFFD}\u{FFFD}");
        assert_eq!(grouped("0123456789AB"), "0123 4567 89AB");
        assert_eq!(printable(&[b'x', 0xFF]), "x\u{FFFD}");
        assert_eq!(printable(&[b'x'; 5000]).len(), MAX_NAME_SHOWN);
        for (at, day) in [(0, "1970-01-01"), (951_782_400, "2000-02-29"), (951_868_800, "2000-03-01"), (KEY_END - 1, "2025-12-31"), (4_102_444_800, "2100-01-01")] {
            assert_eq!(date(at), day);
        }
    }
}
