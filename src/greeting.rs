// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The greeting: 64 bytes, the first thing each side sends (ZMTP 3.x, "Version Negotiation").
//!
//! The signature `0xFF`, eight bytes of padding and `0x7F`; the version on two bytes; the
//! name of the security mechanism on 20 bytes; whether the peer is a server; 31 zeros.

use crate::ZmtpError;

/// The length of a greeting.
pub const GREETING_BYTES: usize = 64;

/// The first and last bytes of the signature.
const SIGNATURE_FIRST: u8 = 0xff;
const SIGNATURE_LAST: u8 = 0x7f;
/// The padding libzmq sends: a ZMTP 1.0 peer reads it as the length of a one-byte frame.
const SIGNATURE_PADDING: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
/// Where the last byte of the signature stands.
const SIGNATURE_LAST_POSITION: usize = 9;
/// The length of the signature.
pub(crate) const SIGNATURE_BYTES: usize = SIGNATURE_LAST_POSITION + 1;

/// The version spoken: 3.1.
const MAJOR_VERSION: u8 = 3;
const MINOR_VERSION: u8 = 1;
const MAJOR_VERSION_POSITION: usize = 10;
const MINOR_VERSION_POSITION: usize = 11;

/// The field that names the security mechanism, padded with zeros.
const MECHANISM_POSITION: usize = 12;
const MECHANISM_FIELD_BYTES: usize = 20;
/// The only mechanism spoken: neither authentication nor encryption.
const NULL_MECHANISM: &[u8] = b"NULL";

/// The minor version of ZMTP 3 that both sides speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinorVersion {
    /// ZMTP 3.0: a subscription is a message whose first byte says what it is.
    Zero,
    /// ZMTP 3.1, or a later version, which speaks 3.1 to us: a subscription is a command.
    One,
}

/// Our greeting: version 3.1, the NULL mechanism, not a server.
#[must_use]
pub fn greeting() -> [u8; GREETING_BYTES] {
    let mut header = vec![SIGNATURE_FIRST];
    header.extend_from_slice(&SIGNATURE_PADDING);
    header.extend_from_slice(&[SIGNATURE_LAST, MAJOR_VERSION, MINOR_VERSION]);
    header.extend_from_slice(NULL_MECHANISM);

    let mut bytes = [0; GREETING_BYTES];
    for (slot, byte) in bytes.iter_mut().zip(header) {
        *slot = byte;
    }
    bytes
}

/// Reads a peer's greeting, and gives the version to speak with it.
///
/// # Errors
///
/// [`ZmtpError::BadSignature`], [`ZmtpError::UnsupportedVersion`] or
/// [`ZmtpError::UnsupportedMechanism`].
pub fn parse_greeting(bytes: &[u8; GREETING_BYTES]) -> Result<MinorVersion, ZmtpError> {
    let byte_at = |position: usize| bytes.get(position).copied().unwrap_or_default();

    check_signature(bytes)?;
    let major = byte_at(MAJOR_VERSION_POSITION);
    if major < MAJOR_VERSION {
        return Err(ZmtpError::UnsupportedVersion { major });
    }

    if mechanism_name(bytes) != NULL_MECHANISM {
        return Err(ZmtpError::UnsupportedMechanism);
    }

    let is_version_3_0 = major == MAJOR_VERSION && byte_at(MINOR_VERSION_POSITION) == 0;
    if is_version_3_0 {
        return Ok(MinorVersion::Zero);
    }
    Ok(MinorVersion::One)
}

/// Checks the signature at the start of a greeting, of which it is the first [`SIGNATURE_BYTES`].
pub(crate) fn check_signature(greeting: &[u8]) -> Result<(), ZmtpError> {
    let is_right = greeting.first() == Some(&SIGNATURE_FIRST)
        && greeting.get(SIGNATURE_LAST_POSITION) == Some(&SIGNATURE_LAST);
    if is_right {
        Ok(())
    } else {
        Err(ZmtpError::BadSignature)
    }
}

/// The mechanism's name, without its padding.
fn mechanism_name(greeting: &[u8; GREETING_BYTES]) -> &[u8] {
    let field_end = MECHANISM_POSITION + MECHANISM_FIELD_BYTES;
    let field = greeting
        .get(MECHANISM_POSITION..field_end)
        .unwrap_or_default();
    field.split(|byte| *byte == 0).next().unwrap_or_default()
}
