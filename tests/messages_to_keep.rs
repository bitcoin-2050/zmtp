// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Messages kept while the reader goes on, each in one piece of memory.

#![allow(
    clippy::unwrap_used,
    reason = "a failure is the test failure, with its location"
)]

use std::io;

use bitcoin2050_zmtp::{
    FrameKind, FrameReader, MOST_MESSAGE_PARTS, OwnedMessage, ReadFrameError, ZmtpError,
    encode_message, write_frame,
};
use proptest::prelude::{ProptestConfig, any, prop, proptest};

use support::in_pieces::InPieces;

mod support;

const MAX_PART_BYTES: usize = 1 << 20;

/// More than the size from which a message leaves with the buffer.
const LARGE_PART_BYTES: usize = 200_000;

fn keep_all(reader: &mut FrameReader<&[u8]>) -> Vec<OwnedMessage> {
    std::iter::from_fn(|| reader.next_message_to_keep().unwrap()).collect()
}

fn parts_of(message: &OwnedMessage) -> Vec<Vec<u8>> {
    message.parts().map(<[u8]>::to_vec).collect()
}

/// One part, the three of a node, more than a kept message places in itself, and the most there can be.
#[test]
fn passing_messages_of_any_shape_are_kept_while_others_come() {
    let sent: Vec<Vec<Vec<u8>>> = [1, 3, 4, 5, MOST_MESSAGE_PARTS]
        .iter()
        .map(|&part_count| (0..part_count).map(|place| vec![7; place]).collect())
        .collect();
    let bytes: Vec<u8> = sent
        .iter()
        .flat_map(|parts| encode_message(&parts.iter().map(Vec::as_slice).collect::<Vec<_>>()))
        .collect();

    let kept = keep_all(&mut FrameReader::new(bytes.as_slice(), MAX_PART_BYTES));

    assert_eq!(kept.iter().map(parts_of).collect::<Vec<_>>(), sent);
    for (message, parts) in kept.iter().zip(&sent) {
        assert_eq!(message.part_count(), parts.len());
        assert_eq!(
            message.part(parts.len() - 1),
            parts.last().map(Vec::as_slice)
        );
        assert_eq!(message.part(parts.len()), None);
    }
    let [topic, body, counter] = kept.get(1).unwrap().as_array().unwrap();
    assert_eq!((topic, body, counter), (&b""[..], &[7][..], &[7, 7][..]));
}

/// A large message leaves with the buffer: what was received after it must stay with the reader.
#[test]
fn passing_what_follows_a_large_message_is_not_lost() {
    let large = vec![0xab; LARGE_PART_BYTES];
    let messages: [&[&[u8]]; 5] = [
        &[b"small"],
        &[b"rawblock", &large, &[1, 0, 0, 0]],
        &[b"after"],
        &[&large],
        &[b"rawblock", &large, &[2, 0, 0, 0]],
    ];
    let bytes: Vec<u8> = messages
        .iter()
        .flat_map(|parts| encode_message(parts))
        .collect();

    let kept = keep_all(&mut FrameReader::new(bytes.as_slice(), MAX_PART_BYTES));

    assert_eq!(kept.len(), messages.len());
    for (message, parts) in kept.iter().zip(messages) {
        assert!(message.parts().eq(parts.iter().copied()));
    }
}

#[test]
fn breaking_a_message_that_is_not_whole_is_not_kept() {
    let mut bytes = encode_message(&[b"rawblock", &vec![1; LARGE_PART_BYTES], b"end"]);
    bytes.pop();
    let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
    let refusal = reader.next_message_to_keep().unwrap_err();
    assert!(
        matches!(&refusal, ReadFrameError::Stream(error) if error.kind() == io::ErrorKind::UnexpectedEof),
        "{refusal}"
    );

    let too_many = encode_message(&vec![&b""[..]; MOST_MESSAGE_PARTS + 1]);
    let too_long = FrameReader::new(too_many.as_slice(), MAX_PART_BYTES).next_message_to_keep();
    assert!(matches!(
        too_long,
        Err(ReadFrameError::Refused(ZmtpError::TooManyParts))
    ));
}

/// The parts already read by `next_frame` are not given again.
#[test]
fn inverse_the_rest_of_a_message_begun_by_frames_can_be_kept() {
    for body in [vec![5; 10], vec![5; LARGE_PART_BYTES]] {
        let bytes = encode_message(&[b"topic", &body, b"end"]);
        let mut reader = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
        assert_eq!(reader.next_frame().unwrap().unwrap().body, b"topic");
        let rest = reader.next_message_to_keep().unwrap().unwrap();
        assert!(rest.parts().eq([body.as_slice(), b"end"]));
        assert_eq!(reader.next_message_to_keep().unwrap(), None);
    }
}

/// A wait that ends in the middle of a message leaves its first parts to `next_frame`: they are not given twice.
#[test]
fn inverse_the_parts_given_by_frames_after_a_wait_are_not_kept_again() {
    let large = vec![5; LARGE_PART_BYTES];
    let bytes = encode_message(&[b"topic", &large, &large]);
    let mut reader = FrameReader::new(InPieces::new(bytes, vec![30_000]), MAX_PART_BYTES);
    let first_two_parts = u64::try_from(LARGE_PART_BYTES + 30_000).unwrap();
    while reader.received_bytes() < first_two_parts {
        let waited = reader.next_message_to_keep();
        assert!(
            matches!(waited, Err(ReadFrameError::Stream(_))),
            "{waited:?}"
        );
    }
    assert_eq!(reader.next_frame().unwrap().unwrap().body, b"topic");
    let rest = loop {
        if let Ok(message) = reader.next_message_to_keep() {
            break message.unwrap();
        }
    };
    assert!(rest.parts().eq([large.as_slice(), &large]));
}

#[test]
fn neutral_a_heartbeat_inside_a_message_is_answered_and_not_kept() {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, FrameKind::MessagePart, b"topic");
    write_frame(&mut bytes, FrameKind::Command, b"\x04PING\0\0");
    write_frame(&mut bytes, FrameKind::LastMessagePart, b"body");
    let mut reader = FrameReader::new(InPieces::new(bytes, vec![1_000]), MAX_PART_BYTES);
    let message = loop {
        match reader.next_message_to_keep_answering_pings() {
            Err(ReadFrameError::Stream(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            }
            outcome => break outcome.unwrap().unwrap(),
        }
    };
    assert_eq!(message.as_array(), Some([&b"topic"[..], b"body"]));
    assert_eq!(reader.stream_mut().sent, b"\x04\x05\x04PONG");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]

    /// Whatever the sizes and the pieces, a message to keep has the parts of the same message in place.
    #[test]
    fn derived_a_kept_message_has_the_parts_of_the_same_one_in_place(
        sizes in prop::collection::vec(
            prop::collection::vec((0_usize..3, any::<u16>(), any::<bool>()), 1..6),
            1..6,
        ),
        piece_sizes in prop::collection::vec(1_usize..90_000, 1..6),
    ) {
        let mut bytes = Vec::new();
        for parts in &sizes {
            for (place, &(scale, size, is_after_a_command)) in parts.iter().enumerate() {
                if is_after_a_command {
                    write_frame(&mut bytes, FrameKind::Command, b"\x04PING\0\0");
                }
                let is_last = place + 1 == parts.len();
                let kind = if is_last { FrameKind::LastMessagePart } else { FrameKind::MessagePart };
                let body: Vec<u8> = (0..usize::from(size) >> (8 * scale)).map(|byte| byte.to_le_bytes()[0]).collect();
                write_frame(&mut bytes, kind, &body.repeat(3 - scale));
            }
        }
        let mut in_place = FrameReader::new(bytes.as_slice(), MAX_PART_BYTES);
        let mut to_keep = FrameReader::new(InPieces::new(bytes.clone(), piece_sizes), MAX_PART_BYTES);
        let mut kept = Vec::new();
        loop {
            match to_keep.next_message_to_keep() {
                Ok(Some(message)) => kept.push(message),
                Ok(None) => break,
                Err(ReadFrameError::Stream(error)) => {
                    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                }
                Err(refused) => panic!("{refused}"),
            }
        }
        assert_eq!(kept.len(), sizes.len());
        assert_eq!(to_keep.received_bytes(), u64::try_from(bytes.len()).unwrap());
        for message in &kept {
            let expected = in_place.next_message_in_place().unwrap().unwrap();
            assert!(message.parts().eq(expected.parts()));
            assert_eq!(message, &expected.to_owned_message());
        }
    }
}
