// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The handshake of the NULL mechanism: a `READY` command each way, whose properties name
//! the socket type (ZMTP 3.x, "The NULL Security Mechanism").

use std::io::{Read, Write};

use crate::command::{self, push_short_field, split_long_field, split_short_field};
use crate::frame::{FrameHeader, LONG_HEADER_BYTES, SHORT_HEADER_BYTES};
use crate::greeting::{SIGNATURE_BYTES, check_signature};
use crate::{
    DecodedFrame, FrameKind, GREETING_BYTES, MinorVersion, ReadFrameError, SocketType, ZmtpError,
    greeting, parse_greeting, write_frame,
};

/// The largest `READY` accepted: its properties are a few short names.
const MAX_READY_BYTES: usize = 64 * 1024;

/// The largest identity: ZMTP gives it the room of a length on one byte.
const MAX_IDENTITY_BYTES: usize = 255;

/// Who is at the other end of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Peer {
    /// The version to speak with it.
    pub version: MinorVersion,
    /// The type of its socket, which may talk to ours.
    pub socket_type: SocketType,
    /// The name that its program gave to its socket, `ZMQ_ROUTING_ID` for libzmq; empty when it gave none. It says
    /// what it likes: this is not a proof of who it is.
    pub identity: Vec<u8>,
}

/// Opens a connection for a socket of type `own_type`: the greetings, then the `READY`
/// commands, each way. Either side of the connection calls it.
///
/// Nothing is read past the peer's `READY`: a [`FrameReader`](crate::FrameReader) takes the
/// stream from there. Set a timeout on the stream first: a peer may never answer. That timeout is for each read,
/// and a peer may give one byte at a time: a server open to strangers also closes, from another thread, a
/// connection whose handshake lasts.
///
/// # Errors
///
/// [`ReadFrameError::Stream`] when the stream fails or ends, and [`ReadFrameError::Refused`]
/// as [`parse_greeting`] and [`check_peer_ready`] refuse.
pub fn shake_hands(
    stream: &mut (impl Read + Write),
    own_type: SocketType,
) -> Result<Peer, ReadFrameError> {
    shake_hands_as(stream, own_type, b"")
}

/// [`shake_hands`], with a name for our socket, of 255 bytes at most: a `ROUTER` of libzmq then knows this program again
/// when it comes back. Take none that starts with a zero byte: libzmq keeps those for the names that it makes itself,
/// refuses none, and could give the same one to another socket.
///
/// # Errors
///
/// Those of [`shake_hands`], and [`ReadFrameError::Refused`] with [`ZmtpError::IdentityTooLong`], for our name before
/// anything is sent, or for that of the peer.
pub fn shake_hands_as(
    stream: &mut (impl Read + Write),
    own_type: SocketType,
    identity: &[u8],
) -> Result<Peer, ReadFrameError> {
    check_identity(identity)?;
    stream.write_all(&greeting())?;
    let mut peer_greeting = [0; GREETING_BYTES];
    let (signature, after_signature) = peer_greeting.split_at_mut(SIGNATURE_BYTES);
    stream.read_exact(signature)?;
    // Another kind of server says a few words and waits: no need to wait for the rest of a greeting.
    check_signature(signature)?;
    stream.read_exact(after_signature)?;
    let version = parse_greeting(&peer_greeting)?;

    stream.write_all(&ready_command_as(own_type, identity))?;
    let answer = read_first_frame(stream)?;
    let ready = match FrameHeader::decode(&answer, MAX_READY_BYTES)? {
        Some(header) => ready_body(header.frame_in(&answer))?,
        None => return Err(ZmtpError::UnexpectedCommand.into()),
    };
    Ok(Peer {
        version,
        socket_type: check_peer_ready(ready, own_type)?,
        identity: peer_identity(ready)?.to_vec(),
    })
}

/// The bytes of the next frame of `stream`, and none after it.
fn read_first_frame(stream: &mut impl Read) -> Result<Vec<u8>, ReadFrameError> {
    let mut frame = Vec::new();
    let mut wanted_bytes = SHORT_HEADER_BYTES;
    while frame.len() < wanted_bytes {
        let received_bytes = frame.len();
        frame.resize(wanted_bytes, 0);
        let missing_part = frame.get_mut(received_bytes..).unwrap_or_default();
        stream.read_exact(missing_part)?;
        let header = FrameHeader::decode(&frame, MAX_READY_BYTES)?;
        wanted_bytes = header.map_or(LONG_HEADER_BYTES, FrameHeader::encoded_bytes);
    }
    Ok(frame)
}

fn ready_body(answer: Option<DecodedFrame<'_>>) -> Result<&[u8], ZmtpError> {
    match answer {
        Some(frame) if frame.kind == FrameKind::Command => Ok(frame.body),
        Some(_) | None => Err(ZmtpError::UnexpectedCommand),
    }
}

/// The property that names a socket's type. Property names are compared without case.
const SOCKET_TYPE_PROPERTY: &[u8] = b"Socket-Type";
/// The property that names the socket itself.
const IDENTITY_PROPERTY: &[u8] = b"Identity";

/// Our `READY` command, a whole frame: it names the type of our socket.
#[must_use]
pub fn ready_command(own_type: SocketType) -> Vec<u8> {
    ready_command_as(own_type, b"")
}

/// The same with the name of our socket, when it has one.
fn ready_command_as(own_type: SocketType, identity: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    push_short_field(&mut body, command::READY);
    push_property(&mut body, SOCKET_TYPE_PROPERTY, own_type.name().as_bytes());
    if !identity.is_empty() {
        push_property(&mut body, IDENTITY_PROPERTY, identity);
    }

    let mut frame = Vec::new();
    write_frame(&mut frame, FrameKind::Command, &body);
    frame
}

fn push_property(body: &mut Vec<u8>, name: &'static [u8], value: &[u8]) {
    let value_size = u32::try_from(value.len()).unwrap_or(u32::MAX);
    push_short_field(body, name);
    body.extend_from_slice(&value_size.to_be_bytes());
    body.extend_from_slice(value);
}

/// Reads the body of the command a peer answers with, and gives its socket type when it
/// may talk to a socket of type `own_type`. The first `Socket-Type` property decides; other
/// properties are skipped.
///
/// # Errors
///
/// [`ZmtpError::RefusedByPeer`] for an `ERROR` command, [`ZmtpError::UnexpectedCommand`] for
/// another one, [`ZmtpError::MalformedCommand`] when a field overruns the body, and
/// [`ZmtpError::IncompatibleSocketType`].
pub fn check_peer_ready(body: &[u8], own_type: SocketType) -> Result<SocketType, ZmtpError> {
    let (name, content) = split_short_field(body)?;
    if name == command::ERROR {
        let (reason, _rest) = split_short_field(content)?;
        return Err(ZmtpError::RefusedByPeer {
            reason: reason.to_vec(),
        });
    }
    if name != command::READY {
        return Err(ZmtpError::UnexpectedCommand);
    }

    let peer_type = find_property(content, SOCKET_TYPE_PROPERTY)?.and_then(SocketType::from_name);
    peer_type
        .filter(|peer_type| own_type.talks_to(*peer_type))
        .ok_or(ZmtpError::IncompatibleSocketType {
            own_type,
            peer_type,
        })
}

/// The name of the peer's socket in the body of its `READY`; empty when it gives none.
fn peer_identity(ready_body: &[u8]) -> Result<&[u8], ZmtpError> {
    let (_command_name, properties) = split_short_field(ready_body)?;
    let identity = find_property(properties, IDENTITY_PROPERTY)?.unwrap_or_default();
    check_identity(identity)?;
    Ok(identity)
}

fn check_identity(identity: &[u8]) -> Result<(), ZmtpError> {
    if identity.len() > MAX_IDENTITY_BYTES {
        return Err(ZmtpError::IdentityTooLong {
            size_bytes: identity.len(),
        });
    }
    Ok(())
}

/// The value of the first property of this name, once all of them are read: one that overruns the body refuses it.
fn find_property<'body>(
    mut properties: &'body [u8],
    wanted_name: &[u8],
) -> Result<Option<&'body [u8]>, ZmtpError> {
    let mut found = None;
    while !properties.is_empty() {
        let (name, after_name) = split_short_field(properties)?;
        let (value, rest) = split_long_field(after_name)?;
        if found.is_none() && name.eq_ignore_ascii_case(wanted_name) {
            found = Some(value);
        }
        properties = rest;
    }
    Ok(found)
}
