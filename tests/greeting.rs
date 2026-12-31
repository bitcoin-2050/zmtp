// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The greeting of each side.

use bitcoin2050_zmtp::{GREETING_BYTES, MinorVersion, ZmtpError, greeting, parse_greeting};

const FIRST_SIGNATURE_POSITION: usize = 0;
const LAST_SIGNATURE_POSITION: usize = 9;
const MAJOR_VERSION_POSITION: usize = 10;
const MINOR_VERSION_POSITION: usize = 11;
const MECHANISM_POSITION: usize = 12;

/// Our greeting with one byte changed.
fn greeting_with(position: usize, byte: u8) -> [u8; GREETING_BYTES] {
    let mut changed = greeting();
    changed[position] = byte;
    changed
}

/// Our greeting with another mechanism, padded with zeros.
fn greeting_with_mechanism(name: &[u8]) -> [u8; GREETING_BYTES] {
    let mut changed = greeting();
    let field = &mut changed[MECHANISM_POSITION..MECHANISM_POSITION + 20];
    field.fill(0);
    field[..name.len()].copy_from_slice(name);
    changed
}

/// The 64 bytes of 37/ZMTP: signature, version 3.1, "NULL", not a server, filler.
#[test]
fn passing_our_greeting_is_the_one_of_the_specification() {
    let mut expected = vec![0xff, 0, 0, 0, 0, 0, 0, 0, 1, 0x7f, 3, 1];
    expected.extend_from_slice(b"NULL");
    expected.resize(GREETING_BYTES, 0);

    assert_eq!(greeting().as_slice(), expected);
}

#[test]
fn passing_a_peer_of_version_3_0_is_told_from_one_of_3_1() {
    assert_eq!(parse_greeting(&greeting()), Ok(MinorVersion::One));
    let version_3_0 = greeting_with(MINOR_VERSION_POSITION, 0);
    assert_eq!(parse_greeting(&version_3_0), Ok(MinorVersion::Zero));
}

/// A later version speaks ours to us (37/ZMTP, "Version Negotiation").
#[test]
fn passing_a_later_version_is_spoken_to_in_3_1() {
    let version_3_2 = greeting_with(MINOR_VERSION_POSITION, 2);
    let mut version_4_0 = greeting_with(MAJOR_VERSION_POSITION, 4);
    version_4_0[MINOR_VERSION_POSITION] = 0;

    assert_eq!(parse_greeting(&version_3_2), Ok(MinorVersion::One));
    assert_eq!(parse_greeting(&version_4_0), Ok(MinorVersion::One));
}

#[test]
fn breaking_a_wrong_signature_is_refused() {
    for position in [FIRST_SIGNATURE_POSITION, LAST_SIGNATURE_POSITION] {
        let wrong = greeting_with(position, 0x11);
        assert_eq!(parse_greeting(&wrong), Err(ZmtpError::BadSignature));
    }
}

#[test]
fn breaking_a_version_below_3_is_refused_with_its_number() {
    for major in 0..3 {
        let old = greeting_with(MAJOR_VERSION_POSITION, major);
        assert_eq!(
            parse_greeting(&old),
            Err(ZmtpError::UnsupportedVersion { major })
        );
    }
}

#[test]
fn breaking_another_mechanism_is_refused() {
    let names: [&[u8]; 6] = [b"", b"PLAIN", b"CURVE", b"NUL", b"NULLS", b"null"];
    for name in names {
        let other = greeting_with_mechanism(name);
        assert_eq!(
            parse_greeting(&other),
            Err(ZmtpError::UnsupportedMechanism),
            "{}",
            name.escape_ascii()
        );
    }
}

/// The eight bytes inside the signature are padding: libzmq writes a 1 in the last one,
/// other libraries may not.
#[test]
fn neutral_the_padding_of_the_signature_is_not_looked_at() {
    for position in FIRST_SIGNATURE_POSITION + 1..LAST_SIGNATURE_POSITION {
        let padded = greeting_with(position, 0xaa);
        assert_eq!(parse_greeting(&padded), Ok(MinorVersion::One));
    }
}
