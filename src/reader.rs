// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Frames read one after the other from a stream.

use std::io::{self, Read, Write};
use std::mem;
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::frame::{FrameHeader, FrameKind, LONG_HEADER_BYTES, frame_header};
use crate::unsent::{Unsent, WriteTo, is_timeout};
use crate::{DecodedFrame, Message, OwnedMessage, Ping, ReadFrameError, ZmtpError};

/// The size of the buffer at first, enough for many small frames in one read; and the room
/// kept after a large frame, so that the next one, whose start is read with its end, is not
/// moved to the front of the buffer almost whole.
const BUFFER_STEP_BYTES: usize = 16 * 1024;
/// How many times larger the buffer may become at once.
const BUFFER_GROWTH: usize = 4;

/// From this size, a message to keep leaves with the buffer that it fills, instead of a copy of it.
const LARGE_MESSAGE_BYTES: usize = 4 * BUFFER_STEP_BYTES;

/// The most parts of a message that [`FrameReader::next_message`] takes: a node sends three.
pub const MOST_MESSAGE_PARTS: usize = 64;

/// Reads the frames of a peer, from a stream past its greeting.
///
/// Frames are decoded in place, in a buffer that grows with the bytes received up to the
/// largest message seen: a peer that announces much and sends little costs little.
///
/// A read that fails loses nothing. After a timeout, the next call goes on where the last
/// one stopped, even in the middle of a frame.
#[derive(Debug)]
pub struct FrameReader<Stream> {
    stream: Stream,
    max_body_bytes: usize,
    buffer: Vec<u8>,
    /// What is received and not yet let go stands between these two positions.
    start: usize,
    end: usize,
    message: MessageInProgress,
    /// Whether the last part that [`FrameReader::next_frame`] gave said that others follow.
    is_message_open: bool,
    /// What we said and that has not left yet.
    unsent: Unsent,
    longest_wait: Option<Duration>,
    received_bytes: u64,
    /// The size of the last message that left with the buffer: the peer did send that much, and may again.
    kept_bytes: usize,
}

/// The message being received, or the last one given, which its reader still borrows.
#[derive(Debug, Default)]
struct MessageInProgress {
    /// The frames that came before a command: it may stand between two parts of a message, and is let go at once, or a
    /// peer could fill the memory with them.
    kept: Vec<u8>,
    /// How many bytes of the message stand in the buffer, from its `start`: those that follow the ones kept.
    received_bytes: usize,
    /// Where the body of each part stands, in the bytes kept followed by those of the buffer.
    parts: Vec<Range<usize>>,
    /// How many of these parts were given.
    given_parts: usize,
}

impl MessageInProgress {
    /// Whether nothing of it is still to be given.
    fn is_given(&self) -> bool {
        self.given_parts == self.parts.len()
    }
}

/// How long one call may still wait.
struct Patience {
    longest_wait: Option<Duration>,
    waiting_since: Option<Instant>,
}

impl Patience {
    fn new(longest_wait: Option<Duration>) -> Patience {
        Patience {
            longest_wait,
            waiting_since: None,
        }
    }

    /// Asked before each read. The first one is always tried: a call goes on, however short the wait is.
    fn check(&mut self) -> io::Result<()> {
        let Some(longest_wait) = self.longest_wait else {
            return Ok(());
        };
        let Some(waiting_since) = self.waiting_since else {
            self.waiting_since = Some(Instant::now());
            return Ok(());
        };
        if waiting_since.elapsed() >= longest_wait {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

impl<Stream: Read> FrameReader<Stream> {
    /// Reads frames from `stream`, and refuses those whose body is above `max_body_bytes`.
    #[must_use]
    pub fn new(stream: Stream, max_body_bytes: usize) -> FrameReader<Stream> {
        FrameReader {
            stream,
            max_body_bytes,
            buffer: Vec::new(),
            start: 0,
            end: 0,
            message: MessageInProgress::default(),
            is_message_open: false,
            unsent: Unsent::default(),
            longest_wait: None,
            received_bytes: 0,
            kept_bytes: 0,
        }
    }

    /// How long a call may wait for what it gives, whatever the peer says meanwhile: heartbeats, or a frame that comes one
    /// byte at a time. The call then ends with [`io::ErrorKind::TimedOut`], and the next one goes on where it stopped.
    /// `None`, as at first, is without end.
    ///
    /// The time is looked at between two reads. A peer that says nothing holds a read: set a read timeout on the stream too.
    pub fn set_longest_wait(&mut self, longest_wait: Option<Duration>) {
        self.longest_wait = longest_wait;
    }

    /// The bytes received since the start, commands included: when this number moved, the peer is there, even if it
    /// had no message to give.
    #[must_use]
    pub fn received_bytes(&self) -> u64 {
        self.received_bytes
    }

    /// The stream, to set its timeouts for instance. Bytes read from it directly are lost to this reader.
    ///
    /// To write, take [`FrameReader::send`]: a timeout may have kept here the end of a frame, and bytes written directly
    /// would land in the middle of it. The peer would read nonsense from then on.
    ///
    /// ```no_run
    /// use std::io;
    /// use std::net::TcpStream;
    ///
    /// use bitcoin2050_zmtp::{FrameReader, Ping};
    ///
    /// fn are_you_there(reader: &mut FrameReader<TcpStream>) -> io::Result<()> {
    ///     reader.send(&Ping::new().encode()) // and not `reader.stream_mut().write_all(...)`
    /// }
    /// ```
    pub fn stream_mut(&mut self) -> &mut Stream {
        &mut self.stream
    }

    /// The next message, all its parts together; `None` when the stream ends between two messages.
    /// Commands are left out. Among them, the heartbeats of a peer that wants to know whether we are there, and
    /// leaves without an answer: [`FrameReader::next_message_answering_pings`] answers them.
    ///
    /// Each part is a `Vec` of its own. When messages come by the hundred thousand,
    /// [`FrameReader::next_message_to_keep`] asks for memory once for each, and
    /// [`FrameReader::next_message_in_place`] never, several times faster.
    ///
    /// A timeout in the middle of a message loses nothing: call it again. After [`FrameReader::next_frame`] gave
    /// the first parts of a message, this gives the others.
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_frame`], and [`ReadFrameError::Refused`] with
    /// [`ZmtpError::TooManyParts`] above [`MOST_MESSAGE_PARTS`].
    pub fn next_message(&mut self) -> Result<Option<Vec<Vec<u8>>>, ReadFrameError> {
        let message = self.next_message_in_place()?;
        Ok(message.as_ref().map(Message::to_vec))
    }

    /// The same message as [`FrameReader::next_message`], in one piece of memory: to keep it, or to give it to another
    /// thread. A large one is not copied: it leaves with the buffer that it was received in.
    ///
    /// ```
    /// use bitcoin2050_zmtp::{FrameReader, encode_message};
    ///
    /// let received = [encode_message(&[b"weather", b"rain"]), encode_message(&[b"weather", b"sun"])].concat();
    /// let mut reader = FrameReader::new(received.as_slice(), 1024);
    /// let mut kept = Vec::new();
    /// while let Some(message) = reader.next_message_to_keep()? {
    ///     kept.push(message);
    /// }
    /// assert_eq!(kept[0].as_array(), Some([b"weather".as_slice(), b"rain"]));
    /// assert_eq!(kept[1].part(1), Some(b"sun".as_slice()));
    /// # Ok::<(), bitcoin2050_zmtp::ReadFrameError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_message`].
    pub fn next_message_to_keep(&mut self) -> Result<Option<OwnedMessage>, ReadFrameError> {
        let is_whole = self.wait_for_message(None)?;
        Ok(is_whole.then(|| self.keep_message()))
    }

    /// The same message as [`FrameReader::next_message`], left where it was received: look at its parts, then ask for
    /// the next one. To keep it longer, or to write to the stream before you are done with it, take
    /// [`Message::to_owned_message`].
    ///
    /// ```
    /// use bitcoin2050_zmtp::{FrameReader, encode_message};
    ///
    /// let received = [encode_message(&[b"weather", b"rain"]), encode_message(&[b"time", b"noon"])].concat();
    /// let mut reader = FrameReader::new(received.as_slice(), 1024);
    /// let mut said = Vec::new();
    /// while let Some(message) = reader.next_message_in_place()? {
    ///     // As many names as the message must have parts: another one is passed over.
    ///     let Some([topic, body]) = message.as_array() else { continue };
    ///     said.push(format!("{}: {}", topic.escape_ascii(), body.escape_ascii()));
    /// }
    /// assert_eq!(said, ["weather: rain", "time: noon"]);
    /// # Ok::<(), bitcoin2050_zmtp::ReadFrameError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_message`].
    pub fn next_message_in_place(&mut self) -> Result<Option<Message<'_>>, ReadFrameError> {
        let is_whole = self.wait_for_message(None)?;
        Ok(is_whole.then(|| self.give_message()))
    }

    /// Waits until a message is whole; false when the stream ends between two messages. With `write`, the heartbeats of the
    /// peer are answered meanwhile.
    fn wait_for_message(&mut self, write: Option<WriteTo<Stream>>) -> Result<bool, ReadFrameError> {
        self.let_go_of_what_was_given();
        let mut patience = Patience::new(self.longest_wait);
        let mut has_new_answer = false;
        loop {
            let Some(header) = self.wait_for_frame(&mut patience, write)? else {
                if self.message.is_given() && !self.is_message_open {
                    return Ok(false);
                }
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            };
            match header.kind() {
                FrameKind::Command => {
                    // Another command, or one that nobody can read, says nothing to whoever waits for a message.
                    let heartbeat = Ping::parse(FrameKind::Command, self.body_of(header));
                    self.pass_over_command(header);
                    if let (Some(_), Ok(Some(ping))) = (write, heartbeat) {
                        self.unsent.add_answer(&ping);
                        has_new_answer = true;
                    }
                }
                FrameKind::MessagePart => self.add_part(header)?,
                FrameKind::LastMessagePart => {
                    self.add_part(header)?;
                    self.is_message_open = false;
                    if has_new_answer {
                        self.answer_before_the_message_is_given(write);
                    }
                    return Ok(true);
                }
            }
        }
    }

    /// The program may take its time with the message: the peer has its answer first. A refusal is no reason to withhold the
    /// message, and the next read tells it.
    fn answer_before_the_message_is_given(&mut self, write: Option<WriteTo<Stream>>) {
        let _is_sent = self.send_what_waits(write).is_ok();
    }

    fn send_what_waits(&mut self, write: Option<WriteTo<Stream>>) -> io::Result<()> {
        match write {
            Some(write) => self.unsent.send(&mut self.stream, write),
            None => Ok(()),
        }
    }

    /// The next frame; `None` when the stream ends after a whole frame. After a
    /// [`FrameReader::next_message`] that a timeout stopped, the parts that it had received come first.
    ///
    /// # Errors
    ///
    /// [`ReadFrameError::Refused`] as [`decode_frame`](crate::decode_frame) refuses, and for
    /// good: the next call gives the same refusal. [`ReadFrameError::Stream`] when the stream
    /// fails, or ends inside a frame.
    pub fn next_frame(&mut self) -> Result<Option<DecodedFrame<'_>>, ReadFrameError> {
        self.let_go_of_what_was_given();
        if !self.message.is_given() {
            return Ok(self.give_part());
        }
        let mut patience = Patience::new(self.longest_wait);
        let Some(header) = self.wait_for_frame(&mut patience, None)? else {
            return Ok(None);
        };
        match header.kind() {
            FrameKind::MessagePart => self.is_message_open = true,
            FrameKind::LastMessagePart => self.is_message_open = false,
            FrameKind::Command => {} // it may stand between two parts
        }
        let frame_start = self.start;
        self.start += header.encoded_bytes();
        let frame_bytes = self.buffer.get(frame_start..self.start);
        Ok(header.frame_in(frame_bytes.unwrap_or_default()))
    }

    /// Once all the parts received were given, their place in the buffer is free: nobody borrows it any more.
    fn let_go_of_what_was_given(&mut self) {
        if self.message.parts.is_empty() || !self.message.is_given() {
            return;
        }
        self.start += self.message.received_bytes;
        self.message.received_bytes = 0;
        self.message.parts.clear();
        self.message.given_parts = 0;
        self.message.kept = Vec::new();
    }

    /// Adds to the message the part whose frame, all received, starts with `header`.
    fn add_part(&mut self, header: FrameHeader) -> Result<(), ZmtpError> {
        let message = &mut self.message;
        if message.parts.len() - message.given_parts == MOST_MESSAGE_PARTS {
            return Err(ZmtpError::TooManyParts);
        }
        let frame_start = message.kept.len() + message.received_bytes;
        let frame_end = frame_start + header.encoded_bytes();
        message
            .parts
            .push(frame_start + header.header_bytes()..frame_end);
        message.received_bytes += header.encoded_bytes();
        Ok(())
    }

    /// Lets go of a command, which stands after the parts already received of a message, if any.
    fn pass_over_command(&mut self, header: FrameHeader) {
        let parts_end = self.start + self.message.received_bytes;
        let frames_before = self.buffer.get(self.start..parts_end).unwrap_or_default();
        self.message.kept.extend_from_slice(frames_before);
        self.message.received_bytes = 0;
        self.start = parts_end + header.encoded_bytes();
    }

    /// The body of the frame that starts with `header`, all received, and next to be looked at.
    fn body_of(&self, header: FrameHeader) -> &[u8] {
        let frame_start = self.start + self.message.received_bytes;
        let body_start = frame_start + header.header_bytes();
        let frame_end = frame_start + header.encoded_bytes();
        self.buffer.get(body_start..frame_end).unwrap_or_default()
    }

    /// The parts not given yet, as a message.
    fn give_message(&mut self) -> Message<'_> {
        let first_part = self.message.given_parts;
        self.message.given_parts = self.message.parts.len();
        Message::new(
            &self.message.kept,
            self.buffer.get(self.start..self.end).unwrap_or_default(),
            self.message.parts.get(first_part..).unwrap_or_default(),
        )
    }

    /// The parts not given yet, as a message to keep.
    fn keep_message(&mut self) -> OwnedMessage {
        let message_bytes = self.message.received_bytes;
        let fills_the_buffer = message_bytes >= self.buffer.len() / 2;
        if message_bytes < LARGE_MESSAGE_BYTES || !fills_the_buffer || !self.message.kept.is_empty()
        {
            return self.give_message().to_owned_message();
        }
        let message_start = self.start;
        let message_end = message_start + message_bytes;
        let received_after = self.buffer.get(message_end..self.end).unwrap_or_default();
        let mut next_buffer = vec![0; received_after.len().max(BUFFER_STEP_BYTES)];
        for (place, byte) in next_buffer.iter_mut().zip(received_after) {
            *place = *byte;
        }
        (self.start, self.end) = (0, received_after.len());
        let mut bytes = mem::replace(&mut self.buffer, next_buffer);
        self.kept_bytes = message_bytes;
        bytes.truncate(message_end);
        let parts = mem::take(&mut self.message);
        let left = parts.parts.into_iter().skip(parts.given_parts);
        let places = left.map(|part| message_start + part.start..message_start + part.end);
        OwnedMessage::new(bytes, places)
    }

    /// The first part not given yet, of a message whose last part is still to come.
    fn give_part(&mut self) -> Option<DecodedFrame<'_>> {
        let part_index = self.message.given_parts;
        self.message.given_parts += 1;
        self.is_message_open = true;
        let received = self.buffer.get(self.start..self.end).unwrap_or_default();
        let message = Message::new(&self.message.kept, received, &self.message.parts);
        // The last part would have ended the message: others follow.
        let kind = FrameKind::MessagePart;
        message.part(part_index).map(|body| DecodedFrame {
            kind,
            body,
            encoded_bytes: frame_header(kind, body.len()).len() + body.len(),
        })
    }

    /// The header of the next frame, once the whole frame is received.
    fn wait_for_frame(
        &mut self,
        patience: &mut Patience,
        write: Option<WriteTo<Stream>>,
    ) -> Result<Option<FrameHeader>, ReadFrameError> {
        loop {
            let frame_start = self.start + self.message.received_bytes;
            let received = self.buffer.get(frame_start..self.end).unwrap_or_default();
            let received_bytes = received.len();
            let header = FrameHeader::decode(received, self.max_body_bytes)?;
            let frame_bytes = header.map_or(LONG_HEADER_BYTES, FrameHeader::encoded_bytes);
            if header.is_some() && received_bytes >= frame_bytes {
                return Ok(header);
            }
            patience.check()?;
            let wanted_bytes = self.message.received_bytes.saturating_add(frame_bytes);
            if self.send_and_receive(wanted_bytes, write)? == 0 {
                if received_bytes == 0 {
                    return Ok(None);
                }
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
        }
    }

    /// [`FrameReader::receive`], once what waits has left. When the stream refuses it, the peer may have left after its last
    /// words, and they are read all the same: the refusal is told once nothing more comes.
    fn send_and_receive(
        &mut self,
        wanted_bytes: usize,
        write: Option<WriteTo<Stream>>,
    ) -> io::Result<usize> {
        let refusal = self.send_what_waits(write).err();
        self.receive(wanted_bytes)
            .map_err(|nothing_came| match refusal {
                Some(refusal) if is_timeout(&nothing_came) && !is_timeout(&refusal) => {
                    let reason = format!("the answer to a heartbeat could not leave: {refusal}");
                    io::Error::new(refusal.kind(), reason)
                }
                _ => nothing_came,
            })
    }

    /// Reads once from the stream, towards `wanted_bytes` from `start`; gives
    /// the number of bytes read, zero at the end of the stream.
    fn receive(&mut self, wanted_bytes: usize) -> io::Result<usize> {
        let missing_bytes = wanted_bytes.saturating_sub(self.end - self.start);
        if missing_bytes > BUFFER_STEP_BYTES {
            return self.receive_large(missing_bytes);
        }
        self.make_room(wanted_bytes);
        let free_part = self.buffer.get_mut(self.end..).unwrap_or_default();
        let read_bytes = loop {
            match self.stream.read(free_part) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                outcome => break outcome?,
            }
        };
        self.end += read_bytes;
        self.count_received(read_bytes);
        Ok(read_bytes)
    }

    /// Leaves room after what is received, without which a read would look like the end of
    /// the stream. The buffer grows by steps, so that its size follows what the peer sent and
    /// not what it announced.
    fn make_room(&mut self, wanted_bytes: usize) {
        let is_all_fitting = self.buffer.len() - self.start >= wanted_bytes;
        if is_all_fitting && self.end < self.buffer.len() {
            return;
        }
        self.move_to_the_front();
        let roomy_bytes = wanted_bytes.saturating_add(BUFFER_STEP_BYTES);
        let next_step_bytes = self.end.saturating_mul(BUFFER_GROWTH);
        let grown_bytes = roomy_bytes.min(next_step_bytes).max(BUFFER_STEP_BYTES);
        self.buffer.resize(self.buffer.len().max(grown_bytes), 0);
    }

    /// What is received goes to the front of the buffer.
    fn move_to_the_front(&mut self) {
        if self.start > 0 {
            self.buffer.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        }
    }

    /// Reads towards the end of a large frame, `missing_bytes` away; gives the number of bytes read, zero at the end
    /// of the stream. The bytes go to memory that was not filled with zeros before, unlike in
    /// [`FrameReader::receive`]. What is reserved follows what the peer sent, not what it announced.
    fn receive_large(&mut self, missing_bytes: usize) -> io::Result<usize> {
        self.move_to_the_front();
        self.buffer.truncate(self.end);
        let already_sent = self.end.saturating_mul(BUFFER_GROWTH).max(self.kept_bytes);
        let next_bytes = missing_bytes.min(already_sent.max(BUFFER_STEP_BYTES));
        // With what `make_room` adds for the short frame that comes after, or all this would move to a larger place.
        self.buffer
            .reserve_exact(next_bytes + 2 * BUFFER_STEP_BYTES);
        let limit = u64::try_from(next_bytes).unwrap_or(u64::MAX);
        let outcome = self
            .stream
            .by_ref()
            .take(limit)
            .read_to_end(&mut self.buffer);
        // Even when it failed: a timeout loses nothing of what came before it.
        let read_bytes = self.buffer.len() - self.end;
        self.end = self.buffer.len();
        self.count_received(read_bytes);
        outcome
    }

    fn count_received(&mut self, read_bytes: usize) {
        let read_count = u64::try_from(read_bytes).unwrap_or(u64::MAX);
        self.received_bytes = self.received_bytes.saturating_add(read_count);
    }
}

impl<Stream: Read + Write> FrameReader<Stream> {
    /// [`FrameReader::next_message`], for a stream that goes both ways, such as a connection: the heartbeats of
    /// the peer are answered meanwhile. libzmq sends them when it is set with `ZMQ_HEARTBEAT_IVL`, and closes a
    /// connection that does not answer.
    ///
    /// An answer that a timeout keeps from leaving, whole or in part, leaves with the next call.
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_message`], and [`ReadFrameError::Stream`] when an answer cannot leave, once all that the
    /// peer said was given.
    pub fn next_message_answering_pings(&mut self) -> Result<Option<Vec<Vec<u8>>>, ReadFrameError> {
        let message = self.next_message_in_place_answering_pings()?;
        Ok(message.as_ref().map(Message::to_vec))
    }

    /// [`FrameReader::next_message_in_place`], answering the heartbeats of the peer meanwhile, as
    /// [`FrameReader::next_message_answering_pings`] does.
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_message_answering_pings`].
    pub fn next_message_in_place_answering_pings(
        &mut self,
    ) -> Result<Option<Message<'_>>, ReadFrameError> {
        let is_whole = self.wait_for_message(Some(Stream::write))?;
        Ok(is_whole.then(|| self.give_message()))
    }

    /// [`FrameReader::next_message_to_keep`], answering the heartbeats of the peer meanwhile, as
    /// [`FrameReader::next_message_answering_pings`] does.
    ///
    /// # Errors
    ///
    /// Those of [`FrameReader::next_message_answering_pings`].
    pub fn next_message_to_keep_answering_pings(
        &mut self,
    ) -> Result<Option<OwnedMessage>, ReadFrameError> {
        let is_whole = self.wait_for_message(Some(Stream::write))?;
        Ok(is_whole.then(|| self.keep_message()))
    }

    /// Sends whole frames to the peer, after what a timeout kept from leaving: what [`encode_message`](crate::encode_message),
    /// [`Subscription::encode`](crate::Subscription::encode) or [`Ping::encode`] gives.
    ///
    /// When it succeeds, these frames have left, or their start has, and the rest leaves before anything else: with the next
    /// call of this, or of a read that answers heartbeats. Do not send them again. `send(&[])` sends that rest alone, and
    /// succeeds once nothing waits.
    ///
    /// # Errors
    ///
    /// A timeout of the stream ([`io::ErrorKind::WouldBlock`] or [`io::ErrorKind::TimedOut`]): none of these frames has left,
    /// and they can be sent again. Any other error of the stream: the connection is lost.
    ///
    /// This holds as long as the stream says what it took. On Windows, a `TcpStream` with a write timeout does not: take the
    /// `TimedTcpStream` of [`bitcoin2050-timed-stream`](https://github.com/bitcoin-2050/timed-stream), or close the connection at
    /// its first timeout.
    pub fn send(&mut self, frames: &[u8]) -> io::Result<()> {
        self.unsent
            .send_frames(frames, &mut self.stream, Stream::write)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "a failure is the test failure, with its location"
)]
mod tests {
    use super::{BUFFER_STEP_BYTES, FrameReader};
    use crate::{FrameKind, write_frame};

    const BUFFER_BYTES: usize = 4 * BUFFER_STEP_BYTES;

    /// A reader whose buffer holds what stands from `start` to `end`, and not given yet.
    fn reader_holding(start: usize, end: usize) -> FrameReader<&'static [u8]> {
        FrameReader {
            buffer: vec![0; BUFFER_BYTES],
            start,
            end,
            ..FrameReader::new(&[], BUFFER_BYTES)
        }
    }

    /// Moving what is received costs a copy: it stays when the frame ends inside the buffer.
    #[test]
    fn neutral_a_frame_that_ends_in_the_buffer_moves_nothing() {
        let mut reader = reader_holding(10, 20);

        reader.make_room(BUFFER_BYTES - 10);

        assert_eq!((reader.start, reader.end), (10, 20));
        assert_eq!(reader.buffer.len(), BUFFER_BYTES);
    }

    #[test]
    fn passing_a_frame_that_ends_past_the_buffer_goes_to_its_start() {
        let mut reader = reader_holding(10, 20);

        reader.make_room(BUFFER_BYTES - 9);

        assert_eq!((reader.start, reader.end), (0, 10));
    }

    /// A read into no room gives zero byte, which is how a stream says that it ended.
    #[test]
    fn breaking_a_buffer_filled_to_its_end_makes_room_before_the_read() {
        let mut reader = reader_holding(10, BUFFER_BYTES);

        reader.make_room(9);

        assert_eq!((reader.start, reader.end), (0, BUFFER_BYTES - 10));
        assert!(reader.end < reader.buffer.len());
    }

    /// A peer starts a message, then sends commands for ever: none of them stays in the memory.
    #[test]
    fn breaking_commands_in_the_middle_of_a_message_do_not_fill_the_memory() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, FrameKind::MessagePart, &[7; 100]);
        for _ in 0..200_000 {
            write_frame(&mut bytes, FrameKind::Command, b"\x04PING\0\0");
        }
        write_frame(&mut bytes, FrameKind::LastMessagePart, b"end");
        let mut reader = FrameReader::new(bytes.as_slice(), BUFFER_BYTES);

        let message = reader.next_message_in_place().unwrap().unwrap();

        assert_eq!(message.as_array(), Some([&[7; 100][..], b"end"]));
        assert_eq!(reader.message.kept.len(), 102);
        assert_eq!(reader.buffer.len(), BUFFER_STEP_BYTES);
        assert!(reader.next_message_in_place().unwrap().is_none());
        assert_eq!(reader.message.kept.capacity(), 0);
    }

    /// The frame announces a gigabyte. The memory taken follows what came of it, a few times as much at most.
    #[test]
    fn derived_the_buffer_stays_within_a_few_times_what_came() {
        for sent_bytes in [0_usize, 1, 10_000, 100_000, 1_000_000] {
            let mut bytes = vec![0x02];
            bytes.extend_from_slice(&(1_u64 << 30).to_be_bytes());
            bytes.resize(bytes.len() + sent_bytes, 7);
            let mut reader = FrameReader::new(bytes.as_slice(), usize::MAX);

            reader.next_frame().unwrap_err();

            let most_bytes = 6 * bytes.len() + 3 * BUFFER_STEP_BYTES;
            let taken_bytes = reader.buffer.capacity();
            assert!(taken_bytes <= most_bytes, "{taken_bytes} for {sent_bytes}");
        }
    }

    /// Room for many small frames in the first read.
    #[test]
    fn derived_the_first_read_has_sixteen_kibibytes_of_room() {
        let mut reader = FrameReader::new(&[][..], BUFFER_BYTES);

        reader.make_room(9);

        assert_eq!(reader.buffer.len(), 16_384);
    }
}
