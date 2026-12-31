// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The two sides of each line of `benches/comparison.rs` read the same parts.

#[path = "../benches/support/operations.rs"]
mod operations;

/// Topic, body, sequence number.
const PARTS_PER_MESSAGE: usize = 3;

#[test]
fn derived_both_measured_readers_give_the_same_parts() {
    for (message_count, body_bytes) in [(1_000, 32), (1_000, 1 << 10), (10, 1 << 20)] {
        let stream: &'static [u8] = operations::publisher_stream(message_count, body_bytes).leak();
        let mut ours: Vec<Vec<u8>> = Vec::new();
        let mut kept: Vec<Vec<u8>> = Vec::new();
        let mut theirs: Vec<Vec<u8>> = Vec::new();

        operations::read_with_ours(stream, |part| ours.push(part.to_vec()));
        operations::read_with_ours_to_keep(stream, |part| kept.push(part.to_vec()));
        operations::read_with_zeromq(stream, |part| theirs.push(part.to_vec()));

        assert_eq!(ours.len(), PARTS_PER_MESSAGE * message_count);
        assert!(
            ours == theirs && kept == theirs,
            "{message_count} messages of {body_bytes} bytes"
        );
    }
}
