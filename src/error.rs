// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Why bytes received are refused.

use std::fmt;
use std::io;

use crate::reader::MOST_MESSAGE_PARTS;
use crate::socket_type::SocketType;

/// Why a peer's bytes are refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZmtpError {
    /// The greeting's signature is not `0xFF`, eight bytes, `0x7F`.
    BadSignature,
    /// The peer speaks a version of ZMTP below 3.
    UnsupportedVersion {
        /// The major version announced.
        major: u8,
    },
    /// The peer asks for a security mechanism other than NULL.
    UnsupportedMechanism,
    /// The flags of a frame hold a bit no version 3 defines.
    UnknownFlags {
        /// The flags byte.
        flags: u8,
    },
    /// The peer announces a frame larger than the caller accepts.
    FrameTooLarge {
        /// The size announced.
        size_bytes: u64,
        /// The caller's limit.
        max_body_bytes: usize,
    },
    /// A message of more parts than [`MOST_MESSAGE_PARTS`](crate::MOST_MESSAGE_PARTS).
    TooManyParts,
    /// A command whose name or properties overrun its body.
    MalformedCommand,
    /// The peer sent something else than `READY` during the handshake.
    UnexpectedCommand,
    /// The peer refused the handshake with an `ERROR` command.
    RefusedByPeer {
        /// The reason it gives, made of whatever bytes it chose.
        reason: Vec<u8>,
    },
    /// The name of a socket is above the 255 bytes that ZMTP gives it.
    IdentityTooLong {
        /// Its size.
        size_bytes: usize,
    },
    /// The peer's `READY` names no socket type, or one that does not talk to ours.
    IncompatibleSocketType {
        /// Ours.
        own_type: SocketType,
        /// That of the peer; `None` when it names none, or one that nobody knows.
        peer_type: Option<SocketType>,
    },
}

impl fmt::Display for ZmtpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ZmtpError::BadSignature => formatter.write_str("the greeting is not ZMTP's"),
            ZmtpError::UnsupportedVersion { major } => {
                write!(formatter, "the peer speaks ZMTP {major}, below 3")
            }
            ZmtpError::UnsupportedMechanism => {
                formatter.write_str("the peer asks for a security mechanism other than NULL")
            }
            ZmtpError::UnknownFlags { flags } => {
                write!(formatter, "frame flags {flags:#04x} hold an unknown bit")
            }
            ZmtpError::FrameTooLarge {
                size_bytes,
                max_body_bytes,
            } => write!(
                formatter,
                "a frame of {size_bytes} bytes, above the limit of {max_body_bytes}"
            ),
            ZmtpError::TooManyParts => {
                write!(
                    formatter,
                    "a message of more than {MOST_MESSAGE_PARTS} parts"
                )
            }
            ZmtpError::MalformedCommand => {
                formatter.write_str("a command whose fields overrun its body")
            }
            ZmtpError::UnexpectedCommand => {
                formatter.write_str("the peer sent something else than READY during the handshake")
            }
            // Escaped: the peer chose these bytes, and an error ends in a log.
            ZmtpError::RefusedByPeer { reason } => write!(
                formatter,
                "the peer refused the handshake: \"{}\"",
                reason.escape_ascii()
            ),
            ZmtpError::IdentityTooLong { size_bytes } => write!(
                formatter,
                "the name of a socket is of {size_bytes} bytes, above the limit of 255"
            ),
            ZmtpError::IncompatibleSocketType {
                own_type,
                peer_type: Some(peer_type),
            } => write!(
                formatter,
                "the peer's socket is a {}, which does not talk to our {}",
                peer_type.name(),
                own_type.name()
            ),
            ZmtpError::IncompatibleSocketType {
                peer_type: None, ..
            } => formatter.write_str("the peer names no socket type that we know"),
        }
    }
}

impl std::error::Error for ZmtpError {}

/// Why a frame could not be read from a stream.
#[derive(Debug)]
pub enum ReadFrameError {
    /// The stream failed, or ended inside the frame ([`io::ErrorKind::UnexpectedEof`]).
    Stream(io::Error),
    /// The frame is refused.
    Refused(ZmtpError),
}

impl fmt::Display for ReadFrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // What the system says of a read that waited its whole time differs from one to the other, and no
            // person understands it.
            ReadFrameError::Stream(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                formatter.write_str("nothing came from the peer in the time given to a read")
            }
            ReadFrameError::Stream(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                formatter.write_str(
                    "the peer closed the connection before the end of what it was saying",
                )
            }
            ReadFrameError::Stream(error) => write!(formatter, "reading a frame: {error}"),
            ReadFrameError::Refused(error) => write!(formatter, "frame refused: {error}"),
        }
    }
}

impl std::error::Error for ReadFrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadFrameError::Stream(error) => Some(error),
            ReadFrameError::Refused(error) => Some(error),
        }
    }
}

impl From<io::Error> for ReadFrameError {
    fn from(error: io::Error) -> ReadFrameError {
        ReadFrameError::Stream(error)
    }
}

impl From<ZmtpError> for ReadFrameError {
    fn from(error: ZmtpError) -> ReadFrameError {
        ReadFrameError::Refused(error)
    }
}
