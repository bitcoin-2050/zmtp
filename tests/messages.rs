// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Whole messages: the topic, the hash and the counter of a node, together.

#![allow(
    clippy::unwrap_used,
    reason = "a failure is the test failure, with its location"
)]

use std::io::{self, Read, Write};

use bitcoin2050_zmtp::{
    FrameKind, FrameReader, MOST_MESSAGE_PARTS, MinorVersion, Ping, ReadFrameError, Subscription,
    ZmtpError, encode_message, frame_header, write_frame,
};

const MAX_PART_BYTES: usize = 1_024;

fn notification(topic: &str, number: u8) -> Vec<Vec<u8>> {
    vec![topic.into(), vec![number; 32], vec![number, 0, 0, 0]]
}

fn bytes_of(parts: &[Vec<u8>]) -> Vec<u8> {
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    encode_message(&parts)
}

/// Gives one byte, then a timeout, then one byte.
struct Slow<'bytes> {
    left: &'bytes [u8],
    is_late: bool,
}

impl Read for Slow<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.is_late = !self.is_late;
        if self.is_late {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = buffer.len().min(1);
        self.left.read(buffer.get_mut(..count).unwrap())
    }
}

#[test]
fn passing_the_messages_of_two_topics_come_one_by_one() {
    let sent = [notification("hashblock", 1), notification("hashtx", 2)];
    let bytes: Vec<u8> = sent.iter().flat_map(|parts| bytes_of(parts)).collect();
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    for expected in sent {
        assert_eq!(reader.next_message().unwrap(), Some(expected));
    }
    assert_eq!(reader.next_message().unwrap(), None);
}

#[test]
fn breaking_a_message_cut_between_two_parts_is_not_given() {
    let parts = notification("hashblock", 1);
    let whole = bytes_of(&parts);
    let first_part = bytes_of(parts.get(..1).unwrap()).len();
    let cut = whole.get(..first_part).unwrap();
    let error = FrameReader::new(cut, MAX_PART_BYTES).next_message();
    assert!(matches!(
        error,
        Err(ReadFrameError::Stream(error)) if error.kind() == io::ErrorKind::UnexpectedEof
    ));
}

/// Parts without an end would fill the memory.
#[test]
fn breaking_a_message_of_too_many_parts_is_refused() {
    let most = vec![Vec::new(); MOST_MESSAGE_PARTS];
    let mut reader_bytes = bytes_of(&most);
    let mut reader = FrameReader::new(reader_bytes.as_slice(), MAX_PART_BYTES);
    assert_eq!(reader.next_message().unwrap(), Some(most.clone()));

    let mut one_more = most;
    one_more.push(Vec::new());
    reader_bytes = bytes_of(&one_more);
    let error = FrameReader::new(reader_bytes.as_slice(), MAX_PART_BYTES).next_message();
    let Err(ReadFrameError::Refused(refusal)) = error else {
        panic!("{error:?}");
    };
    assert_eq!(refusal, ZmtpError::TooManyParts);
    assert_eq!(refusal.to_string(), "a message of more than 64 parts");
}

#[test]
fn neutral_a_command_between_two_messages_is_left_out() {
    let subscription = Subscription::Subscribe("hashblock".into());
    let mut bytes = subscription.encode(MinorVersion::One);
    let expected = notification("hashblock", 1);
    bytes.extend(bytes_of(&expected));
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    assert_eq!(reader.next_message().unwrap(), Some(expected));
}

/// A timeout in the middle of a message: the next call goes on, with the parts already there.
#[test]
fn derived_a_message_goes_through_a_timeout_at_every_byte() {
    let expected = notification("hashblock", 1);
    let bytes = bytes_of(&expected);
    let slow = Slow {
        left: &bytes,
        is_late: false,
    };
    let mut reader = FrameReader::new(slow, MAX_PART_BYTES);
    let mut timeouts = 0;
    let message = loop {
        match reader.next_message() {
            Ok(message) => break message,
            Err(ReadFrameError::Stream(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                timeouts += 1;
            }
            Err(refused) => panic!("{refused}"),
        }
    };
    assert_eq!(message, Some(expected));
    assert_eq!(timeouts, bytes.len());
}

/// Gives these bytes, one read each, and a timeout where there is none; keeps what is written to it.
#[derive(Default)]
struct Conversation {
    received: Vec<Option<Vec<u8>>>,
    sent: Vec<u8>,
}

impl Read for Conversation {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.received.is_empty() {
            return Ok(0);
        }
        let bytes = self.received.remove(0);
        let bytes = bytes.ok_or(io::ErrorKind::WouldBlock)?;
        bytes.as_slice().read(buffer)
    }
}

impl Write for Conversation {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sent.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn frame(kind: FrameKind, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::new();
    write_frame(&mut frame, kind, body);
    frame
}

/// A timeout falls between the two parts of a message, and the program goes on frame by frame: it gets the
/// part received before the timeout, then the other. They were mixed with the next message.
#[test]
fn breaking_a_message_half_read_is_not_mixed_with_the_next() {
    let conversation = Conversation {
        received: vec![
            Some(frame(FrameKind::MessagePart, b"alarm")),
            None,
            Some(frame(FrameKind::LastMessagePart, b"off")),
            Some(encode_message(&[b"door", b"open"])),
        ],
        ..Conversation::default()
    };
    let mut reader = FrameReader::new(conversation, MAX_PART_BYTES);
    let timeout = reader.next_message().unwrap_err();
    assert!(
        matches!(timeout, ReadFrameError::Stream(error) if error.kind() == io::ErrorKind::WouldBlock)
    );

    let first = reader.next_frame().unwrap().unwrap();
    assert_eq!(
        (first.kind, first.body),
        (FrameKind::MessagePart, &b"alarm"[..])
    );
    assert_eq!(first.encoded_bytes, 2 + 5);
    let second = reader.next_frame().unwrap().unwrap();
    assert_eq!(
        (second.kind, second.body),
        (FrameKind::LastMessagePart, &b"off"[..])
    );
    let next = reader.next_message().unwrap().unwrap();
    assert_eq!(next, [b"door".to_vec(), b"open".to_vec()]);
}

/// The other way round: what is left of a message is given whole.
#[test]
fn inverse_the_rest_of_a_message_begun_by_frames_is_given_as_a_message() {
    let bytes = encode_message(&[b"topic", b"one", b"two"]);
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    assert_eq!(reader.next_frame().unwrap().unwrap().body, b"topic");
    let rest = reader.next_message().unwrap().unwrap();
    assert_eq!(rest, [b"one".to_vec(), b"two".to_vec()]);
}

/// The stream ends after a part that said that others follow, however that part was given: it is no end between two messages.
#[test]
fn breaking_a_stream_that_ends_in_a_message_begun_by_frames_is_an_error() {
    let first_part = frame(FrameKind::MessagePart, b"topic");
    let command = Ping::new().encode();
    for received in [
        vec![Some(first_part.clone())],
        vec![Some(first_part.clone()), Some(command)],
        vec![Some(first_part), None],
    ] {
        let is_cut_by_a_timeout = received.contains(&None);
        let conversation = Conversation {
            received,
            ..Conversation::default()
        };
        let mut reader = FrameReader::new(conversation, MAX_PART_BYTES);
        if is_cut_by_a_timeout {
            reader.next_message().unwrap_err();
        }
        assert_eq!(reader.next_frame().unwrap().unwrap().body, b"topic");

        let end = reader.next_message();

        assert!(
            matches!(&end, Err(ReadFrameError::Stream(error)) if error.kind() == io::ErrorKind::UnexpectedEof),
            "{end:?}"
        );
    }
}

/// Once the last part was given, by a frame or in a message, the stream may end.
#[test]
fn neutral_a_stream_that_ends_after_the_last_part_ends_between_two_messages() {
    let bytes = encode_message(&[b"topic", b"news"]);
    let mut by_frames = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    by_frames.next_frame().unwrap().unwrap();
    let mut begun_by_a_frame = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    begun_by_a_frame.next_frame().unwrap().unwrap();

    by_frames.next_frame().unwrap().unwrap();
    begun_by_a_frame.next_message().unwrap().unwrap();

    assert_eq!(by_frames.next_message().unwrap(), None);
    assert_eq!(begun_by_a_frame.next_message().unwrap(), None);
}

/// Three parts come, then a timeout, and the first is given by a frame: the message that the others make has 64 at most too.
#[test]
fn breaking_the_parts_given_by_frames_do_not_raise_the_limit_of_the_others() {
    for (later_parts, is_accepted) in [
        (MOST_MESSAGE_PARTS - 2, true),
        (MOST_MESSAGE_PARTS - 1, false),
    ] {
        let first_parts = frame(FrameKind::MessagePart, b"").repeat(3);
        let conversation = Conversation {
            received: vec![
                Some(first_parts),
                None,
                Some(encode_message(&vec![&b""[..]; later_parts])),
            ],
            ..Conversation::default()
        };
        let mut reader = FrameReader::new(conversation, MAX_PART_BYTES);
        reader.next_message().unwrap_err();
        reader.next_frame().unwrap().unwrap();

        let outcome = reader.next_message();

        if is_accepted {
            assert_eq!(outcome.unwrap().unwrap().len(), MOST_MESSAGE_PARTS);
        } else {
            assert!(
                matches!(
                    outcome,
                    Err(ReadFrameError::Refused(ZmtpError::TooManyParts))
                ),
                "{outcome:?}"
            );
        }
    }
}

/// A publisher that checks that its subscribers are there leaves those who do not answer.
#[test]
fn passing_heartbeats_are_answered_while_a_message_is_waited_for() {
    let ping = Ping::with_time_to_live(std::time::Duration::from_secs(1));
    let conversation = Conversation {
        received: vec![
            Some(ping.encode()),
            Some(frame(FrameKind::MessagePart, b"topic")),
            Some(ping.encode()),
            Some(frame(FrameKind::LastMessagePart, b"news")),
        ],
        ..Conversation::default()
    };
    let mut reader = FrameReader::new(conversation, MAX_PART_BYTES);
    let message = reader.next_message_answering_pings().unwrap().unwrap();
    assert_eq!(message, [b"topic".to_vec(), b"news".to_vec()]);
    let answered = std::mem::take(&mut reader.stream_mut().sent);
    assert_eq!(answered, [ping.pong(), ping.pong()].concat());
    assert_eq!(reader.next_message_answering_pings().unwrap(), None);
}

/// Whoever only listens answers nothing.
#[test]
fn neutral_heartbeats_are_passed_over_by_a_plain_read() {
    let conversation = Conversation {
        received: vec![Some(Ping::new().encode()), Some(encode_message(&[b"news"]))],
        ..Conversation::default()
    };
    let mut reader = FrameReader::new(conversation, MAX_PART_BYTES);
    assert_eq!(reader.next_message().unwrap().unwrap(), [b"news".to_vec()]);
    assert_eq!(reader.stream_mut().sent, b"");
}

/// A large part is sent from where it is, after its header alone.
#[test]
fn derived_a_header_then_a_body_make_the_frame() {
    for body_bytes in [0, 1, 255, 256, 70_000] {
        for kind in [
            FrameKind::MessagePart,
            FrameKind::LastMessagePart,
            FrameKind::Command,
        ] {
            let body = vec![7; body_bytes];
            let whole = [frame_header(kind, body_bytes), body.clone()].concat();
            assert!(whole == frame(kind, &body), "{kind:?}, {body_bytes}");
        }
    }
}

/// What the other side did, and not what the read lacked.
#[test]
fn derived_a_connection_closed_too_early_is_said_plainly() {
    let mut reader = FrameReader::new(&b"\x00\x05new"[..], MAX_PART_BYTES);
    let said = reader.next_message().unwrap_err().to_string();
    assert_eq!(
        said,
        "the peer closed the connection before the end of what it was saying"
    );
}
