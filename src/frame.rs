// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Frames: a flags byte, the size of the body on one byte or eight, the body (ZMTP 3.x,
//! "Framing").

use crate::ZmtpError;

/// The bits of the flags byte; the five others are zero.
const FLAG_MORE: u8 = 0x01;
const FLAG_LONG: u8 = 0x02;
const FLAG_COMMAND: u8 = 0x04;
const KNOWN_FLAGS: u8 = FLAG_MORE | FLAG_LONG | FLAG_COMMAND;

/// The flags, then the size on one byte.
pub(crate) const SHORT_HEADER_BYTES: usize = 2;
/// The flags, then the size on eight bytes, the most significant first.
pub(crate) const LONG_HEADER_BYTES: usize = 9;

/// What a frame is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// A part of a message, which the next part follows.
    MessagePart,
    /// The last part of a message, or its only one.
    LastMessagePart,
    /// A command, always a single frame.
    Command,
}

impl FrameKind {
    const fn flags(self) -> u8 {
        match self {
            FrameKind::MessagePart => FLAG_MORE,
            FrameKind::LastMessagePart => 0,
            FrameKind::Command => FLAG_COMMAND,
        }
    }

    /// The kind `flags` give. A command is a single frame, whatever its "more" bit says.
    const fn of_flags(flags: u8) -> FrameKind {
        if flags & FLAG_COMMAND != 0 {
            FrameKind::Command
        } else if flags & FLAG_MORE != 0 {
            FrameKind::MessagePart
        } else {
            FrameKind::LastMessagePart
        }
    }
}

/// A frame decoded in place, from bytes already received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedFrame<'bytes> {
    /// What it is.
    pub kind: FrameKind,
    /// What it holds.
    pub body: &'bytes [u8],
    /// The size of the whole frame: the next one starts there.
    pub encoded_bytes: usize,
}

/// Appends one frame to `output`, with the shortest form of its size.
pub fn write_frame(output: &mut Vec<u8>, kind: FrameKind, body: &[u8]) {
    output.extend_from_slice(&frame_header(kind, body.len()));
    output.extend_from_slice(body);
}

/// What comes before a body of `body_bytes` in its frame. With a large body, a file for example, write this,
/// then the body from where it is: nothing is copied.
#[must_use]
pub fn frame_header(kind: FrameKind, body_bytes: usize) -> Vec<u8> {
    if let Ok(short_size) = u8::try_from(body_bytes) {
        return vec![kind.flags(), short_size];
    }
    // A length in memory always fits: no processor has more than 64 bits of address.
    let long_size = u64::try_from(body_bytes).unwrap_or(u64::MAX);
    let mut header = vec![kind.flags() | FLAG_LONG];
    header.extend_from_slice(&long_size.to_be_bytes());
    header
}

/// A message, one frame per part; nothing when there is no part.
#[must_use]
pub fn encode_message(parts: &[&[u8]]) -> Vec<u8> {
    let Some((last_part, first_parts)) = parts.split_last() else {
        return Vec::new();
    };
    let largest_size: usize = parts
        .iter()
        .map(|part| part.len() + LONG_HEADER_BYTES)
        .sum();
    let mut output = Vec::with_capacity(largest_size);
    for part in first_parts {
        write_frame(&mut output, FrameKind::MessagePart, part);
    }
    write_frame(&mut output, FrameKind::LastMessagePart, last_part);
    output
}

/// Decodes the frame at the start of `bytes`; `None` when its end is still to come.
///
/// A size above `max_body_bytes` is refused as soon as it is read, without waiting for a
/// body the caller does not want.
///
/// # Errors
///
/// [`ZmtpError::UnknownFlags`] or [`ZmtpError::FrameTooLarge`].
pub fn decode_frame(
    bytes: &[u8],
    max_body_bytes: usize,
) -> Result<Option<DecodedFrame<'_>>, ZmtpError> {
    let Some(header) = FrameHeader::decode(bytes, max_body_bytes)? else {
        return Ok(None);
    };
    Ok(header.frame_in(bytes))
}

/// What comes before the body of a frame, within the caller's limit.
#[derive(Clone, Copy)]
pub(crate) struct FrameHeader {
    kind: FrameKind,
    header_bytes: usize,
    body_bytes: usize,
}

impl FrameHeader {
    /// The header at the start of `bytes`; `None` when its end is still to come.
    pub(crate) fn decode(
        bytes: &[u8],
        max_body_bytes: usize,
    ) -> Result<Option<FrameHeader>, ZmtpError> {
        let Some((&flags, after_flags)) = bytes.split_first() else {
            return Ok(None);
        };
        if flags & !KNOWN_FLAGS != 0 {
            return Err(ZmtpError::UnknownFlags { flags });
        }
        let (header_bytes, size_bytes) = if flags & FLAG_LONG == 0 {
            let short_size = after_flags.first().copied().map(u64::from);
            (SHORT_HEADER_BYTES, short_size)
        } else {
            let long_size = after_flags.first_chunk().copied().map(u64::from_be_bytes);
            (LONG_HEADER_BYTES, long_size)
        };
        let Some(size_bytes) = size_bytes else {
            return Ok(None);
        };
        Ok(Some(FrameHeader {
            kind: FrameKind::of_flags(flags),
            header_bytes,
            body_bytes: accepted_size(size_bytes, max_body_bytes)?,
        }))
    }

    pub(crate) const fn kind(self) -> FrameKind {
        self.kind
    }

    /// The size of what comes before the body.
    pub(crate) const fn header_bytes(self) -> usize {
        self.header_bytes
    }

    /// The size of the whole frame.
    pub(crate) const fn encoded_bytes(self) -> usize {
        self.header_bytes.saturating_add(self.body_bytes)
    }

    /// The frame of this header, which starts `bytes`; `None` when its end is still to come.
    pub(crate) fn frame_in(self, bytes: &[u8]) -> Option<DecodedFrame<'_>> {
        let body = bytes.get(self.header_bytes..self.encoded_bytes())?;
        Some(DecodedFrame {
            kind: self.kind,
            body,
            encoded_bytes: self.encoded_bytes(),
        })
    }
}

fn accepted_size(size_bytes: u64, max_body_bytes: usize) -> Result<usize, ZmtpError> {
    usize::try_from(size_bytes)
        .ok()
        .filter(|size| *size <= max_body_bytes)
        .ok_or(ZmtpError::FrameTooLarge {
            size_bytes,
            max_body_bytes,
        })
}
