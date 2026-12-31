// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Frames, written and read, from bytes in memory and from a stream.

use std::error::Error;
use std::io::{self, Read};

use bitcoin2050_zmtp::{
    DecodedFrame, FrameKind, FrameReader, ReadFrameError, ZmtpError, decode_frame, encode_message,
    write_frame,
};
use proptest::prelude::{ProptestConfig, any, prop, proptest};

const EVERY_KIND: [FrameKind; 3] = [
    FrameKind::MessagePart,
    FrameKind::LastMessagePart,
    FrameKind::Command,
];

/// Far above every body of these tests.
const NO_LIMIT: usize = usize::MAX;

fn frame_bytes(kind: FrameKind, body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, kind, body);
    bytes
}

/// The refusal of the only frame of `bytes`, read as a stream.
fn stream_error(bytes: &[u8], max_body_bytes: usize) -> ReadFrameError {
    FrameReader::new(bytes, max_body_bytes)
        .next_frame()
        .unwrap_err()
}

/// A stream that gives one byte at a time.
struct ByteByByte<'bytes>(&'bytes [u8]);

impl Read for ByteByByte<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let one_byte = buffer.len().min(1);
        self.0.read(&mut buffer[..one_byte])
    }
}

/// A stream that times out before each byte it gives.
struct TimesOutEveryOtherRead<'bytes> {
    bytes: ByteByByte<'bytes>,
    is_byte_due: bool,
}

impl<'bytes> TimesOutEveryOtherRead<'bytes> {
    fn new(bytes: &'bytes [u8]) -> TimesOutEveryOtherRead<'bytes> {
        TimesOutEveryOtherRead {
            bytes: ByteByByte(bytes),
            is_byte_due: false,
        }
    }
}

impl Read for TimesOutEveryOtherRead<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.is_byte_due = !self.is_byte_due;
        if self.is_byte_due {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.bytes.read(buffer)
    }
}

#[test]
fn passing_each_kind_has_the_flags_of_the_specification() {
    assert_eq!(
        frame_bytes(FrameKind::LastMessagePart, b"ab"),
        b"\x00\x02ab"
    );
    assert_eq!(frame_bytes(FrameKind::MessagePart, b"ab"), b"\x01\x02ab");
    assert_eq!(frame_bytes(FrameKind::Command, b"ab"), b"\x04\x02ab");
}

#[test]
fn passing_every_part_of_a_message_but_the_last_says_that_more_follow() {
    let message = encode_message(&[b"topic", b"", b"body"]);

    assert_eq!(message, b"\x01\x05topic\x01\x00\x00\x04body");
}

#[test]
fn breaking_an_unknown_flag_is_refused_with_the_flags() {
    for unknown_bit in 3..8 {
        let flags = 1 << unknown_bit;
        let bytes = [flags, 0];

        assert_eq!(
            decode_frame(&bytes, NO_LIMIT),
            Err(ZmtpError::UnknownFlags { flags })
        );
        let refusal = stream_error(&bytes, NO_LIMIT);
        assert!(
            matches!(refusal, ReadFrameError::Refused(ZmtpError::UnknownFlags { flags: found }) if found == flags),
            "{refusal}"
        );
    }
}

/// The refusal comes from the header alone: the body is neither waited for nor read.
#[test]
fn breaking_a_size_above_the_limit_is_refused_before_the_body() {
    let mut header = vec![0x02];
    header.extend_from_slice(&u64::MAX.to_be_bytes());
    let refusal = ZmtpError::FrameTooLarge {
        size_bytes: u64::MAX,
        max_body_bytes: 100,
    };

    assert_eq!(decode_frame(&header, 100), Err(refusal.clone()));
    let stream_refusal = stream_error(&header, 100);
    assert!(
        matches!(stream_refusal, ReadFrameError::Refused(error) if error == refusal),
        "a size of 2^64 - 1 is refused"
    );
}

#[test]
fn breaking_the_limit_is_the_largest_body_accepted() {
    let bytes = frame_bytes(FrameKind::LastMessagePart, &[7; 300]);

    assert!(decode_frame(&bytes, 300).is_ok_and(|frame| frame.is_some()));
    assert_eq!(
        decode_frame(&bytes, 299),
        Err(ZmtpError::FrameTooLarge {
            size_bytes: 300,
            max_body_bytes: 299
        })
    );
}

/// A stream that ends inside a frame, wherever it ends, is an end that was not expected.
#[test]
fn breaking_a_stream_cut_inside_a_frame_ends_in_error() {
    let bytes = frame_bytes(FrameKind::Command, &[7; 300]);
    for cut_bytes in 1..bytes.len() {
        let error = stream_error(&bytes[..cut_bytes], NO_LIMIT);
        assert!(
            matches!(&error, ReadFrameError::Stream(cause) if cause.kind() == io::ErrorKind::UnexpectedEof),
            "cut after {cut_bytes} bytes: {error}"
        );
    }
}

/// Bytes still to come are no error: the same bytes decode once they are all there.
#[test]
fn neutral_a_frame_not_yet_whole_is_waited_for() {
    let bytes = frame_bytes(FrameKind::MessagePart, &[7; 300]);
    for cut_bytes in 0..bytes.len() {
        assert_eq!(decode_frame(&bytes[..cut_bytes], NO_LIMIT), Ok(None));
    }
}

/// What follows a frame is left where it is.
#[test]
fn neutral_the_bytes_after_a_frame_are_left_alone() {
    let mut bytes = frame_bytes(FrameKind::Command, b"first");
    let first_frame_bytes = bytes.len();
    bytes.extend_from_slice(b"what follows");

    let decoded = decode_frame(&bytes, NO_LIMIT).unwrap().unwrap();

    assert_eq!(decoded.encoded_bytes, first_frame_bytes);
}

/// A stream may end between two frames: it is no error, however often it is asked.
#[test]
fn neutral_a_stream_that_ends_after_a_frame_has_no_next_frame() {
    let bytes = frame_bytes(FrameKind::Command, b"last");
    let mut reader = FrameReader::new(bytes.as_slice(), NO_LIMIT);

    assert!(reader.next_frame().unwrap().is_some());
    assert_eq!(reader.next_frame().unwrap(), None);
    assert_eq!(reader.next_frame().unwrap(), None);
}

/// A timeout in the middle of a frame loses nothing: the frame is given once it is whole.
#[test]
fn neutral_a_read_that_times_out_is_taken_up_where_it_stopped() {
    let bytes = frame_bytes(FrameKind::MessagePart, &[7; 300]);
    let mut reader = FrameReader::new(TimesOutEveryOtherRead::new(&bytes), NO_LIMIT);

    let mut timeout_count = 0;
    let body = loop {
        match reader.next_frame() {
            Ok(frame) => break frame.unwrap().body.to_vec(),
            Err(ReadFrameError::Stream(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                timeout_count += 1;
            }
            Err(refusal @ ReadFrameError::Refused(_)) => panic!("{refusal}"),
        }
    };

    assert_eq!(body, [7; 300]);
    assert_eq!(timeout_count, bytes.len());
}

/// A signal may interrupt a read: nothing is wrong with the stream, and it is read again.
#[test]
fn neutral_a_read_interrupted_by_a_signal_is_tried_again() {
    struct InterruptedOnce<'bytes>(Option<io::Error>, &'bytes [u8]);
    impl Read for InterruptedOnce<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.0.take() {
                Some(interruption) => Err(interruption),
                None => self.1.read(buffer),
            }
        }
    }
    let bytes = frame_bytes(FrameKind::LastMessagePart, b"rain");
    let interruption = io::Error::from(io::ErrorKind::Interrupted);
    let mut reader = FrameReader::new(InterruptedOnce(Some(interruption), &bytes), NO_LIMIT);

    let frame = reader.next_frame().unwrap().unwrap();

    assert_eq!(frame.body, b"rain");
}

/// The specification leaves the "more" bit of a command at zero; it is not looked at.
#[test]
fn neutral_a_command_with_the_more_bit_is_still_a_command() {
    let decoded = decode_frame(b"\x05\x01a", NO_LIMIT).unwrap().unwrap();

    assert_eq!(decoded.kind, FrameKind::Command);
}

/// A size of eight bytes is read even when one byte would do.
#[test]
fn neutral_a_small_body_in_the_long_form_is_read() {
    let decoded = decode_frame(b"\x02\0\0\0\0\0\0\0\x02ab", NO_LIMIT).unwrap();

    assert_eq!(
        decoded,
        Some(DecodedFrame {
            kind: FrameKind::LastMessagePart,
            body: b"ab",
            encoded_bytes: 11
        })
    );
}

#[test]
fn derived_the_size_takes_eight_bytes_past_255() {
    let short = frame_bytes(FrameKind::LastMessagePart, &[7; 255]);
    let long = frame_bytes(FrameKind::LastMessagePart, &[7; 256]);

    assert_eq!(short[..2], [0x00, 255]);
    assert_eq!(long[..9], [0x02, 0, 0, 0, 0, 0, 0, 1, 0]);
}

/// Nine bytes at most around each part: asked for once, whatever the parts.
#[test]
fn derived_a_message_is_written_in_one_allocation_of_its_size() {
    let parts: [&[u8]; 3] = [&[7; 300], &[7; 20], &[7; 1_000]];
    let body_bytes = 1_320;

    let message = encode_message(&parts);

    let room_bytes = message.capacity() - body_bytes;
    assert!(room_bytes <= 9 * parts.len(), "{room_bytes} bytes of room");
}

#[test]
fn derived_a_failed_read_says_why_and_gives_its_cause() {
    let refused = stream_error(b"\x00\x02ab", 1);
    let cut_short = stream_error(b"\x00\x02a", NO_LIMIT);

    let refusal = ZmtpError::FrameTooLarge {
        size_bytes: 2,
        max_body_bytes: 1,
    };
    assert_eq!(refused.to_string(), format!("frame refused: {refusal}"));
    assert_eq!(refused.source().unwrap().to_string(), refusal.to_string());
    let end_of_stream = io::Error::from(io::ErrorKind::UnexpectedEof);
    assert_eq!(
        cut_short.to_string(),
        "the peer closed the connection before the end of what it was saying"
    );
    assert_eq!(
        cut_short.source().unwrap().to_string(),
        end_of_stream.to_string()
    );
}

#[test]
fn derived_a_message_without_parts_is_no_frame() {
    assert_eq!(encode_message(&[]), b"");
}

/// No computer has the memory for this body of 2^62 bytes: taken at once, it would end the process.
#[test]
fn breaking_a_size_that_no_memory_holds_does_not_end_the_process() {
    let mut bytes = vec![0x02];
    bytes.extend_from_slice(&(1_u64 << 62).to_be_bytes());
    bytes.extend_from_slice(b"only this");

    let error = stream_error(&bytes, NO_LIMIT);

    assert!(
        matches!(&error, ReadFrameError::Stream(cause) if cause.kind() == io::ErrorKind::UnexpectedEof),
        "{error}"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// What is written reads back, in memory and from a stream that trickles.
    #[test]
    fn inverse_a_frame_written_reads_back(
        kind in prop::sample::select(EVERY_KIND.as_slice()),
        body in prop::collection::vec(any::<u8>(), 0..600),
    ) {
        let bytes = frame_bytes(kind, &body);

        let decoded = decode_frame(&bytes, NO_LIMIT).unwrap().unwrap();
        let expected = DecodedFrame { kind, body: &body, encoded_bytes: bytes.len() };
        assert_eq!(decoded, expected);

        let mut reader = FrameReader::new(ByteByByte(&bytes), NO_LIMIT);
        assert_eq!(reader.next_frame().unwrap(), Some(expected));
    }

    /// The parts of a message come back in order, and only the last says it is the last.
    #[test]
    fn inverse_a_message_written_reads_back_part_by_part(
        parts in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..40_000), 1..6),
    ) {
        let borrowed_parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let bytes = encode_message(&borrowed_parts);

        let mut reader = FrameReader::new(bytes.as_slice(), NO_LIMIT);
        for (index, part) in parts.iter().enumerate() {
            let is_last = index + 1 == parts.len();
            let expected_kind =
                if is_last { FrameKind::LastMessagePart } else { FrameKind::MessagePart };
            let frame = reader.next_frame().unwrap().unwrap();
            assert_eq!(frame.body, part);
            assert_eq!(frame.kind, expected_kind);
        }
        assert_eq!(reader.next_frame().unwrap(), None);
    }

    /// On any bytes, both readers give the same frame or the same refusal.
    #[test]
    fn derived_both_readers_agree_on_any_bytes(
        flags in 0_u8..10,
        rest in prop::collection::vec(any::<u8>(), 0..40),
        max_body_bytes in 0_usize..300,
    ) {
        let bytes = [&[flags], rest.as_slice()].concat();

        let decoded = decode_frame(&bytes, max_body_bytes);
        match FrameReader::new(bytes.as_slice(), max_body_bytes).next_frame() {
            Ok(frame) => assert_eq!(decoded, Ok(frame)),
            Err(ReadFrameError::Refused(refusal)) => assert_eq!(decoded, Err(refusal)),
            Err(ReadFrameError::Stream(_)) => assert_eq!(decoded, Ok(None)),
        }
    }
}
