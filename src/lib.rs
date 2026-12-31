// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Publish and receive ZeroMQ messages from Rust, without libzmq.
//!
//! ZeroMQ is how many programs tell others that something happened: a Bitcoin node can announce
//! each new block and transaction with it. This crate speaks its protocol, ZMTP 3.1, over a
//! stream of yours, such as a `TcpStream`. It opens no socket and starts no thread.
//! To go on after a timeout, give it the `TimedTcpStream` of
//! [`bitcoin2050-timed-stream`](https://github.com/bitcoin-2050/timed-stream): on Windows, those of a `TcpStream` lose bytes.
//!
//! [`shake_hands`] opens a connection, [`FrameReader`] reads what comes, [`encode_message`]
//! writes, [`Subscription`] is what a subscriber asks for, and [`Ping`] the heartbeats some
//! peers send. What a peer sends is untrusted: a frame above your limit is refused before its
//! body is read.
//!
//! Written from rfc.zeromq.org, 37/ZMTP for version 3.1 and 23/ZMTP for version 3.0.
//!
//! ```
//! use bitcoin2050_zmtp::{FrameKind, decode_frame, encode_message};
//!
//! let bytes = encode_message(&[b"weather", b"rain"]);
//!
//! let topic = decode_frame(&bytes, 1024)?.expect("the whole frame is there");
//! assert_eq!(topic.kind, FrameKind::MessagePart);
//! assert_eq!(topic.body, b"weather");
//!
//! let text = decode_frame(&bytes[topic.encoded_bytes..], 1024)?.expect("so is this one");
//! assert_eq!(text.kind, FrameKind::LastMessagePart);
//! assert_eq!(text.body, b"rain");
//! # Ok::<(), bitcoin2050_zmtp::ZmtpError>(())
//! ```

#![warn(missing_debug_implementations)]

mod command;
mod error;
mod frame;
mod greeting;
mod handshake;
mod heartbeat;
mod message;
mod reader;
mod socket_type;
mod subscription;
mod unsent;

pub use error::{ReadFrameError, ZmtpError};
pub use frame::{DecodedFrame, FrameKind, decode_frame, encode_message, frame_header, write_frame};
pub use greeting::{GREETING_BYTES, MinorVersion, greeting, parse_greeting};
pub use handshake::{Peer, check_peer_ready, ready_command, shake_hands, shake_hands_as};
pub use heartbeat::Ping;
pub use message::{Message, OwnedMessage};
pub use reader::{FrameReader, MOST_MESSAGE_PARTS};
pub use socket_type::SocketType;
pub use subscription::Subscription;

/// Compiles the examples of the README with the doctests, so that they never go stale.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
