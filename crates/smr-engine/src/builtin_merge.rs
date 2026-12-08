//! Bridge from the engine's kdiff3 command line to the built-in merge core.

/// Run the built-in merge for a kdiff3 argument string. Returns `None` when
/// the merge needs the interactive KDiff3 editor (no `--auto`), which the
/// engine reports like a missing executable.
pub fn run_with_arguments(arguments: &str) -> Option<i32> {
    let parsed = smr_kdiff3::parse_arguments(arguments).ok()?;
    let code = smr_kdiff3::run_parsed(&parsed);
    if code == 3 {
        None
    } else {
        Some(code)
    }
}
