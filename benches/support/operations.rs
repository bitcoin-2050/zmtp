// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The operation `benches/comparison.rs` times, written once for this crate and once for
//! `zeromq`: read a peer's greeting then all its messages from a stream in memory, and hand
//! every part to the caller. `tests/measured_operations.rs` checks that both hand the same.

use std::io::Read;

use bitcoin2050_zmtp::{FrameReader, GREETING_BYTES, encode_message, greeting, parse_greeting};
use futures::StreamExt;
use futures::executor::block_on;
use futures::io::Cursor;
use zeromq::__bench::{Message, zmq_framed_read};

/// Above every body measured.
const MAX_BODY_BYTES: usize = 1 << 24;

/// What a publisher sends: its greeting, then `message_count` messages of three parts, as the
/// notifications of a Bitcoin node: a topic, a body of `body_bytes`, a sequence number.
pub(crate) fn publisher_stream(message_count: usize, body_bytes: usize) -> Vec<u8> {
    let message = encode_message(&[b"hashblock", &vec![0xab; body_bytes], &[7, 0, 0, 0]]);
    let mut stream = greeting().to_vec();
    for _ in 0..message_count {
        stream.extend_from_slice(&message);
    }
    stream
}

pub(crate) fn read_with_ours(mut stream: &'static [u8], mut take_part: impl FnMut(&[u8])) {
    let mut peer_greeting = [0; GREETING_BYTES];
    stream.read_exact(&mut peer_greeting).unwrap();
    parse_greeting(&peer_greeting).unwrap();

    let mut reader = FrameReader::new(stream, MAX_BODY_BYTES);
    while let Some(message) = reader.next_message_in_place().unwrap() {
        message.parts().for_each(&mut take_part);
    }
}

/// The same with messages that the caller keeps.
pub(crate) fn read_with_ours_to_keep(mut stream: &'static [u8], mut take_part: impl FnMut(&[u8])) {
    let mut peer_greeting = [0; GREETING_BYTES];
    stream.read_exact(&mut peer_greeting).unwrap();
    parse_greeting(&peer_greeting).unwrap();

    let mut reader = FrameReader::new(stream, MAX_BODY_BYTES);
    while let Some(message) = reader.next_message_to_keep().unwrap() {
        message.parts().for_each(&mut take_part);
    }
}

pub(crate) fn read_with_zeromq(stream: &'static [u8], mut take_part: impl FnMut(&[u8])) {
    let mut reader = zmq_framed_read(Cursor::new(stream));
    block_on(async {
        while let Some(item) = reader.next().await {
            if let Message::Message(message) = item.unwrap() {
                message.iter().for_each(|part| take_part(part));
            }
        }
    });
}
