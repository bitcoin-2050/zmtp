// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The heartbeats of a peer, and their answers: when the peer takes them, when it does not, and when it says nothing else.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use bitcoin2050_timed_stream::TimedTcpStream;
use bitcoin2050_zmtp::{
    FrameKind, FrameReader, Ping, ReadFrameError, ZmtpError, decode_frame, encode_message,
};
use proptest::prelude::*;

/// The body of a `PING` with `time_to_live` in tenths of seconds, big-endian.
fn ping_body(time_to_live: [u8; 2], context: &[u8]) -> Vec<u8> {
    [b"\x04PING".as_slice(), &time_to_live, context].concat()
}

/// 37/ZMTP: the `PONG` echoes the context of the `PING`.
#[test]
fn passing_a_ping_is_answered_by_a_pong_with_its_context() {
    let body = ping_body([0, 25], b"here");

    let ping = Ping::parse(FrameKind::Command, &body).unwrap().unwrap();

    assert_eq!(ping.time_to_live, Some(Duration::from_millis(2_500)));
    assert_eq!(ping.pong(), b"\x04\x09\x04PONGhere");
}

#[test]
fn breaking_a_ping_without_time_to_live_or_with_a_long_context_is_malformed() {
    let short = &ping_body([0, 0], b"")[..6];
    let long = ping_body([0, 0], &[7; 17]);

    assert_eq!(
        Ping::parse(FrameKind::Command, short),
        Err(ZmtpError::MalformedCommand)
    );
    assert_eq!(
        Ping::parse(FrameKind::Command, &long),
        Err(ZmtpError::MalformedCommand)
    );
}

#[test]
fn neutral_another_command_or_a_message_is_no_ping() {
    let ping = ping_body([0, 0], b"");

    assert_eq!(
        Ping::parse(FrameKind::Command, b"\x09SUBSCRIBErawblock"),
        Ok(None)
    );
    assert_eq!(Ping::parse(FrameKind::LastMessagePart, &ping), Ok(None));
    assert_eq!(Ping::parse(FrameKind::MessagePart, &ping), Ok(None));
}

/// Without a time to live, a silent peer is never dead for that.
#[test]
fn derived_a_ping_of_no_time_to_live_sets_none() {
    let body = ping_body([0, 0], &[9; 16]);

    let ping = Ping::parse(FrameKind::Command, &body).unwrap().unwrap();

    assert_eq!(ping.time_to_live, None);
    assert_eq!(ping.pong().len(), 2 + 5 + 16);
}

/// Byte for byte as 37/ZMTP writes it: the name, a time to live of 16 bits, the context.
#[test]
fn passing_a_ping_is_written_as_the_specification_says() {
    let without_limit = Ping::new();
    let for_ten_seconds = Ping::with_time_to_live(Duration::from_secs(10));

    assert_eq!(without_limit.encode(), b"\x04\x07\x04PING\x00\x00");
    assert_eq!(for_ten_seconds.encode(), b"\x04\x07\x04PING\x00\x64");
    assert_eq!(Ping::default(), without_limit);
}

/// What we send is read back by the other side, whatever the time to live, up to the most that 16 bits hold.
#[test]
fn inverse_a_ping_sent_is_the_ping_read() {
    for tenths in [1, 25, 65_535] {
        let sent = Ping::with_time_to_live(Duration::from_millis(100 * tenths));
        let frame = sent.encode();
        let read = Ping::parse(FrameKind::Command, &frame[2..]);
        assert_eq!(read, Ok(Some(sent)));
    }
}

/// Zero tells the peer that a silence is never too long: a time to live, however short, does not say that.
#[test]
fn breaking_a_time_to_live_under_a_tenth_of_a_second_is_not_without_end() {
    for time_to_live in [0, 1, 50, 99, 199].map(Duration::from_millis) {
        let frame = Ping::with_time_to_live(time_to_live).encode();
        let read = Ping::parse(FrameKind::Command, &frame[2..]).unwrap();
        assert_eq!(
            read.unwrap().time_to_live,
            Some(Duration::from_millis(100)),
            "{time_to_live:?}"
        );
    }
}

#[test]
fn breaking_a_time_to_live_too_long_is_cut_to_the_longest() {
    let for_a_day = Ping::with_time_to_live(Duration::from_secs(86_400));

    let read = Ping::parse(FrameKind::Command, &for_a_day.encode()[2..]).unwrap();

    let longest = Duration::from_millis(6_553_500);
    assert_eq!(read.unwrap().time_to_live, Some(longest));
}

/// The answer to a ping is no message: only the bytes received tell that the peer is there.
#[test]
fn derived_an_answer_that_is_no_message_still_counts_as_heard() {
    let pong = Ping::new().pong();
    let mut stream = pong.clone();
    stream.extend(encode_message(&[b"hashblock", b"news"]));
    let mut reader = FrameReader::new(stream.as_slice(), 64);
    assert_eq!(reader.received_bytes(), 0);

    let message = reader.next_message().unwrap();

    assert_eq!(message, Some(vec![b"hashblock".to_vec(), b"news".to_vec()]));
    assert_eq!(reader.received_bytes(), stream.len() as u64);
}

/// A real peer: libzmq answers a ping in the same words, so this one plays it, then freezes.
#[test]
fn breaking_a_peer_that_freezes_is_heard_no_more() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = FrameReader::new(stream, 64);
        let frame = reader.next_frame().unwrap().unwrap();
        let ping = Ping::parse(frame.kind, frame.body).unwrap().unwrap();
        reader.stream_mut().write_all(&ping.pong()).unwrap();
        // The second question is read, and stays without an answer until the other side leaves.
        reader.next_frame().unwrap().unwrap();
        assert!(reader.next_frame().unwrap().is_none());
    });
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut reader = FrameReader::new(stream, 64);

    let one_pong = Ping::new().pong().len() as u64;
    ask(&mut reader);
    // The peer has all the time it needs: a loaded machine makes it slow, not frozen.
    while reader.received_bytes() < one_pong {
        wait_in_vain(&mut reader);
    }
    ask(&mut reader);
    wait_in_vain(&mut reader);
    let heard_in_all = reader.received_bytes();
    drop(reader);
    peer.join().unwrap();

    assert_eq!(heard_in_all, one_pong);
}

fn ask(reader: &mut FrameReader<TcpStream>) {
    let question = Ping::new().encode();
    reader.stream_mut().write_all(&question).unwrap();
}

/// A wait that ends without a message.
fn wait_in_vain(reader: &mut FrameReader<TcpStream>) {
    let outcome = reader.next_message();
    assert!(
        matches!(outcome, Err(ReadFrameError::Stream(_))),
        "{outcome:?}"
    );
}

/// Each system has its own words for a read that waited in vain. Ours are the same everywhere.
#[test]
fn neutral_a_wait_in_vain_is_said_in_the_same_words_on_every_system() {
    for kind in [ErrorKind::WouldBlock, ErrorKind::TimedOut] {
        assert_eq!(
            ReadFrameError::Stream(kind.into()).to_string(),
            "nothing came from the peer in the time given to a read"
        );
    }
}

const MOST_PART_BYTES: usize = 1_024;

/// What a write does: takes these bytes, or fails so.
#[derive(Debug, Clone, Copy)]
enum Taking {
    Bytes(usize),
    Refusal(ErrorKind),
}

/// A connection whose reads give `received`, one piece each, then a timeout or the end, and whose writes do what `takings`
/// says, one after the other, then take all.
#[derive(Debug, Default)]
struct Line {
    received: VecDeque<Vec<u8>>,
    is_left_open: bool,
    takings: VecDeque<Taking>,
    sent: Vec<u8>,
}

impl Read for Line {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.received.pop_front() {
            Some(piece) => piece.as_slice().read(buffer),
            None if self.is_left_open => Err(ErrorKind::WouldBlock.into()),
            None => Ok(0),
        }
    }
}

impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let most_bytes = match self.takings.pop_front() {
            Some(Taking::Refusal(kind)) => return Err(kind.into()),
            Some(Taking::Bytes(count)) => count,
            None => bytes.len(),
        };
        let taken = &bytes[..most_bytes.min(bytes.len())];
        self.sent.extend_from_slice(taken);
        Ok(taken.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The next message, asked for again after each timeout.
fn message_after_timeouts(reader: &mut FrameReader<Line>) -> Option<Vec<Vec<u8>>> {
    loop {
        match reader.next_message_answering_pings() {
            Err(ReadFrameError::Stream(error)) if error.kind() == ErrorKind::WouldBlock => {}
            outcome => return outcome.unwrap(),
        }
    }
}

/// The answer leaves whole, before or after the timeout, or the peer reads nonsense from then on.
#[test]
fn derived_an_answer_that_a_timeout_cut_leaves_whole_with_the_next_call() {
    let answer = Ping::new().pong();
    for taken_bytes in 0..answer.len() {
        for refusal in [ErrorKind::WouldBlock, ErrorKind::TimedOut] {
            let line = Line {
                received: [Ping::new().encode(), encode_message(&[b"news"])].into(),
                takings: [Taking::Bytes(taken_bytes.max(1)), Taking::Refusal(refusal)].into(),
                ..Line::default()
            };
            let mut reader = FrameReader::new(line, MOST_PART_BYTES);

            let message = message_after_timeouts(&mut reader);

            assert_eq!(message, Some(vec![b"news".to_vec()]));
            assert_eq!(message_after_timeouts(&mut reader), None);
            assert_eq!(reader.stream_mut().sent, answer, "after {taken_bytes}");
        }
    }
}

/// The publisher asked whether we are there, said its last news, and left. The news is here: it is given.
#[test]
fn passing_the_last_message_of_a_peer_that_left_after_a_heartbeat_is_given() {
    let together = [Ping::new().encode(), encode_message(&[b"last news"])];
    for received in [together.to_vec(), vec![together.concat()]] {
        let line = Line {
            received: received.into(),
            takings: [Taking::Refusal(ErrorKind::BrokenPipe); 4].into(),
            ..Line::default()
        };
        let mut reader = FrameReader::new(line, MOST_PART_BYTES);

        let message = reader.next_message_answering_pings().unwrap();

        assert_eq!(message, Some(vec![b"last news".to_vec()]));
        assert_eq!(reader.next_message_answering_pings().unwrap(), None);
    }
}

/// A peer that cannot hear us will leave. Whoever waits for its news is told why, once there is none left to give.
#[test]
fn breaking_an_answer_that_cannot_leave_is_told_once_nothing_more_comes() {
    let line = Line {
        received: [Ping::new().encode(), encode_message(&[b"news"])].into(),
        is_left_open: true,
        takings: [Taking::Refusal(ErrorKind::BrokenPipe); 8].into(),
        ..Line::default()
    };
    let mut reader = FrameReader::new(line, MOST_PART_BYTES);
    let message = reader.next_message_answering_pings().unwrap();
    assert_eq!(message, Some(vec![b"news".to_vec()]));

    let refusal = reader.next_message_answering_pings().unwrap_err();

    assert!(
        matches!(&refusal, ReadFrameError::Stream(error) if error.kind() == ErrorKind::BrokenPipe),
        "{refusal:?}"
    );
    let words = refusal.to_string();
    assert!(
        words.starts_with("reading a frame: the answer to a heartbeat could not leave: "),
        "{words}"
    );
}

/// The program puts off the message for as long as it likes: the peer has its answer already.
#[test]
fn passing_an_answer_leaves_before_the_message_that_came_with_the_heartbeat() {
    let line = Line {
        received: [[Ping::new().encode(), encode_message(&[b"news"])].concat()].into(),
        ..Line::default()
    };
    let mut reader = FrameReader::new(line, MOST_PART_BYTES);

    reader.next_message_answering_pings().unwrap().unwrap();

    assert_eq!(reader.stream_mut().sent, Ping::new().pong());
}

/// A timeout before the first byte: nothing left, and the same frames can be sent again. After it, the rest leaves first.
#[test]
fn breaking_frames_that_a_timeout_cut_are_never_followed_by_others_in_their_middle() {
    let (first, second) = (encode_message(&[b"first"]), encode_message(&[b"second"]));
    let refusal = Taking::Refusal(ErrorKind::TimedOut);
    let line = Line {
        takings: [
            refusal,
            Taking::Bytes(3),
            refusal,
            Taking::Bytes(1),
            refusal,
        ]
        .into(),
        ..Line::default()
    };
    let mut reader = FrameReader::new(line, MOST_PART_BYTES);
    let mut send = |frames: &[u8]| reader.send(frames).map_err(|error| error.kind());

    assert_eq!(send(&first), Err(ErrorKind::TimedOut)); // not a byte of it left
    assert_eq!(send(&first), Ok(())); // three bytes left, the rest waits
    assert_eq!(send(&second), Err(ErrorKind::TimedOut)); // the rest was cut again: `second` was not begun
    assert_eq!(send(&second), Ok(()));
    assert_eq!(send(&[]), Ok(()));

    assert_eq!(reader.stream_mut().sent, [first, second].concat());
}

/// `send(&[])` says whether all has left.
#[test]
fn inverse_sending_nothing_tells_whether_something_still_waits() {
    let refusal = Taking::Refusal(ErrorKind::WouldBlock);
    let line = Line {
        takings: [Taking::Bytes(2), refusal, refusal].into(),
        ..Line::default()
    };
    let mut reader = FrameReader::new(line, MOST_PART_BYTES);
    reader.send(&encode_message(&[b"order"])).unwrap();

    let still_waits = reader.send(&[]).map_err(|error| error.kind());

    assert_eq!(still_waits, Err(ErrorKind::WouldBlock));
    reader.send(&[]).unwrap();
    assert_eq!(reader.stream_mut().sent, encode_message(&[b"order"]));
}

/// A real peer that reads nothing for a while: what a timeout cut waits here, and it gets every byte in its order.
#[test]
fn inverse_a_large_frame_that_a_timeout_cut_arrives_whole() {
    /// More than the buffers of both sides hold.
    const LARGE_PART_BYTES: usize = 24 << 20;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (wake_up, sleeping) = channel();
    let peer = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        sleeping.recv().unwrap();
        let mut heard = Vec::new();
        stream.read_to_end(&mut heard).unwrap();
        heard
    });
    let mut stream = TimedTcpStream::new(TcpStream::connect(address).unwrap());
    stream.set_write_timeout(Some(Duration::from_millis(50)));
    let mut reader = FrameReader::new(stream, MOST_PART_BYTES);
    let large = encode_message(&[&vec![7; LARGE_PART_BYTES]]);
    let small = encode_message(&[b"small"]);

    reader.send(&large).unwrap();
    let refusal = reader.send(&small).unwrap_err();
    assert!(matches!(refusal.kind(), ErrorKind::TimedOut), "{refusal}");
    wake_up.send(()).unwrap();
    while reader.send(&small).is_err() {}
    while reader.send(&[]).is_err() {}
    drop(reader);

    let heard = peer.join().unwrap();
    assert!(heard == [large, small].concat(), "{} bytes", heard.len());
}

/// A connection that is lost is no timeout, wherever it is lost.
#[test]
fn breaking_frames_that_cannot_leave_are_an_error() {
    for taken_bytes in [1, 4] {
        let line = Line {
            takings: [
                Taking::Bytes(taken_bytes),
                Taking::Refusal(ErrorKind::BrokenPipe),
            ]
            .into(),
            ..Line::default()
        };
        let mut reader = FrameReader::new(line, MOST_PART_BYTES);

        let refusal = reader.send(&encode_message(&[b"order"])).unwrap_err();

        assert_eq!(refusal.kind(), ErrorKind::BrokenPipe);
    }
}

fn any_taking() -> impl Strategy<Value = Taking> {
    prop_oneof![
        (1_usize..12).prop_map(Taking::Bytes),
        Just(Taking::Refusal(ErrorKind::WouldBlock)),
        Just(Taking::Refusal(ErrorKind::TimedOut)),
        Just(Taking::Refusal(ErrorKind::Interrupted)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Whatever the stream takes at once, and whenever it asks for time: the peer reads whole frames, those that `send`
    /// accepted and an answer to each heartbeat, in order; and each of its messages is given.
    #[test]
    fn derived_the_peer_reads_whole_frames_wherever_the_timeouts_fall(
        said in prop::collection::vec(any::<bool>(), 1..20),
        takings in prop::collection::vec(any_taking(), 0..60),
    ) {
        let mut received = VecDeque::new();
        for (number, is_heartbeat) in (0_u8..).zip(&said) {
            received.push_back(if *is_heartbeat {
                let body = ping_body([0, 0], &[number]);
                [&[4, u8::try_from(body.len()).unwrap()], body.as_slice()].concat()
            } else {
                encode_message(&[&[number]])
            });
        }
        let line = Line { received, takings: takings.into(), ..Line::default() };
        let mut reader = FrameReader::new(line, MOST_PART_BYTES);

        let mut given = Vec::new();
        let mut accepted = Vec::new();
        while let Some(message) = message_after_timeouts(&mut reader) {
            if reader.send(&encode_message(&[b"seen", &message[0]])).is_ok() {
                accepted.push(message[0][0]);
            }
            given.push(message[0][0]);
        }
        while reader.send(&[]).is_err() {}

        let numbers_of = |wanted: bool| {
            let numbers = (0_u8..).zip(&said).filter(move |(_, is_heartbeat)| **is_heartbeat == wanted);
            numbers.map(|(number, _)| number).collect::<Vec<u8>>()
        };
        prop_assert_eq!(given, numbers_of(false));
        let (mut heard, mut answered) = (Vec::new(), Vec::new());
        let sent = std::mem::take(&mut reader.stream_mut().sent);
        let mut left = sent.as_slice();
        while let Some(frame) = decode_frame(left, MOST_PART_BYTES).unwrap() {
            match (frame.kind, frame.body) {
                (FrameKind::MessagePart, b"seen") => {}
                (FrameKind::LastMessagePart, [number]) => heard.push(*number),
                (FrameKind::Command, [4, b'P', b'O', b'N', b'G', number]) => answered.push(*number),
                nonsense => prop_assert!(false, "{:?}", nonsense),
            }
            left = &left[frame.encoded_bytes..];
        }
        prop_assert_eq!(left, b"");
        prop_assert_eq!(heard, accepted);
        prop_assert_eq!(answered, numbers_of(true));
    }
}

/// A publisher that says that it is there more often than a read waits, and has no news.
#[test]
fn breaking_heartbeats_do_not_hold_a_call_past_its_longest_wait() {
    const LONGEST_WAIT: Duration = Duration::from_millis(300);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let publisher = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        while stream.write_all(&Ping::new().encode()).is_ok() {
            thread::sleep(LONGEST_WAIT / 10);
        }
    });
    let stream = TcpStream::connect(address).unwrap();
    // Far more than a heartbeat takes to come, were the machine busy: the stream itself never says that the time is over.
    stream.set_read_timeout(Some(10 * LONGEST_WAIT)).unwrap();
    let mut reader = FrameReader::new(stream, MOST_PART_BYTES);
    reader.set_longest_wait(Some(LONGEST_WAIT));

    for _ in 0..2 {
        let started = Instant::now();
        let outcome = reader.next_message_answering_pings();
        let waited = started.elapsed();
        assert!(
            matches!(&outcome, Err(ReadFrameError::Stream(error)) if error.kind() == ErrorKind::TimedOut),
            "{outcome:?}"
        );
        assert!(waited >= LONGEST_WAIT, "{waited:?}");
        assert!(waited < 10 * LONGEST_WAIT, "{waited:?}");
    }
    assert!(reader.received_bytes() > 0);
    drop(reader);
    publisher.join().unwrap();
}

/// Gives one byte after a rest, each time.
struct Trickle<'bytes> {
    left: &'bytes [u8],
    rest: Duration,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        thread::sleep(self.rest);
        self.left.read(&mut buffer[..1])
    }
}

/// A frame that comes one byte at a time ends no read by a timeout. The calls end all the same, frame by frame too, and
/// nothing of it is lost.
#[test]
fn neutral_a_call_that_ends_with_its_longest_wait_loses_nothing() {
    let bytes = encode_message(&[b"slow", b"news"]);
    let trickle = Trickle {
        left: &bytes,
        rest: Duration::from_millis(5),
    };
    let mut reader = FrameReader::new(trickle, MOST_PART_BYTES);
    reader.set_longest_wait(Some(Duration::from_millis(12)));
    let mut ended_calls = 0;

    let mut parts = Vec::new();
    while parts.len() < 2 {
        match reader.next_frame() {
            Ok(frame) => parts.push(frame.unwrap().body.to_vec()),
            Err(ReadFrameError::Stream(error)) => {
                assert_eq!(error.kind(), ErrorKind::TimedOut);
                ended_calls += 1;
            }
            Err(refused @ ReadFrameError::Refused(_)) => panic!("{refused}"),
        }
    }

    assert_eq!(parts, [b"slow", b"news"]);
    assert!(ended_calls >= 2, "{ended_calls}");
}

/// However short the wait is, a call takes what has come: asked again and again, it gets to the end.
#[test]
fn passing_a_longest_wait_of_nothing_still_reads_what_is_there() {
    let line = Line {
        received: encode_message(&[b"slow", b"news"])
            .chunks(1)
            .map(<[u8]>::to_vec)
            .collect(),
        ..Line::default()
    };
    let mut reader = FrameReader::new(line, MOST_PART_BYTES);
    reader.set_longest_wait(Some(Duration::ZERO));

    let mut calls = 1;
    let message = loop {
        match reader.next_message() {
            Ok(message) => break message.unwrap(),
            Err(_) => calls += 1,
        }
        assert!(calls < 100, "it no longer goes on");
    };

    assert_eq!(message, [b"slow", b"news"]);
}
