// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! What a subscriber asks of a publisher: a command in ZMTP 3.1, a message in ZMTP 3.0,
//! whose first byte says what it is (37/ZMTP and 23/ZMTP, "Publish-Subscribe").

use crate::command::{self, push_short_field, split_short_field};
use crate::{FrameKind, MinorVersion, ZmtpError, write_frame};

/// The first byte of a subscription message of ZMTP 3.0.
const SUBSCRIBE_BYTE: u8 = 1;
const CANCEL_BYTE: u8 = 0;

/// What a subscriber asks: a prefix is compared with the first part of each message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subscription {
    /// The messages that start with this prefix; all of them when it is empty.
    Subscribe(Vec<u8>),
    /// No longer this prefix.
    Cancel(Vec<u8>),
}

impl Subscription {
    /// Reads a frame of a subscriber, in either form, whatever version it announced; `None`
    /// for a frame that is no subscription.
    ///
    /// # Errors
    ///
    /// [`ZmtpError::MalformedCommand`] when the name of a command overruns its body.
    pub fn parse(kind: FrameKind, body: &[u8]) -> Result<Option<Subscription>, ZmtpError> {
        match kind {
            FrameKind::Command => {
                let (name, prefix) = split_short_field(body)?;
                Ok(Subscription::from_command(name, prefix))
            }
            FrameKind::MessagePart | FrameKind::LastMessagePart => {
                Ok(Subscription::from_message(body))
            }
        }
    }

    fn from_command(name: &[u8], prefix: &[u8]) -> Option<Subscription> {
        match name {
            command::SUBSCRIBE => Some(Subscription::Subscribe(prefix.to_vec())),
            command::CANCEL => Some(Subscription::Cancel(prefix.to_vec())),
            _ => None,
        }
    }

    fn from_message(body: &[u8]) -> Option<Subscription> {
        match body.split_first() {
            Some((&SUBSCRIBE_BYTE, prefix)) => Some(Subscription::Subscribe(prefix.to_vec())),
            Some((&CANCEL_BYTE, prefix)) => Some(Subscription::Cancel(prefix.to_vec())),
            Some(_) | None => None,
        }
    }

    /// The frame to send to a publisher that speaks `peer_version`.
    #[must_use]
    pub fn encode(&self, peer_version: MinorVersion) -> Vec<u8> {
        let (command_name, message_byte, prefix) = match self {
            Subscription::Subscribe(prefix) => (command::SUBSCRIBE, SUBSCRIBE_BYTE, prefix),
            Subscription::Cancel(prefix) => (command::CANCEL, CANCEL_BYTE, prefix),
        };
        let mut body = Vec::new();
        let kind = match peer_version {
            MinorVersion::Zero => {
                body.push(message_byte);
                FrameKind::LastMessagePart
            }
            MinorVersion::One => {
                push_short_field(&mut body, command_name);
                FrameKind::Command
            }
        };
        body.extend_from_slice(prefix);

        let mut frame = Vec::new();
        write_frame(&mut frame, kind, &body);
        frame
    }
}
