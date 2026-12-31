// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! What a subscriber asks, in the forms of ZMTP 3.0 and 3.1.

use bitcoin2050_zmtp::{FrameKind, MinorVersion, Subscription, ZmtpError, decode_frame};
use proptest::prelude::{ProptestConfig, any, prop, proptest};

const MAX_BODY_BYTES: usize = 1024;

fn subscribe(prefix: &[u8]) -> Subscription {
    Subscription::Subscribe(prefix.to_vec())
}

fn cancel(prefix: &[u8]) -> Subscription {
    Subscription::Cancel(prefix.to_vec())
}

#[test]
fn passing_version_3_1_subscribes_with_commands() {
    let version = MinorVersion::One;

    assert_eq!(
        subscribe(b"rain").encode(version),
        b"\x04\x0e\x09SUBSCRIBErain"
    );
    assert_eq!(cancel(b"rain").encode(version), b"\x04\x0b\x06CANCELrain");
}

#[test]
fn passing_version_3_0_subscribes_with_messages() {
    let version = MinorVersion::Zero;

    assert_eq!(subscribe(b"rain").encode(version), b"\x00\x05\x01rain");
    assert_eq!(cancel(b"rain").encode(version), b"\x00\x05\x00rain");
}

#[test]
fn breaking_a_command_whose_name_overruns_its_body_is_refused() {
    for body in [b"".as_slice(), b"\x09SUBSCRIB"] {
        assert_eq!(
            Subscription::parse(FrameKind::Command, body),
            Err(ZmtpError::MalformedCommand)
        );
    }
}

/// A frame that asks for nothing is no error: other commands and messages are allowed.
#[test]
fn neutral_other_commands_and_messages_are_no_subscription() {
    let ping = b"\x04PING\0\0";

    assert_eq!(Subscription::parse(FrameKind::Command, ping), Ok(None));
    assert_eq!(
        Subscription::parse(FrameKind::LastMessagePart, b"\x02rain"),
        Ok(None)
    );
    assert_eq!(
        Subscription::parse(FrameKind::LastMessagePart, b""),
        Ok(None)
    );
}

/// The empty prefix, which asks for every message, is a prefix like another.
#[test]
fn neutral_the_empty_prefix_is_kept() {
    assert_eq!(
        Subscription::parse(FrameKind::LastMessagePart, b"\x01"),
        Ok(Some(subscribe(b"")))
    );
    assert_eq!(
        Subscription::parse(FrameKind::Command, b"\x09SUBSCRIBE"),
        Ok(Some(subscribe(b"")))
    );
}

/// The kind of the frame decides, not its bytes: a message that looks like a command starts
/// with a length, 9, that is neither of the bytes of a subscription.
#[test]
fn derived_a_command_sent_as_a_message_is_no_subscription() {
    let body = b"\x09SUBSCRIBErain";

    assert_eq!(
        Subscription::parse(FrameKind::Command, body),
        Ok(Some(subscribe(b"rain")))
    );
    assert_eq!(
        Subscription::parse(FrameKind::LastMessagePart, body),
        Ok(None)
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn inverse_a_subscription_sent_is_the_one_read(
        prefix in prop::collection::vec(any::<u8>(), 0..400),
        is_cancelled in any::<bool>(),
        is_version_3_0 in any::<bool>(),
    ) {
        let subscription = if is_cancelled { cancel(&prefix) } else { subscribe(&prefix) };
        let version = if is_version_3_0 { MinorVersion::Zero } else { MinorVersion::One };

        let bytes = subscription.encode(version);
        let frame = decode_frame(&bytes, MAX_BODY_BYTES).unwrap().unwrap();

        assert_eq!(Subscription::parse(frame.kind, frame.body), Ok(Some(subscription)));
    }
}
