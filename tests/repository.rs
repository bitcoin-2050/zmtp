// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! What the repository promises beyond its code: every source file names its author and its
//! license, and the fuzz targets, a Cargo workspace of their own, follow the same rules as
//! the crate.

use std::fs;
use std::path::{Path, PathBuf};

/// The first two lines of every source file.
const SOURCE_HEADER: &str = "\
// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0
";

/// Where the sources are; what a build writes is elsewhere.
const SOURCE_DIRECTORIES: [&str; 5] = ["src", "tests", "benches", "examples", "fuzz/fuzz_targets"];

fn crate_path(relative_path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative_path)
}

fn crate_file(relative_path: &str) -> String {
    fs::read_to_string(crate_path(relative_path)).unwrap()
}

/// Every `.rs` file under `directory`, however deep; none when it does not exist.
fn rust_files_under(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if !directory.exists() {
        return files;
    }
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(rust_files_under(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

/// The lines of one `[section]` of a TOML file, comments and blank lines left out.
fn toml_section_lines(toml_text: &str, section_header: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut is_inside_section = false;
    for line in toml_text.lines() {
        let trimmed = line.trim();
        let is_section_header = trimmed.starts_with('[') && trimmed.ends_with(']');
        if is_section_header {
            is_inside_section = trimmed == section_header;
            continue;
        }
        let is_meaningful = !trimmed.is_empty() && !trimmed.starts_with('#');
        if is_inside_section && is_meaningful {
            lines.push(trimmed.to_owned());
        }
    }
    lines
}

/// No C library, no runtime, no other crate: the README says so.
#[test]
fn derived_the_crate_asks_for_no_other() {
    let manifest = crate_file("Cargo.toml");
    assert_eq!(toml_section_lines(&manifest, "[dependencies]"), [""; 0]);
    assert_eq!(manifest.matches("dependencies]").count(), 2, "{manifest}");
    assert_ne!(toml_section_lines(&manifest, "[dev-dependencies]").len(), 0);
}

#[test]
fn derived_every_source_file_names_its_author_and_its_license() {
    let mut file_count = 0;
    for directory in SOURCE_DIRECTORIES {
        for path in rust_files_under(&crate_path(directory)) {
            let source = fs::read_to_string(&path).unwrap();
            assert!(source.starts_with(SOURCE_HEADER), "{}", path.display());
            file_count += 1;
        }
    }
    assert_ne!(file_count, 0);
}

#[test]
fn derived_the_fuzz_targets_are_under_the_lints_of_the_crate() {
    let crate_manifest = crate_file("Cargo.toml");
    let fuzz_manifest = crate_file("fuzz/Cargo.toml");
    for section_header in ["[lints.rust]", "[lints.clippy]"] {
        let crate_lints = toml_section_lines(&crate_manifest, section_header);
        assert_ne!(crate_lints.len(), 0, "{section_header}");
        assert_eq!(
            toml_section_lines(&fuzz_manifest, section_header),
            crate_lints,
            "{section_header}"
        );
    }
}

/// `cargo deny check` runs in both workspaces, each with the policy beside its manifest.
#[test]
fn derived_the_fuzz_targets_have_the_dependency_policy_of_the_crate() {
    let crate_policy = crate_file("deny.toml");
    let fuzz_policy = crate_file("fuzz/deny.toml");
    for section_header in ["[graph]", "[advisories]", "[sources]"] {
        let crate_rules = toml_section_lines(&crate_policy, section_header);
        assert_ne!(crate_rules.len(), 0, "{section_header}");
        assert_eq!(
            toml_section_lines(&fuzz_policy, section_header),
            crate_rules,
            "{section_header}"
        );
    }
    // What one of the two meets twice is allowed there only: the rules are compared.
    let denials = |policy: &str| {
        let mut lines = toml_section_lines(policy, "[bans]");
        lines.retain(|line| line.ends_with("\"deny\""));
        lines
    };
    assert_ne!(denials(&crate_policy).len(), 0);
    assert_eq!(denials(&fuzz_policy), denials(&crate_policy));
}

/// A target its manifest does not declare is never built, and nothing says so.
#[test]
fn derived_every_fuzz_target_is_declared() {
    let manifest = crate_file("fuzz/Cargo.toml");
    for target in rust_files_under(&crate_path("fuzz/fuzz_targets")) {
        let file_name = target.file_name().unwrap().to_str().unwrap();
        let declaration = format!("path = \"fuzz_targets/{file_name}\"");
        assert!(manifest.contains(&declaration), "{file_name}");
    }
}
