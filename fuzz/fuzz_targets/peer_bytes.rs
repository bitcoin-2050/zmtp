// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Everything a peer can send, on any bytes:
//!
//! - nothing panics;
//! - the two ways to read frames give the same frames, then the same refusal;
//! - the messages read are made of these frames, whichever way they are read;
//! - a body read is within the limit;
//! - heartbeats are answered by whole frames, wherever the stream cuts them, and change no message;
//! - a frame or a subscription read, written again, reads the same.

#![no_main]

use std::io::{self, Read, Write};

use bitcoin2050_zmtp::{
    DecodedFrame, FrameKind, FrameReader, GREETING_BYTES, MinorVersion, Ping, ReadFrameError,
    SocketType, Subscription, check_peer_ready, decode_frame, parse_greeting, write_frame,
};
use libfuzzer_sys::fuzz_target;

/// Small enough for the inputs of the fuzzer to go above it.
const MAX_BODY_BYTES: usize = 1024;

fuzz_target!(|bytes: &[u8]| {
    if let Some(peer_greeting) = bytes.first_chunk::<GREETING_BYTES>() {
        let _version = parse_greeting(peer_greeting);
    }
    for own_type in SocketType::ALL {
        if let Ok(peer_type) = check_peer_ready(bytes, own_type) {
            assert!(own_type.talks_to(peer_type));
        }
    }
    check_frames(bytes);
    check_messages(bytes);
    check_answers(bytes);
});

/// A connection that takes a few bytes at once, and asks for time after each of them.
struct Narrow<'bytes> {
    received: &'bytes [u8],
    most_taken_bytes: usize,
    is_full: bool,
    sent: Vec<u8>,
}

impl Read for Narrow<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.received.read(buffer)
    }
}

impl Write for Narrow<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.is_full = !self.is_full;
        if self.is_full {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let taken = bytes.get(..self.most_taken_bytes).unwrap_or(bytes);
        self.sent.write(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The first byte says how many bytes the connection takes at once.
fn check_answers(bytes: &[u8]) {
    let Some((most_taken, received)) = bytes.split_first() else {
        return;
    };
    let narrow = Narrow {
        received,
        most_taken_bytes: usize::from(*most_taken).max(1),
        is_full: false,
        sent: Vec::new(),
    };
    let mut answering = FrameReader::new(narrow, MAX_BODY_BYTES);
    let mut listening = FrameReader::new(received, MAX_BODY_BYTES);
    while let Ok(Some(message)) = listening.next_message() {
        assert!(
            matches!(answering.next_message_answering_pings(), Ok(Some(same)) if same == message)
        );
    }
    assert!(!matches!(
        answering.next_message_answering_pings(),
        Ok(Some(_))
    ));
    while answering.send(&[]).is_err() {}
    let sent = std::mem::take(&mut answering.stream_mut().sent);
    let mut left = sent.as_slice();
    while let Ok(Some(answer)) = decode_frame(left, MAX_BODY_BYTES) {
        assert_eq!(answer.kind, FrameKind::Command);
        assert!(answer.body.starts_with(b"\x04PONG"));
        left = left.get(answer.encoded_bytes..).unwrap_or_default();
    }
    assert_eq!(left, b"");
}

/// The parts of whole messages, and of the one that the bytes do not end, must be those that the frames give.
fn check_messages(bytes: &[u8]) {
    let mut frames = FrameReader::new(bytes, MAX_BODY_BYTES);
    let mut owned = FrameReader::new(bytes, MAX_BODY_BYTES);
    let mut kept = FrameReader::new(bytes, MAX_BODY_BYTES);
    let mut in_place = FrameReader::new(bytes, MAX_BODY_BYTES);
    while let Ok(Some(message)) = in_place.next_message_in_place() {
        assert!(matches!(owned.next_message(), Ok(Some(copy)) if copy == message.to_vec()));
        assert!(
            matches!(kept.next_message_to_keep(), Ok(Some(copy)) if copy.parts().eq(message.parts()))
        );
        for part in message.parts() {
            assert_eq!(next_part(&mut frames), Some(part.to_vec()));
        }
    }
    assert!(!matches!(owned.next_message(), Ok(Some(_))));
}

/// The next frame that is a part of a message.
fn next_part(frames: &mut FrameReader<&[u8]>) -> Option<Vec<u8>> {
    while let Ok(Some(frame)) = frames.next_frame() {
        if frame.kind != FrameKind::Command {
            return Some(frame.body.to_vec());
        }
    }
    None
}

fn check_frames(bytes: &[u8]) {
    let mut reader = FrameReader::new(bytes, MAX_BODY_BYTES);
    let mut rest = bytes;
    loop {
        let decoded = decode_frame(rest, MAX_BODY_BYTES);
        match reader.next_frame() {
            Ok(Some(frame)) => {
                assert_eq!(decoded, Ok(Some(frame)));
                assert!(frame.body.len() <= MAX_BODY_BYTES);
                check_written_again(frame);
                rest = rest.get(frame.encoded_bytes..).unwrap_or_default();
            }
            Ok(None) => {
                assert_eq!(rest, b"");
                return;
            }
            Err(ReadFrameError::Refused(refusal)) => {
                assert_eq!(decoded, Err(refusal));
                return;
            }
            Err(ReadFrameError::Stream(_)) => {
                assert_eq!(decoded, Ok(None));
                return;
            }
        }
    }
}

fn check_written_again(frame: DecodedFrame<'_>) {
    let mut written = Vec::new();
    write_frame(&mut written, frame.kind, frame.body);
    let read_again = decode_frame(&written, MAX_BODY_BYTES);
    assert!(
        matches!(read_again, Ok(Some(again)) if again.kind == frame.kind && again.body == frame.body)
    );

    if let Ok(Some(ping)) = Ping::parse(frame.kind, frame.body) {
        let pong = ping.pong();
        assert!(matches!(decode_frame(&pong, MAX_BODY_BYTES), Ok(Some(_))));
    }

    let Ok(Some(subscription)) = Subscription::parse(frame.kind, frame.body) else {
        return;
    };
    for version in [MinorVersion::Zero, MinorVersion::One] {
        let sent = subscription.encode(version);
        // The other form of a subscription can be a few bytes longer than the one read.
        let received = decode_frame(&sent, 2 * MAX_BODY_BYTES);
        assert!(
            matches!(received, Ok(Some(again)) if Subscription::parse(again.kind, again.body) == Ok(Some(subscription.clone())))
        );
    }
}
