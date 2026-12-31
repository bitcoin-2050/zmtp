// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! What we say to a peer and that has not left yet. The peer reads one stream: after half of a frame, it takes whatever
//! follows for the other half.

use std::io;

use crate::Ping;

/// Writes to the stream of a reader, and says how many bytes it took.
pub(crate) type WriteTo<Stream> = fn(&mut Stream, &[u8]) -> io::Result<usize>;

/// The bytes of answers from which no other is added: a peer that asks without end, and reads nothing, has enough of these.
const ENOUGH_ANSWER_BYTES: usize = 4 * 1024;

/// The frames go before the answers: one that was cut is the first thing that the peer must read.
#[derive(Debug, Default)]
pub(crate) struct Unsent {
    /// The end of what the program sent, when the stream took its start alone.
    frames: Vec<u8>,
    /// The answers to the heartbeats of the peer, in their order.
    answers: Vec<u8>,
}

impl Unsent {
    pub(crate) fn add_answer(&mut self, ping: &Ping) {
        if self.answers.len() < ENOUGH_ANSWER_BYTES {
            self.answers.extend_from_slice(&ping.pong());
        }
    }

    /// Writes all that waits. What the stream refuses stays for the next time.
    pub(crate) fn send<Stream>(
        &mut self,
        stream: &mut Stream,
        write: WriteTo<Stream>,
    ) -> io::Result<()> {
        for waiting in [&mut self.frames, &mut self.answers] {
            let mut taken_bytes = 0;
            let outcome = write_all_of(waiting, stream, write, &mut taken_bytes);
            waiting.drain(..taken_bytes);
            outcome?;
        }
        Ok(())
    }

    /// Writes `frames` after all that waits. Once their start has left, a timeout is no error: the rest waits here.
    pub(crate) fn send_frames<Stream>(
        &mut self,
        frames: &[u8],
        stream: &mut Stream,
        write: WriteTo<Stream>,
    ) -> io::Result<()> {
        self.send(stream, write)?;
        let mut taken_bytes = 0;
        match write_all_of(frames, stream, write, &mut taken_bytes) {
            Err(error) if taken_bytes > 0 && is_timeout(&error) => {
                let rest = frames.get(taken_bytes..).unwrap_or_default();
                self.frames.extend_from_slice(rest);
                Ok(())
            }
            outcome => outcome,
        }
    }
}

/// `taken_bytes` says how many of `bytes` the stream took, in case of an error too.
fn write_all_of<Stream>(
    bytes: &[u8],
    stream: &mut Stream,
    write: WriteTo<Stream>,
    taken_bytes: &mut usize,
) -> io::Result<()> {
    while let Some(left @ [_, ..]) = bytes.get(*taken_bytes..) {
        match write(stream, left) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => *taken_bytes += count.min(left.len()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Whether the stream only asks for more time. Each system has its word for it.
pub(crate) fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a failure is the test failure, with its location"
)]
mod tests {
    use std::io::{self, Write};

    use super::{ENOUGH_ANSWER_BYTES, Unsent};
    use crate::{FrameKind, Ping, decode_frame};

    fn take_nothing(_stream: &mut Vec<u8>, _bytes: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::TimedOut.into())
    }

    /// Whatever it asks, a peer that reads nothing makes us keep a few kilobytes, and whole answers.
    #[test]
    fn breaking_answers_that_nobody_reads_do_not_pile_up() {
        let ping = Ping::parse(FrameKind::Command, b"\x04PING\0\0sixteen letters.").unwrap();
        let ping = ping.unwrap();
        let mut unsent = Unsent::default();
        let mut stream = Vec::new();
        for _ in 0..100_000 {
            unsent.add_answer(&ping);
        }
        let refusal = unsent.send(&mut stream, take_nothing).unwrap_err();
        assert_eq!(refusal.kind(), io::ErrorKind::TimedOut);
        assert!(unsent.answers.len() < ENOUGH_ANSWER_BYTES + ping.pong().len());

        unsent.send(&mut stream, Vec::write).unwrap();

        let mut left = stream.as_slice();
        while let Some(answer) = decode_frame(left, 64).unwrap() {
            assert_eq!(answer.body, b"\x04PONGsixteen letters.");
            left = left.get(answer.encoded_bytes..).unwrap();
        }
        assert_eq!(left, b"");
    }

    /// A stream that takes nothing, and gives no reason, would be asked for ever.
    #[test]
    fn breaking_a_stream_that_takes_no_byte_is_an_error() {
        let refusal = Unsent::default()
            .send_frames(b"\0\x01a", &mut (), |(), _bytes| Ok(0))
            .unwrap_err();

        assert_eq!(refusal.kind(), io::ErrorKind::WriteZero);
    }

    /// Nothing to say: the stream is left alone.
    #[test]
    fn neutral_when_nothing_waits_the_stream_is_not_written_to() {
        let outcome = Unsent::default().send(&mut Vec::new(), take_nothing);

        assert!(outcome.is_ok());
    }
}
