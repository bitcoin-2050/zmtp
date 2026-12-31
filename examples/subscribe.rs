// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Prints what a publisher sends, for example a Bitcoin node started with
//! `-zmqpubhashblock=tcp://127.0.0.1:28332`:
//!
//! ```sh
//! cargo run --example subscribe -- 127.0.0.1:28332 hashblock
//! ```

use std::error::Error;
use std::io::Write;
use std::net::TcpStream;

use bitcoin2050_zmtp::{FrameKind, FrameReader, SocketType, Subscription, shake_hands};

/// Enough for a whole block, the largest thing a node publishes.
const MAX_BODY_BYTES: usize = 4_000_000;

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let (Some(address), Some(topic)) = (arguments.next(), arguments.next()) else {
        return Err("usage: subscribe <address:port> <topic>".into());
    };

    let mut stream = TcpStream::connect(address)?;
    let publisher = shake_hands(&mut stream, SocketType::Sub)?;
    let subscription = Subscription::Subscribe(topic.into_bytes());
    stream.write_all(&subscription.encode(publisher.version))?;

    let mut reader = FrameReader::new(stream, MAX_BODY_BYTES);
    while let Some(frame) = reader.next_frame()? {
        let part = frame.body.escape_ascii();
        match frame.kind {
            FrameKind::MessagePart => print!("{part} "),
            FrameKind::LastMessagePart => println!("{part}"),
            FrameKind::Command => {}
        }
    }
    Ok(())
}
