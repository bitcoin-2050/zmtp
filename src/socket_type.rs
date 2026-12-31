// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The types of socket, and which talk to which (ZMTP 3.x, "Socket Compatibility").

use std::fmt;

/// A type of ZeroMQ socket, named in the handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SocketType {
    /// Sends requests, one at a time. An empty part comes before the first part of each, and of each answer:
    /// without it, libzmq throws the message away, and says nothing.
    Req,
    /// Answers requests, one at a time, after an empty part, as for [`SocketType::Req`].
    Rep,
    /// Sends and receives freely, sharing its messages between its peers.
    Dealer,
    /// Sends to the peer it names.
    Router,
    /// Publishes to its subscribers.
    Pub,
    /// Publishes, and shows the subscriptions it receives.
    XPub,
    /// Subscribes to publishers.
    Sub,
    /// Subscribes with messages of its own.
    XSub,
    /// Hands tasks out.
    Push,
    /// Takes tasks in.
    Pull,
    /// Talks to one other socket like itself.
    Pair,
}

impl SocketType {
    /// Every type of ZMTP 3.1.
    pub const ALL: [SocketType; 11] = [
        SocketType::Req,
        SocketType::Rep,
        SocketType::Dealer,
        SocketType::Router,
        SocketType::Pub,
        SocketType::XPub,
        SocketType::Sub,
        SocketType::XSub,
        SocketType::Push,
        SocketType::Pull,
        SocketType::Pair,
    ];

    /// Its name on the wire.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            SocketType::Req => "REQ",
            SocketType::Rep => "REP",
            SocketType::Dealer => "DEALER",
            SocketType::Router => "ROUTER",
            SocketType::Pub => "PUB",
            SocketType::XPub => "XPUB",
            SocketType::Sub => "SUB",
            SocketType::XSub => "XSUB",
            SocketType::Push => "PUSH",
            SocketType::Pull => "PULL",
            SocketType::Pair => "PAIR",
        }
    }

    /// The type a peer names, `None` for a name ZMTP 3.1 does not define.
    #[must_use]
    pub fn from_name(name: &[u8]) -> Option<SocketType> {
        SocketType::ALL
            .into_iter()
            .find(|socket_type| socket_type.name().as_bytes() == name)
    }

    /// Whether a connection between the two types is allowed.
    #[must_use]
    pub fn talks_to(self, peer: SocketType) -> bool {
        self.allowed_peers().contains(&peer)
    }

    const fn allowed_peers(self) -> &'static [SocketType] {
        match self {
            SocketType::Req => &[SocketType::Rep, SocketType::Router],
            SocketType::Rep => &[SocketType::Req, SocketType::Dealer],
            SocketType::Dealer => &[SocketType::Rep, SocketType::Dealer, SocketType::Router],
            SocketType::Router => &[SocketType::Req, SocketType::Dealer, SocketType::Router],
            SocketType::Pub | SocketType::XPub => &[SocketType::Sub, SocketType::XSub],
            SocketType::Sub | SocketType::XSub => &[SocketType::Pub, SocketType::XPub],
            SocketType::Push => &[SocketType::Pull],
            SocketType::Pull => &[SocketType::Push],
            SocketType::Pair => &[SocketType::Pair],
        }
    }
}

impl fmt::Display for SocketType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}
