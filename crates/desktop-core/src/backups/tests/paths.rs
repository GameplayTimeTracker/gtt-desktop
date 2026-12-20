//! The path rules of a snapshot's relative paths (cloud.md § Snapshots), as the desktop relies on
//! them: the shared rules of [`protocol::saves`], which the desktop uses alone (ADR 0067). The
//! walk and the restore tests show where they apply.

use protocol::saves::{
    PathProblem, SNAPSHOT_PATH_MAX_BYTES, path_conflict_key, validate_snapshot_path,
};

#[track_caller]
fn refused(path: &str, problem: PathProblem) {
    assert_eq!(validate_snapshot_path(path), Err(problem), "{path:?}");
}

#[test]
fn plain_paths_pass() {
    for path in [
        "save.dat",
        "slot 1/save.dat",
        "a/b/c/d.sav",
        ".hidden",
        "a/.config",
        "con-fig.txt",
        "CONSOLE",
        "COM10",
        "LPT00.txt",
        "comma.txt",
        "nul_file",
        "auxiliary",
        "Ünïcödé/セーブ.dat",
        "😀 save",
        "a..b",
        "x .y",
    ] {
        assert_eq!(validate_snapshot_path(path), Ok(()), "{path:?}");
    }
}

#[test]
fn empty_and_absolute_paths_are_refused() {
    refused("", PathProblem::Empty);
    refused("/save.dat", PathProblem::Absolute);
    refused("/", PathProblem::Absolute);
}

#[test]
fn empty_segments_are_refused() {
    refused("a//b", PathProblem::EmptySegment);
    refused("a/", PathProblem::EmptySegment);
    refused("a/b/", PathProblem::EmptySegment);
}

#[test]
fn dot_segments_are_refused() {
    for path in ["..", "../x", "a/../b", "a/..", ".", "a/./b"] {
        refused(path, PathProblem::DotSegment);
    }
}

/// Look-alikes that a Windows "best-fit" conversion turns into a traversal (ADR 0066).
#[test]
fn look_alike_traversals_are_refused() {
    for path in [
        "\u{ff0e}\u{ff0e}",
        "a\u{ff0f}..\u{ff0f}b",
        "\u{ff41}\u{ff1a}b",
        "x/\u{2024}",
    ] {
        refused(path, PathProblem::LookAlikeTraversal);
    }
    assert_eq!(
        validate_snapshot_path("\u{30bb}\u{30fc}\u{30d6}\u{ff0f}1.sav"),
        Ok(())
    );
}

#[test]
fn a_trailing_dot_or_space_is_refused_in_every_segment() {
    refused("x.", PathProblem::TrailingDotOrSpace);
    refused("x ", PathProblem::TrailingDotOrSpace);
    refused("folder./x", PathProblem::TrailingDotOrSpace);
    refused("folder /x", PathProblem::TrailingDotOrSpace);
    refused("a/b...", PathProblem::TrailingDotOrSpace);
}

#[test]
fn backslashes_and_colons_are_refused() {
    refused(r"a\b", PathProblem::Backslash);
    refused(r"\\server\share", PathProblem::Backslash);
    refused("a:b", PathProblem::Colon);
    refused("C:/x", PathProblem::Colon);
    refused("save.dat:stream", PathProblem::Colon);
    refused("c:", PathProblem::Colon);
}

#[test]
fn nul_and_control_characters_are_refused() {
    refused("a\0b", PathProblem::Control);
    refused("a\nb", PathProblem::Control);
    refused("a\rb", PathProblem::Control);
    refused("a\tb", PathProblem::Control);
    refused("a\u{1b}[31m", PathProblem::Control);
    refused("a\u{7f}", PathProblem::Control);
    refused("a\u{85}", PathProblem::Control);
}

#[test]
fn device_names_are_refused_with_or_without_an_extension_in_any_case() {
    for name in [
        "CON",
        "con",
        "Con",
        "PRN",
        "AUX",
        "NUL",
        "COM1",
        "com9",
        "LPT1",
        "lpt9",
        "CON.txt",
        "con.tar.gz",
        "aux.",
        "NUL.sav",
        "COM1.log",
        "LPT3.dat",
        "CON .txt",
        "CONIN$",
        "conout$",
        "COM\u{b9}",
        "lpt\u{b2}.x",
        "COM\u{b3}",
    ] {
        // `aux.` also ends in a dot; whichever rule comes first, it is refused.
        assert!(validate_snapshot_path(name).is_err(), "{name:?}");
        assert!(
            validate_snapshot_path(&format!("saves/{name}")).is_err(),
            "{name:?}"
        );
        assert!(
            validate_snapshot_path(&format!("{name}/save.dat")).is_err(),
            "{name:?}"
        );
    }
    refused("CON.txt", PathProblem::DeviceName);
    refused("saves/nul", PathProblem::DeviceName);
}

/// Microsoft lists COM0 and LPT0 as reserved; cloud.md does not. The shared rules refuse them
/// since gtt-common 0.2.2 (ADR 0067).
#[test]
fn com0_and_lpt0_are_device_names() {
    for name in ["COM0", "com0.sav", "LPT0", "lpt0.txt", "saves/LPT0/x"] {
        refused(name, PathProblem::DeviceName);
    }
}

/// Windows cannot store `< > " | ? *` in a name: a snapshot made on Linux could not restore.
#[test]
fn characters_that_windows_cannot_store_are_refused() {
    for name in [
        "a<b",
        "a>b",
        "say \"hi\"",
        "a|b",
        "what?",
        "*.sav",
        "saves/x?/y",
    ] {
        refused(name, PathProblem::ReservedCharacter);
    }
    assert_eq!(validate_snapshot_path("a&b (1)[2]{3}#'!%.sav"), Ok(()));
}

#[test]
fn the_length_limit_is_1024_bytes() {
    let longest = "a".repeat(SNAPSHOT_PATH_MAX_BYTES);
    assert_eq!(validate_snapshot_path(&longest), Ok(()));
    refused(&format!("{longest}b"), PathProblem::TooLong);
    // Bytes, not characters: 512 two-byte characters fit, one more does not.
    let wide = "é".repeat(SNAPSHOT_PATH_MAX_BYTES / 2);
    assert_eq!(validate_snapshot_path(&wide), Ok(()));
    refused(&format!("{wide}é"), PathProblem::TooLong);
}

/// Two paths clash when their keys are equal, or when one key is a folder of the other: case and
/// Unicode normalization do not count.
#[test]
fn conflict_keys_fold_case_and_normalization() {
    assert_eq!(path_conflict_key("Save/SLOT.dat"), "save/slot.dat");
    assert_eq!(
        path_conflict_key("caf\u{e9}.sav"),
        path_conflict_key("CAFE\u{301}.sav")
    );
    assert_ne!(path_conflict_key("save-2/x"), path_conflict_key("save/x"));
}
