// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! This crate against `zeromq`, on one thread: `cargo bench --bench comparison`, under a
//! minute.

#![expect(
    clippy::unwrap_used,
    reason = "a benchmark whose fixed input does not read must stop, not measure nothing"
)]

#[path = "support/alternated.rs"]
mod alternated;
#[path = "support/operations.rs"]
mod operations;

use std::hint::black_box;

use alternated::{compare, print_table_header};

fn main() {
    print_table_header();
    compare_reading("Read 1,000 messages of 32 bytes", 1_000, 32);
    compare_reading("Read 1,000 messages of 1 KiB", 1_000, 1 << 10);
    compare_reading("Read 10 messages of 1 MiB", 10, 1 << 20);
}

fn compare_reading(operation: &str, message_count: usize, body_bytes: usize) {
    // Leaked once per line: the other reader only takes a stream that lives for ever.
    let stream: &'static [u8] = operations::publisher_stream(message_count, body_bytes).leak();
    compare(
        operation,
        || operations::read_with_ours(black_box(stream), take_part),
        "zeromq",
        || operations::read_with_zeromq(black_box(stream), take_part),
    );
    compare(
        &format!("{operation}, to keep them"),
        || operations::read_with_ours_to_keep(black_box(stream), take_part),
        "zeromq",
        || operations::read_with_zeromq(black_box(stream), take_part),
    );
}

/// What a caller does at least: look at the part, and let it go.
fn take_part(part: &[u8]) {
    black_box(part);
}
