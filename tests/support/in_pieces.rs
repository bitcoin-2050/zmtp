// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! A connection that gives its bytes as a network may: in pieces of any size, with waits that end in between.

use std::io::{self, Read, Write};

/// Gives the bytes in pieces of these sizes, over and over, with a timeout before each; keeps what is written to it.
pub(crate) struct InPieces {
    left: Vec<u8>,
    piece_sizes: Vec<usize>,
    read_count: usize,
    pub(crate) sent: Vec<u8>,
}

impl InPieces {
    pub(crate) fn new(bytes: Vec<u8>, piece_sizes: Vec<usize>) -> InPieces {
        InPieces {
            left: bytes,
            piece_sizes,
            read_count: 0,
            sent: Vec::new(),
        }
    }
}

impl Read for InPieces {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.read_count += 1;
        if self.read_count % 2 == 1 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let place = self.read_count / 2 % self.piece_sizes.len();
        let size = self.piece_sizes.get(place).copied().unwrap();
        let count = size.min(buffer.len()).min(self.left.len());
        for (target, byte) in buffer.iter_mut().zip(self.left.drain(..count)) {
            *target = byte;
        }
        Ok(count)
    }
}

impl Write for InPieces {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sent.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
