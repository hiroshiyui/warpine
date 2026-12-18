// SPDX-License-Identifier: GPL-3.0-or-later
//! A metafile's stored form (ADR-0212 decision 4): what `GpiLoadMetaFile`
//! reads from a file and `GpiSetMetaFileBits` takes from a program. The
//! reader must refuse what is outside its bounds without allocating a
//! picture's size for a header's claim, and what it reads must be a
//! picture that encodes again to the same picture.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/metafile_codec.rs"]
#[allow(dead_code)]
mod metafile_codec;

use metafile_codec::{decode, encode, fits, stored_len, MAX_DESCRIPTION_BYTES, MAX_STORED_LEN};

fuzz_target!(|data: &[u8]| {
    let len = stored_len(data);
    let Ok(picture) = decode(data) else { return };
    // What is read is within the bounds and is the whole input.
    assert!(fits(picture.width, picture.height));
    assert_eq!(picture.pels.len() as u64, picture.width as u64 * picture.height as u64);
    assert!(picture.description.len() <= MAX_DESCRIPTION_BYTES && !picture.description.contains('\0'));
    assert!(picture.pels.iter().all(|&p| p <= 0x00FF_FFFF));
    assert_eq!(len, Some(data.len()));
    // Written again, it reads as the same picture.
    let stored = encode(&picture).expect("a read picture is within the bounds");
    assert!(stored.len() <= MAX_STORED_LEN);
    assert_eq!(decode(&stored).as_ref(), Ok(&picture));
});
