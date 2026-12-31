// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! A write timeout on a real socket: what waits leaves later, once.

#![allow(
    clippy::unwrap_used,
    reason = "a failing unwrap is the test failure, with its location"
)]

use std::io::{ErrorKind, Read};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use bitcoin2050_timed_stream::TimedTcpStream;
use bitcoin2050_zmtp::{FrameReader, encode_message};

/// Both ends of a connection of this machine.
fn connected() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (theirs, _address) = listener.accept().unwrap();
    (ours, theirs)
}

/// A peer that reads `chunk_bytes` at a time, and rests after each `chunks_before_a_rest`; gives all that it heard.
fn listen_slowly(
    mut stream: TcpStream,
    chunk_bytes: usize,
    chunks_before_a_rest: usize,
    rest: Duration,
) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut heard = Vec::new();
        let mut chunk = vec![0; chunk_bytes];
        for chunk_number in 1_usize.. {
            let read_bytes = stream.read(&mut chunk).unwrap();
            if read_bytes == 0 {
                break;
            }
            heard.extend(chunk.iter().take(read_bytes));
            if chunk_number.is_multiple_of(chunks_before_a_rest) {
                thread::sleep(rest);
            }
        }
        heard
    })
}

/// Frames of many sizes, whose bytes say where they are: one that is missing, cut or there twice is seen.
fn numbered_frames(count: u32, largest_bytes: u32) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut position = 0_u32;
    for number in 0..count {
        let size_bytes = 1 + number.wrapping_mul(0x9e37_79b9) % largest_bytes;
        let mut part = Vec::new();
        while part.len() < usize::try_from(size_bytes).unwrap() {
            part.extend(position.to_le_bytes());
            position += 1;
        }
        frames.push(encode_message(&[&part]));
    }
    frames
}

/// Sends the frames, each one again after a timeout, as the documentation of `send` says; gives the number of timeouts.
fn send_all(reader: &mut FrameReader<TimedTcpStream>, frames: &[Vec<u8>]) -> usize {
    let mut timeout_count = 0;
    let nothing_more = Vec::new();
    for frame in frames.iter().chain([&nothing_more]) {
        while let Err(error) = reader.send(frame) {
            assert_eq!(error.kind(), ErrorKind::TimedOut);
            timeout_count += 1;
        }
    }
    timeout_count
}

/// The peer rests longer than the timeout, again and again: it hears each frame once, whole, in its order.
#[test]
fn derived_whatever_the_timeouts_cut_the_peer_hears_each_frame_once() {
    let mut timeout_count = 0;
    for (count, largest_bytes) in [(30, 3_000_000), (60, 200_000), (100, 70_000)] {
        let (ours, theirs) = connected();
        let peer = listen_slowly(theirs, 300_000, 5, Duration::from_millis(20));
        let mut stream = TimedTcpStream::new(ours);
        stream.set_write_timeout(Some(Duration::from_millis(1)));
        let mut reader = FrameReader::new(stream, 1024);
        let frames = numbered_frames(count, largest_bytes);

        timeout_count += send_all(&mut reader, &frames);

        drop(reader);
        let heard = peer.join().unwrap();
        let said = frames.concat();
        assert!(heard == said, "{} bytes of {}", heard.len(), said.len());
    }
    assert!(timeout_count > 0, "nothing was cut");
}
