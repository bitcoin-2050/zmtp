// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Heartbeats: a peer that wants to know whether we are still there sends `PING`, and leaves
//! when no `PONG` comes (37/ZMTP, "Connection Heartbeating").

use std::time::Duration;

use crate::command::{self, push_short_field, split_short_field};
use crate::{FrameKind, ZmtpError, write_frame};

/// The longest context a `PING` carries.
const MAX_CONTEXT_BYTES: usize = 16;
/// The unit of the time to live: a tenth of a second.
const TIME_TO_LIVE_UNIT: Duration = Duration::from_millis(100);
/// What a `PING` says when a silent peer is never dead for that.
const NO_TIME_TO_LIVE: u16 = 0;

/// A peer's heartbeat, to answer with [`Ping::pong`]: libzmq sends them when it is set with
/// `ZMQ_HEARTBEAT_IVL`, and closes a connection that does not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ping {
    /// How long the peer may stay silent before its connection counts as dead, if it says so.
    pub time_to_live: Option<Duration>,
    context: Vec<u8>,
}

impl Ping {
    /// The heartbeat to send to a peer that says nothing: what comes back tells that it is still there. Encode it
    /// with [`Ping::encode`]. A peer that speaks ZMTP 3.1 answers, as libzmq does since its version 4.2.
    #[must_use]
    pub fn new() -> Ping {
        Ping {
            time_to_live: None,
            context: Vec::new(),
        }
    }

    /// The same, which also tells the peer to count this connection as dead after `time_to_live` without a word
    /// from us.
    #[must_use]
    pub fn with_time_to_live(time_to_live: Duration) -> Ping {
        Ping {
            time_to_live: Some(time_to_live),
            ..Ping::new()
        }
    }

    /// The `PING` to send, a whole frame. The time to live is rounded down to a tenth of a second. It is one tenth at least,
    /// as zero would tell the peer to wait for ever, and one hour and 49 minutes at most.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let units = self.time_to_live.map_or(NO_TIME_TO_LIVE, units_of);
        self.command_frame(command::PING, &units.to_be_bytes())
    }

    /// A command of this name: `fields`, then the context.
    fn command_frame(&self, name: &'static [u8], fields: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        push_short_field(&mut body, name);
        body.extend_from_slice(fields);
        body.extend_from_slice(&self.context);

        let mut frame = Vec::new();
        write_frame(&mut frame, FrameKind::Command, &body);
        frame
    }

    /// The heartbeat a frame of the peer holds; `None` for any other frame.
    ///
    /// # Errors
    ///
    /// [`ZmtpError::MalformedCommand`]: a command whose name overruns its body, a heartbeat
    /// without its time to live, or whose context is longer than 16 bytes.
    pub fn parse(kind: FrameKind, body: &[u8]) -> Result<Option<Ping>, ZmtpError> {
        if kind != FrameKind::Command {
            return Ok(None);
        }
        let (name, after_name) = split_short_field(body)?;
        if name != command::PING {
            return Ok(None);
        }
        let (time_to_live, context) = after_name
            .split_first_chunk()
            .ok_or(ZmtpError::MalformedCommand)?;
        if context.len() > MAX_CONTEXT_BYTES {
            return Err(ZmtpError::MalformedCommand);
        }
        let units = u16::from_be_bytes(*time_to_live);
        let has_time_to_live = units != NO_TIME_TO_LIVE;
        Ok(Some(Ping {
            time_to_live: has_time_to_live.then(|| TIME_TO_LIVE_UNIT.saturating_mul(units.into())),
            context: context.to_vec(),
        }))
    }

    /// The `PONG` that answers it, its context echoed: a whole frame.
    #[must_use]
    pub fn pong(&self) -> Vec<u8> {
        self.command_frame(command::PONG, &[])
    }
}

/// A time to live as a `PING` says it, one unit at least.
fn units_of(time_to_live: Duration) -> u16 {
    let units = time_to_live.as_millis() / TIME_TO_LIVE_UNIT.as_millis();
    u16::try_from(units).unwrap_or(u16::MAX).max(1)
}

impl Default for Ping {
    fn default() -> Ping {
        Ping::new()
    }
}
