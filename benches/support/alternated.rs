// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Times two ways of doing the same work, in turn, and prints a line of a Markdown table.
//!
//! Each side runs for a second, three times, one after the other: a machine that slows down
//! slows both. The median of the three passes is kept.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// How long one pass of one side lasts, about.
const PASS_DURATION: Duration = Duration::from_secs(1);
/// How long the runs that estimate the speed of a side last, at least.
const CALIBRATION_DURATION: Duration = Duration::from_millis(50);
/// Passes of each side.
const PASS_COUNT: usize = 3;

/// Prints the first lines of the table.
pub(crate) fn print_table_header() {
    println!("| Operation | This crate | Other | Unit |");
    println!("| --- | ---: | ---: | --- |");
}

/// Times `ours` and `theirs`, which must do the same work, and prints the line. What they
/// return is freed inside the measured time.
pub(crate) fn compare<Ours, Theirs>(
    operation: &str,
    mut ours: impl FnMut() -> Ours,
    their_name: &str,
    mut theirs: impl FnMut() -> Theirs,
) {
    let our_runs = runs_per_pass(&mut ours);
    let their_runs = runs_per_pass(&mut theirs);
    let mut our_seconds = [0.0; PASS_COUNT];
    let mut their_seconds = [0.0; PASS_COUNT];
    for (our_pass, their_pass) in our_seconds.iter_mut().zip(&mut their_seconds) {
        *our_pass = seconds_per_run(&mut ours, our_runs);
        *their_pass = seconds_per_run(&mut theirs, their_runs);
    }
    print_line(
        operation,
        median(our_seconds),
        their_name,
        median(their_seconds),
    );
}

/// Both times in the same unit, the one that suits ours.
fn print_line(operation: &str, our_seconds: f64, their_name: &str, their_seconds: f64) {
    let (unit, units_per_second) = if our_seconds < 1e-6 {
        ("ns", 1e9)
    } else if our_seconds < 1e-3 {
        ("µs", 1e6)
    } else {
        ("ms", 1e3)
    };
    let our_time = our_seconds * units_per_second;
    let their_time = their_seconds * units_per_second;
    println!("| {operation} | {our_time:.1} | {their_time:.1} ({their_name}) | {unit} |");
}

/// How many runs fill a pass, from runs doubled until they last long enough to be timed.
fn runs_per_pass<Output>(work: &mut impl FnMut() -> Output) -> u32 {
    let mut run_count = 1_u32;
    loop {
        let elapsed = time_of(work, run_count);
        if elapsed >= CALIBRATION_DURATION {
            let runs = u128::from(run_count) * PASS_DURATION.as_nanos() / elapsed.as_nanos();
            return u32::try_from(runs).unwrap_or(u32::MAX).max(1);
        }
        run_count = run_count.saturating_mul(2);
    }
}

fn seconds_per_run<Output>(work: &mut impl FnMut() -> Output, run_count: u32) -> f64 {
    time_of(work, run_count).as_secs_f64() / f64::from(run_count)
}

fn time_of<Output>(work: &mut impl FnMut() -> Output, run_count: u32) -> Duration {
    let started = Instant::now();
    for _ in 0..run_count {
        black_box(work());
    }
    started.elapsed()
}

fn median(mut passes: [f64; PASS_COUNT]) -> f64 {
    passes.sort_by(f64::total_cmp);
    passes[PASS_COUNT / 2]
}
