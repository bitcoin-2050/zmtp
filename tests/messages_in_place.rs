// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Messages read where they were received, without a copy.

#![allow(
    clippy::unwrap_used,
    reason = "a failure is the test failure, with its location"
)]

use std::io;

use bitcoin2050_zmtp::{
    FrameKind, FrameReader, MOST_MESSAGE_PARTS, Ping, ReadFrameError, ZmtpError, encode_message,
    write_frame,
};
use proptest::prelude::{ProptestConfig, any, prop, proptest};
use proptest::sample::Index;

use support::in_pieces::InPieces;

mod support;

const MAX_PART_BYTES: usize = 1_024;

#[test]
fn passing_the_parts_of_a_message_are_looked_at_where_they_are() {
    let bytes = encode_message(&[b"hashblock", b"", &[7, 0, 0, 0]]);
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);

    let message = reader.next_message_in_place().unwrap().unwrap();

    assert_eq!(message.part_count(), 3);
    assert_eq!(message.part(0), Some(&b"hashblock"[..]));
    let [topic, body, counter] = message.as_array().unwrap();
    assert_eq!((topic, body), (&b"hashblock"[..], &b""[..]));
    assert_eq!(counter, [7, 0, 0, 0]);
    assert_eq!(message.parts().len(), 3);
    assert_eq!(
        format!("{message:?}"),
        "[[104, 97, 115, 104, 98, 108, 111, 99, 107], [], [7, 0, 0, 0]]"
    );
    assert!(reader.next_message_in_place().unwrap().is_none());
}

/// Each part is small beside the buffer, and all of them together are not.
#[test]
fn passing_a_message_larger_than_the_buffer_is_whole() {
    let parts: Vec<Vec<u8>> = (0..40).map(|number| vec![number; 1_000]).collect();
    let borrowed: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let bytes = encode_message(&borrowed).repeat(3);
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    for _ in 0..3 {
        let message = reader.next_message_in_place().unwrap().unwrap();
        assert!(message.parts().eq(borrowed.iter().copied()));
    }
    assert!(reader.next_message_in_place().unwrap().is_none());
}

/// A program that waits for three parts must see that there are two, and not read a third one that is empty.
#[test]
fn breaking_a_message_of_another_shape_is_not_taken_for_the_one_expected() {
    let bytes = encode_message(&[b"hashblock", b"body"]);
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);

    let message = reader.next_message_in_place().unwrap().unwrap();

    assert_eq!(message.as_array::<3>(), None);
    assert_eq!(message.as_array::<1>(), None);
    assert_eq!(message.part(2), None);
}

/// The refusal is the same each time: nothing of what follows is ever taken for a message.
#[test]
fn breaking_a_message_of_too_many_parts_stays_refused() {
    let bytes = encode_message(&vec![&b""[..]; MOST_MESSAGE_PARTS + 1]);
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    for _ in 0..3 {
        let refusal = reader.next_message_in_place().unwrap_err();
        assert!(
            matches!(refusal, ReadFrameError::Refused(ZmtpError::TooManyParts)),
            "{refusal}"
        );
    }
}

/// libzmq may say that it is there between two parts of a message.
#[test]
fn neutral_heartbeats_between_the_parts_change_nothing_to_the_message() {
    let ping = Ping::new();
    let mut bytes = Vec::new();
    write_frame(&mut bytes, FrameKind::MessagePart, b"topic");
    bytes.extend(ping.encode());
    write_frame(&mut bytes, FrameKind::MessagePart, b"");
    bytes.extend(ping.encode());
    bytes.extend(ping.encode());
    write_frame(&mut bytes, FrameKind::MessagePart, &[9; 300]);
    write_frame(&mut bytes, FrameKind::LastMessagePart, b"end");
    bytes.extend(encode_message(&[b"the next one"]));
    let mut reader = FrameReader::new(InPieces::new(bytes, vec![usize::MAX]), MAX_PART_BYTES);
    assert!(
        reader.next_message_in_place_answering_pings().is_err(),
        "a timeout"
    );

    let message = reader
        .next_message_in_place_answering_pings()
        .unwrap()
        .unwrap();

    let parts = message.as_array().unwrap();
    assert_eq!(parts, [&b"topic"[..], b"", &[9; 300], b"end"]);
    assert_eq!(reader.stream_mut().sent, ping.pong().repeat(3));
    let next = reader.next_message_in_place().unwrap().unwrap();
    assert_eq!(next.to_vec(), [b"the next one".to_vec()]);
}

/// The other way round: frames after a message, and a message after frames.
#[test]
fn inverse_messages_and_frames_can_be_asked_for_in_turn() {
    let bytes = [
        encode_message(&[b"one", b"two"]),
        encode_message(&[b"three", b"four", b"five"]),
    ]
    .concat();
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    let first = reader.next_message_in_place().unwrap().unwrap();
    assert_eq!(first.as_array(), Some([&b"one"[..], b"two"]));
    let frame = reader.next_frame().unwrap().unwrap();
    assert_eq!(
        (frame.kind, frame.body),
        (FrameKind::MessagePart, &b"three"[..])
    );
    let rest = reader.next_message_in_place().unwrap().unwrap();
    assert_eq!(rest.as_array(), Some([&b"four"[..], b"five"]));
    assert!(reader.next_frame().unwrap().is_none());
}

/// How a program asks for what comes next.
#[derive(Debug, Clone, Copy)]
enum Asked {
    Frame,
    Message,
    MessageInPlace,
}

const WAYS_TO_ASK: [Asked; 3] = [Asked::Frame, Asked::Message, Asked::MessageInPlace];

/// The parts that one call gives, and whether the last one ends a message.
type Given = (Vec<Vec<u8>>, bool);

/// What one call gives; `None` at the end of the stream.
fn ask(reader: &mut FrameReader<InPieces>, asked: Asked) -> Result<Option<Given>, ReadFrameError> {
    Ok(match asked {
        Asked::Frame => reader.next_frame()?.map(|frame| match frame.kind {
            FrameKind::Command => (Vec::new(), false),
            FrameKind::MessagePart => (vec![frame.body.to_vec()], false),
            FrameKind::LastMessagePart => (vec![frame.body.to_vec()], true),
        }),
        Asked::Message => reader.next_message()?.map(|parts| (parts, true)),
        Asked::MessageInPlace => reader
            .next_message_in_place()?
            .map(|message| (message.to_vec(), true)),
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Whatever the pieces, the timeouts, the commands in the middle, and the way each thing is asked for: every part
    /// comes once, in order, and every message ends where it must.
    #[test]
    fn derived_every_way_of_asking_gives_every_part_once(
        messages in prop::collection::vec(
            prop::collection::vec((prop::collection::vec(any::<u8>(), 0..400), any::<bool>()), 1..6),
            1..8,
        ),
        piece_sizes in prop::collection::vec(1_usize..900, 1..6),
        ways in prop::collection::vec(any::<Index>(), 1..12),
    ) {
        let mut bytes = Vec::new();
        for parts in &messages {
            for (place, (body, is_after_a_command)) in parts.iter().enumerate() {
                if *is_after_a_command {
                    write_frame(&mut bytes, FrameKind::Command, b"\x04PING\0\0");
                }
                let is_last = place + 1 == parts.len();
                let kind = if is_last { FrameKind::LastMessagePart } else { FrameKind::MessagePart };
                write_frame(&mut bytes, kind, body);
            }
        }
        let mut reader = FrameReader::new(InPieces::new(bytes, piece_sizes), MAX_PART_BYTES);

        let mut given: Vec<Vec<Vec<u8>>> = vec![Vec::new()];
        for way in ways.iter().cycle() {
            match ask(&mut reader, *way.get(&WAYS_TO_ASK)) {
                Ok(None) => break,
                Ok(Some((parts, is_end))) => {
                    given.last_mut().unwrap().extend(parts);
                    if is_end {
                        given.push(Vec::new());
                    }
                }
                Err(ReadFrameError::Stream(error)) => {
                    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                }
                Err(refused) => panic!("{refused}"),
            }
        }

        assert_eq!(given.pop(), Some(Vec::new()));
        let sent: Vec<Vec<Vec<u8>>> = messages
            .into_iter()
            .map(|parts| parts.into_iter().map(|(body, _command)| body).collect())
            .collect();
        assert_eq!(given, sent);
    }
}
