// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The `READY` command of each side, and which sockets talk to which.

use std::io::{self, Read, Write};

use bitcoin2050_zmtp::{
    DecodedFrame, FrameKind, MinorVersion, Peer, ReadFrameError, SocketType, ZmtpError,
    check_peer_ready, decode_frame, greeting, ready_command, shake_hands, shake_hands_as,
    write_frame,
};
use proptest::prelude::{ProptestConfig, any, prop, proptest};

const MAX_COMMAND_BYTES: usize = 1024;

/// The allowed pairs of 23/ZMTP, "Socket Compatibility", each written once.
const COMPATIBLE_PAIRS: [(SocketType, SocketType); 13] = [
    (SocketType::Req, SocketType::Rep),
    (SocketType::Req, SocketType::Router),
    (SocketType::Rep, SocketType::Dealer),
    (SocketType::Dealer, SocketType::Dealer),
    (SocketType::Dealer, SocketType::Router),
    (SocketType::Router, SocketType::Router),
    (SocketType::Pub, SocketType::Sub),
    (SocketType::Pub, SocketType::XSub),
    (SocketType::XPub, SocketType::Sub),
    (SocketType::XPub, SocketType::XSub),
    (SocketType::Push, SocketType::Pull),
    (SocketType::Pair, SocketType::Pair),
    // The same pair the other way round, so that the table is seen to have no order.
    (SocketType::Sub, SocketType::Pub),
];

/// The body of the command in `frame`.
fn command_body(frame: &[u8]) -> &[u8] {
    let DecodedFrame { kind, body, .. } = decode_frame(frame, MAX_COMMAND_BYTES).unwrap().unwrap();
    assert_eq!(kind, FrameKind::Command);
    body
}

/// A property of a `READY` command.
fn property(name: &[u8], value: &[u8]) -> Vec<u8> {
    let mut bytes = vec![u8::try_from(name.len()).unwrap()];
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(&u32::try_from(value.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(value);
    bytes
}

fn ready_with(properties: &[Vec<u8>]) -> Vec<u8> {
    [b"\x05READY".to_vec(), properties.concat()].concat()
}

#[test]
fn passing_our_ready_command_is_the_one_of_the_specification() {
    assert_eq!(
        ready_command(SocketType::Pub),
        b"\x04\x19\x05READY\x0bSocket-Type\0\0\0\x03PUB"
    );
}

#[test]
fn passing_sockets_talk_to_each_other_as_the_specification_says() {
    for own_type in SocketType::ALL {
        for peer_type in SocketType::ALL {
            let is_allowed = COMPATIBLE_PAIRS.contains(&(own_type, peer_type))
                || COMPATIBLE_PAIRS.contains(&(peer_type, own_type));
            assert_eq!(
                own_type.talks_to(peer_type),
                is_allowed,
                "{own_type} and {peer_type}"
            );
        }
    }
}

fn incompatible(own_type: SocketType, peer_type: Option<SocketType>) -> ZmtpError {
    ZmtpError::IncompatibleSocketType {
        own_type,
        peer_type,
    }
}

/// An SSH server says who it is, and waits: its first words are enough.
#[test]
fn breaking_another_kind_of_server_is_known_by_its_first_words() {
    struct Ssh(&'static [u8]);
    impl Read for Ssh {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buffer)? {
                0 => Err(io::ErrorKind::WouldBlock.into()),
                count => Ok(count),
            }
        }
    }
    impl Write for Ssh {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let refusal = shake_hands(&mut Ssh(b"SSH-2.0-OpenSSH_10.2\r\n"), SocketType::Sub).unwrap_err();
    assert_eq!(
        refusal.to_string(),
        "frame refused: the greeting is not ZMTP's"
    );
}

#[test]
fn breaking_a_peer_our_socket_does_not_talk_to_is_refused() {
    let push = ready_command(SocketType::Push);

    assert_eq!(
        check_peer_ready(command_body(&push), SocketType::Pub),
        Err(incompatible(SocketType::Pub, Some(SocketType::Push)))
    );
    assert_eq!(
        incompatible(SocketType::Pub, Some(SocketType::Push)).to_string(),
        "the peer's socket is a PUSH, which does not talk to our PUB"
    );
}

#[test]
fn breaking_a_peer_without_a_known_socket_type_is_refused() {
    let nameless = ready_with(&[property(b"Identity", b"me")]);
    let unknown = ready_with(&[property(b"Socket-Type", b"sub")]);

    for body in [nameless, unknown] {
        assert_eq!(
            check_peer_ready(&body, SocketType::Pub),
            Err(incompatible(SocketType::Pub, None))
        );
    }
}

#[test]
fn breaking_another_command_is_not_taken_for_ready() {
    assert_eq!(
        check_peer_ready(b"\x09SUBSCRIBE", SocketType::Pub),
        Err(ZmtpError::UnexpectedCommand)
    );
}

#[test]
fn breaking_the_refusal_of_a_peer_carries_its_reason() {
    let refusal = check_peer_ready(b"\x05ERROR\x07No way\n", SocketType::Sub).unwrap_err();

    assert_eq!(
        refusal,
        ZmtpError::RefusedByPeer {
            reason: b"No way\n".to_vec()
        }
    );
    assert_eq!(
        refusal.to_string(),
        r#"the peer refused the handshake: "No way\n""#
    );
}

/// A `READY` cut anywhere before the end of its socket type is malformed, or names none.
#[test]
fn breaking_a_ready_command_cut_short_is_refused() {
    let ready = ready_command(SocketType::Sub);
    let body = command_body(&ready);
    let command_name_bytes = b"\x05READY".len();
    for cut_bytes in 0..body.len() {
        let expected = if cut_bytes == command_name_bytes {
            incompatible(SocketType::Pub, None)
        } else {
            ZmtpError::MalformedCommand
        };
        assert_eq!(
            check_peer_ready(&body[..cut_bytes], SocketType::Pub),
            Err(expected),
            "cut after {cut_bytes} bytes"
        );
    }
}

/// libzmq closes the connection: a program that reads by itself must refuse what `shake_hands` refuses.
#[test]
fn breaking_a_ready_command_cut_after_the_socket_type_is_refused() {
    let whole = ready_with(&[property(b"Socket-Type", b"PUB")]);
    assert_eq!(
        check_peer_ready(&whole, SocketType::Sub),
        Ok(SocketType::Pub)
    );
    for cut in [&b"\x91"[..], b"\x08Identity\0\0\0\x09gull"] {
        let ready = [whole.as_slice(), cut].concat();
        assert_eq!(
            check_peer_ready(&ready, SocketType::Sub),
            Err(ZmtpError::MalformedCommand)
        );
    }
}

/// Property names have no case, and the properties we do not know are skipped.
#[test]
fn neutral_other_properties_and_the_case_of_names_change_nothing() {
    let body = ready_with(&[
        property(b"Identity", b"me"),
        property(b"X-Anything", &[0; 300]),
        property(b"SOCKET-type", b"SUB"),
    ]);

    assert_eq!(
        check_peer_ready(&body, SocketType::Pub),
        Ok(SocketType::Sub)
    );
}

/// The first `Socket-Type` decides: a peer does not pass for two sockets.
#[test]
fn neutral_a_second_socket_type_changes_nothing() {
    let body = ready_with(&[
        property(b"Socket-Type", b"SUB"),
        property(b"Socket-Type", b"PUSH"),
    ]);

    assert_eq!(
        check_peer_ready(&body, SocketType::Pub),
        Ok(SocketType::Sub)
    );
}

#[test]
fn inverse_the_type_a_socket_announces_is_the_one_its_peer_reads() {
    for own_type in SocketType::ALL {
        for peer_type in SocketType::ALL {
            let peer_ready = ready_command(peer_type);
            let expected = if own_type.talks_to(peer_type) {
                Ok(peer_type)
            } else {
                Err(incompatible(own_type, Some(peer_type)))
            };
            assert_eq!(
                check_peer_ready(command_body(&peer_ready), own_type),
                expected
            );
        }
    }
}

#[test]
fn derived_a_name_gives_its_type_back() {
    for socket_type in SocketType::ALL {
        let name = socket_type.name();
        assert_eq!(SocketType::from_name(name.as_bytes()), Some(socket_type));
        assert_eq!(socket_type.to_string(), name);
    }
}

/// A stream whose peer already said everything: it reads that, and keeps what is written.
struct ScriptedPeer<'bytes> {
    from_peer: &'bytes [u8],
    to_peer: Vec<u8>,
}

impl Read for ScriptedPeer<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.from_peer.read(buffer)
    }
}

impl Write for ScriptedPeer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.to_peer.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Shakes hands as `own_type` with a peer that sends `from_peer`; the stream after it.
fn shake_hands_with(
    from_peer: &[u8],
    own_type: SocketType,
) -> (Result<Peer, ReadFrameError>, ScriptedPeer<'_>) {
    let mut stream = ScriptedPeer {
        from_peer,
        to_peer: Vec::new(),
    };
    let outcome = shake_hands(&mut stream, own_type);
    (outcome, stream)
}

/// The greeting then the `READY` go out, and nothing after the peer's `READY` is read.
#[test]
fn passing_shaking_hands_sends_both_and_stops_after_the_answer() {
    let ready = ready_command(SocketType::Sub);
    let from_peer = [greeting().as_slice(), &ready, b"what follows"].concat();

    let (outcome, stream) = shake_hands_with(&from_peer, SocketType::Pub);

    let peer = outcome.unwrap();
    assert_eq!(peer.version, MinorVersion::One);
    assert_eq!(peer.socket_type, SocketType::Sub);
    assert_eq!(peer.identity, b"", "it has no name");
    let expected = [greeting().as_slice(), &ready_command(SocketType::Pub)].concat();
    assert_eq!(stream.to_peer, expected);
    assert_eq!(stream.from_peer, b"what follows");
}

/// The name of a socket goes out after its type, as libzmq writes it, and that of the peer is read.
#[test]
fn passing_the_names_of_both_sockets_are_exchanged() {
    let ready = ready_with(&[
        property(b"Socket-Type", b"DEALER"),
        property(b"Identity", b"tablet 7"),
    ]);
    let mut from_peer = greeting().to_vec();
    write_frame(&mut from_peer, FrameKind::Command, &ready);
    let mut stream = ScriptedPeer {
        from_peer: &from_peer,
        to_peer: Vec::new(),
    };

    let peer = shake_hands_as(&mut stream, SocketType::Router, b"desk").unwrap();

    assert_eq!(peer.identity, b"tablet 7");
    assert_eq!(peer.socket_type, SocketType::Dealer);
    let sent = b"\x04\x2d\x05READY\x0bSocket-Type\0\0\0\x06ROUTER\x08Identity\0\0\0\x04desk";
    assert_eq!(stream.to_peer, [greeting().as_slice(), sent].concat());
}

/// ZMTP gives a name the room of 255 bytes. Ours is refused before anything is sent.
#[test]
fn breaking_a_name_of_more_than_255_bytes_is_refused() {
    let named = |size: usize| {
        let ready = ready_with(&[
            property(b"Socket-Type", b"DEALER"),
            property(b"identity", &vec![b'n'; size]),
        ]);
        let mut from_peer = greeting().to_vec();
        write_frame(&mut from_peer, FrameKind::Command, &ready);
        from_peer
    };
    let longest = named(255);
    let accepted = shake_hands_with(&longest, SocketType::Router).0;
    assert_eq!(accepted.unwrap().identity, [b'n'; 255]);

    let too_long = named(256);
    let refused = shake_hands_with(&too_long, SocketType::Router).0;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "frame refused: the name of a socket is of 256 bytes, above the limit of 255"
    );

    let mut stream = ScriptedPeer {
        from_peer: &longest,
        to_peer: Vec::new(),
    };
    let refusal = shake_hands_as(&mut stream, SocketType::Router, &[b'n'; 256]).unwrap_err();
    assert!(matches!(
        refusal,
        ReadFrameError::Refused(ZmtpError::IdentityTooLong { size_bytes: 256 })
    ));
    assert_eq!(stream.to_peer, b"");
}

/// A `READY` in the long form, with more properties than one byte can size.
#[test]
fn neutral_a_long_answer_is_read_whole() {
    let body = ready_with(&[
        property(b"X-Anything", &[0; 300]),
        property(b"Socket-Type", b"SUB"),
    ]);
    let mut from_peer = greeting().to_vec();
    write_frame(&mut from_peer, FrameKind::Command, &body);

    let (outcome, stream) = shake_hands_with(&from_peer, SocketType::Pub);

    assert_eq!(outcome.unwrap().socket_type, SocketType::Sub);
    assert_eq!(stream.from_peer, b"");
}

#[test]
fn breaking_a_message_instead_of_the_answer_is_refused() {
    let from_peer = [greeting().as_slice(), b"\x00\x05READY"].concat();

    let (outcome, _stream) = shake_hands_with(&from_peer, SocketType::Pub);

    let refusal = outcome.unwrap_err();
    assert!(
        matches!(
            refusal,
            ReadFrameError::Refused(ZmtpError::UnexpectedCommand)
        ),
        "{refusal}"
    );
}

/// An answer above 64 KiB is refused on its size: the peer sent nothing of its body.
#[test]
fn breaking_an_answer_too_large_is_refused_before_its_body() {
    let mut from_peer = greeting().to_vec();
    from_peer.push(0x06);
    from_peer.extend_from_slice(&65_537_u64.to_be_bytes());

    let (outcome, _stream) = shake_hands_with(&from_peer, SocketType::Pub);

    let refusal = outcome.unwrap_err();
    let too_large = ZmtpError::FrameTooLarge {
        size_bytes: 65_537,
        max_body_bytes: 65_536,
    };
    assert!(
        matches!(&refusal, ReadFrameError::Refused(error) if *error == too_large),
        "{refusal}"
    );
}

/// A peer that leaves, wherever it stops, is told from one that refuses.
#[test]
fn breaking_a_peer_that_leaves_during_the_handshake_ends_it() {
    let from_peer = [greeting().as_slice(), &ready_command(SocketType::Sub)].concat();
    for cut_bytes in 0..from_peer.len() {
        let (outcome, _stream) = shake_hands_with(&from_peer[..cut_bytes], SocketType::Pub);
        let error = outcome.unwrap_err();
        assert!(
            matches!(&error, ReadFrameError::Stream(cause) if cause.kind() == io::ErrorKind::UnexpectedEof),
            "cut after {cut_bytes} bytes: {error}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any body gives a verdict: nothing a peer sends stops the program.
    #[test]
    fn derived_any_body_gets_a_verdict(
        properties in prop::collection::vec(any::<u8>(), 0..60),
        is_ready in any::<bool>(),
    ) {
        let name: &[u8] = if is_ready { b"\x05READY" } else { b"" };
        let body = [name, properties.as_slice()].concat();

        if let Ok(peer_type) = check_peer_ready(&body, SocketType::Pub) {
            assert!(SocketType::Pub.talks_to(peer_type));
        }
    }
}
