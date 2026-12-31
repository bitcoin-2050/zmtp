// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The body of a command: its name on one length byte, then what the command holds.

use crate::ZmtpError;

/// The names of the commands this crate speaks (ZMTP 3.1).
pub(crate) const READY: &[u8] = b"READY";
pub(crate) const ERROR: &[u8] = b"ERROR";
pub(crate) const SUBSCRIBE: &[u8] = b"SUBSCRIBE";
pub(crate) const CANCEL: &[u8] = b"CANCEL";
pub(crate) const PING: &[u8] = b"PING";
pub(crate) const PONG: &[u8] = b"PONG";

/// Appends `field`, at most 255 bytes, after its length on one byte.
pub(crate) fn push_short_field(output: &mut Vec<u8>, field: &'static [u8]) {
    let length = u8::try_from(field.len()).unwrap_or(u8::MAX);
    output.push(length);
    output.extend_from_slice(field);
}

/// Splits `bytes` after a field that starts with its length on one byte: the field, then
/// the rest. The body of a command splits so into its name and its content.
pub(crate) fn split_short_field(bytes: &[u8]) -> Result<(&[u8], &[u8]), ZmtpError> {
    let (length, rest) = bytes.split_first().ok_or(ZmtpError::MalformedCommand)?;
    rest.split_at_checked(usize::from(*length))
        .ok_or(ZmtpError::MalformedCommand)
}

/// Splits `bytes` after a field that starts with its length on four bytes, the most
/// significant first: the field, then the rest.
pub(crate) fn split_long_field(bytes: &[u8]) -> Result<(&[u8], &[u8]), ZmtpError> {
    let (length_bytes, rest) = bytes
        .split_first_chunk()
        .ok_or(ZmtpError::MalformedCommand)?;
    let length = usize::try_from(u32::from_be_bytes(*length_bytes))
        .map_err(|_too_large| ZmtpError::MalformedCommand)?;
    rest.split_at_checked(length)
        .ok_or(ZmtpError::MalformedCommand)
}
