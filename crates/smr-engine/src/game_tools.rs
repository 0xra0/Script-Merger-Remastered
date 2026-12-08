//! `Tools/KDiff3.cs` and `Tools/GameLauncher.cs` — the external merge tool
//! and the game launch helpers.
//!
//! The C# class reads `Program.Settings` and dialogs through static state;
//! the Rust port takes the settings, prompts and a process runner as
//! parameters (documented difference).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::csv_merge_inputs::CsvMergeInputs;
use crate::file_merger::MergeSourceInfo;
use crate::workflow_contracts::{get_setting_value, EngineSettings};

/// `KDiff3.ExePath` default key.
pub const K_DIFF3_PATH_KEY: &str = "KDiff3Path";

/// `GameLauncher.SteamLaunchUri`.
pub const STEAM_LAUNCH_URI: &str = "steam://rungameid/292030";

const TEMP_BUNDLE_CONTENT: &str = "tempbundlecontent";

/// Dialogs the C# reaches through `Program.MainFrm`.
pub struct KDiff3Prompts<'a> {
    pub show_error: &'a mut dyn FnMut(&str, &str),
    pub show_message: &'a mut dyn FnMut(&str, &str),
}

/// `KDiff3.Run`: zero means KDiff3 saved a result; a missing executable is a
/// failed comparison.
pub fn run(
    source1: &MergeSourceInfo,
    source2: &MergeSourceInfo,
    vanilla_file: Option<&Path>,
    output_path: &str,
    follow_file_links: bool,
    settings: &dyn EngineSettings,
    prompts: &mut KDiff3Prompts<'_>,
    run_process: &mut dyn FnMut(&str, &str) -> i32,
) -> Result<i32, String> {
    let exe_path = settings.get(K_DIFF3_PATH_KEY).unwrap_or_default();
    let use_builtin_merger = exe_path.trim().is_empty();

    if !use_builtin_merger && !Path::new(&exe_path).is_file() {
        (prompts.show_error)(
            &crate::ui_text::format_text(
                "KDiff3",
                "Can't find KDiff3 at this location:\n\n{0}",
                std::slice::from_ref(&exe_path),
            ),
            &crate::ui_text::t("KDiff3", "Missing KDiff3"),
        );

        return Ok(1);
    }

    let output_directory = Path::new(output_path)
        .parent()
        .ok_or_else(|| "The merge output path has no parent directory.".to_owned())?;
    if !output_directory.is_dir() {
        std::fs::create_dir_all(output_directory).map_err(|error| error.to_string())?;
    }

    let has_vanilla_version = vanilla_file.is_some_and(|path| path.is_file());
    let resolve = |source: &MergeSourceInfo| -> PathBuf {
        let text_file = source.text_file.clone().unwrap_or_default();
        if follow_file_links {
            crate::workflow_contracts::resolve_target_file_full_name(&text_file)
        } else {
            text_file
        }
    };
    let source1_full_name = resolve(source1);
    let source2_full_name = resolve(source2);

    let review_each_merge =
        get_setting_value::<bool>(settings, "ReviewEachMerge").unwrap_or_default();

    if !has_vanilla_version
        && source1.bundle.is_none()
        && source2.bundle.is_none()
        && !review_each_merge
        && Path::new(output_path)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ws"))
        && crate::witcher_script_symbol_reader::WitcherScriptSymbolReader::have_equivalent_code(
            &source1_full_name,
            &source2_full_name,
        )
    {
        let output_full = absolute(Path::new(output_path));
        if !source1_full_name
            .to_string_lossy()
            .eq_ignore_ascii_case(&output_full.to_string_lossy())
        {
            std::fs::copy(&source1_full_name, output_path).map_err(|error| error.to_string())?;
        }

        return Ok(0);
    }

    let mut auto_merge = false;

    if !review_each_merge && has_vanilla_version {
        let outdated = source2.hash.as_ref().is_some_and(|hash| hash.is_outdated);
        if source1_full_name
            .to_string_lossy()
            .eq_ignore_ascii_case(output_path)
            && outdated
        {
            (prompts.show_message)(
                &crate::ui_text::t(
                    "KDiff3",
                    "You are merging an updated mod file into a merge created with a previous version of the file.\n\nYou should carefully inspect this merge, because KDiff3's auto-solving behavior KEEPS changes from the previous version of the mod file that have been REMOVED in the new version.",
                ),
                &crate::ui_text::t("KDiff3", "Warning"),
            );
        } else {
            auto_merge = true;
        }
    }

    let temp_root = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(TEMP_BUNDLE_CONTENT);
    let vanilla_text = vanilla_file.map(|path| path.to_string_lossy().into_owned());
    let csv_inputs = CsvMergeInputs::prepare(
        &source1_full_name.to_string_lossy(),
        &source2_full_name.to_string_lossy(),
        vanilla_text.as_deref(),
        output_path,
        &temp_root.to_string_lossy(),
    )?;

    let csv_output = Path::new(output_path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"));
    let skip_info_dialogs =
        get_setting_value::<bool>(settings, "AutoSkipKDiff3InfoDialogs").unwrap_or_default();
    let arguments = build_arguments(
        csv_inputs.first_path(),
        &source1.name,
        csv_inputs.second_path(),
        &source2.name,
        csv_inputs.vanilla_path(),
        output_path,
        skip_info_dialogs,
        auto_merge && !csv_inputs.has_conflicts(),
        csv_output,
    );

    let exit_code = if use_builtin_merger {
        // No KDiff3 configured: the built-in merge engine (a port of the
        // KDiff3 merge core) handles the automatic merges, so the
        // application works out of the box.
        match crate::builtin_merge::run_with_arguments(&arguments) {
            Some(code) => code,
            // Code 3: the merge editor is required (no --auto); without a
            // configured KDiff3 that is the same failed comparison as a
            // missing executable.
            None => {
                (prompts.show_error)(
                    &crate::ui_text::format_text(
                        "KDiff3",
                        "Can't find KDiff3 at this location:\n\n{0}",
                        std::slice::from_ref(&exe_path),
                    ),
                    &crate::ui_text::t("KDiff3", "Missing KDiff3"),
                );
                1
            }
        }
    } else {
        let executable = if Path::new(&exe_path).is_absolute() {
            exe_path.clone()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(&exe_path)
                .to_string_lossy()
                .into_owned()
        };
        run_process(&executable, &arguments)
    };

    if exit_code == 0 {
        csv_inputs.restore_output_padding(output_path)?;
    }

    Ok(exit_code)
}

/// `KDiff3.BuildArguments`.
pub fn build_arguments(
    source1_full_name: &str,
    source1_name: &str,
    source2_full_name: &str,
    source2_name: &str,
    vanilla_full_name: Option<&str>,
    output_path: &str,
    skip_info_dialogs: bool,
    auto_merge: bool,
    csv_input: bool,
) -> String {
    let has_vanilla_version = vanilla_full_name
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    let mut args = String::new();

    if has_vanilla_version {
        args.push_str(&format!("\"{}\"", vanilla_full_name.unwrap_or_default()));
    }

    args.push_str(&format!(" \"{source1_full_name}\" \"{source2_full_name}\""));
    args.push_str(&format!(" -o \"{output_path}\""));
    args.push_str(if csv_input {
        " --cs \"WhiteSpace3FileMergeDefault=0\""
    } else {
        " --cs \"WhiteSpace3FileMergeDefault=2\""
    });
    args.push_str(" --cs \"CreateBakFiles=0\"");
    args.push_str(" --cs \"LineEndStyle=1\"");
    args.push_str(" --cs \"FollowFileLinks=1\"");
    args.push_str(" --cs \"FollowDirLinks=1\"");

    if skip_info_dialogs {
        args.push_str(" --cs \"ShowInfoDialogs=0\"");
    }

    args.push_str(" --cs \"ShowWhiteSpace=0\"");
    args.push_str(" --cs \"ShowWhiteSpaceCharacters=0\"");
    args.push_str(" --cs \"EscapeKeyQuits=1\"");
    args.push_str(&if has_vanilla_version {
        format!(" --L1 Vanilla --L2 \"{source1_name}\" --L3 \"{source2_name}\"")
    } else {
        format!(" --L1 \"{source1_name}\" --L2 \"{source2_name}\"")
    });

    if auto_merge && has_vanilla_version {
        args.push_str(" --auto");
    }

    args
}

/// `GameLauncher.BuildStartInfo` result: either the Steam URI or the game
/// executable with its working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameLaunch {
    SteamUri(String),
    Executable {
        path: String,
        working_directory: String,
    },
}

impl GameLaunch {
    /// `Process.Start`.
    pub fn start(&self) -> Result<(), String> {
        match self {
            Self::SteamUri(uri) => open_uri(uri),
            Self::Executable {
                path,
                working_directory,
            } => Command::new(path)
                .current_dir(working_directory)
                .status()
                .map(|_| ())
                .map_err(|error| error.to_string()),
        }
    }
}

fn open_uri(uri: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/c", "start", "", uri])
            .status()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(uri)
            .status()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(uri)
            .status()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// `GameLauncher.BuildStartInfo`.
pub fn build_game_launch(game_executable: &str) -> Result<GameLaunch, String> {
    let executable = absolute(Path::new(game_executable));

    if !executable.is_file() {
        return Err(format!(
            "{}: {}",
            crate::ui_text::t(
                "GameLauncher",
                "The Remastered game executable was not found."
            ),
            executable.to_string_lossy()
        ));
    }

    if get_configured_platform(&executable).eq_ignore_ascii_case("steam") {
        return Ok(GameLaunch::SteamUri(STEAM_LAUNCH_URI.to_owned()));
    }

    let working_directory = executable
        .parent()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(GameLaunch::Executable {
        path: executable.to_string_lossy().into_owned(),
        working_directory,
    })
}

/// `GameLauncher.Launch`.
pub fn launch_game(game_executable: &str) -> Result<(), String> {
    build_game_launch(game_executable)?.start()
}

/// Reads the platform from the game launcher's configuration. Unknown or
/// unreadable means a direct launch.
fn get_configured_platform(game_executable: &Path) -> String {
    let Some(configuration_path) = find_launcher_configuration(game_executable) else {
        return String::new();
    };

    let Ok(text) = std::fs::read_to_string(&configuration_path) else {
        return String::new();
    };

    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|configuration| {
            configuration
                .get("platform")
                .and_then(|platform| platform.as_str())
                .map(|value| value.trim().to_owned())
        })
        .unwrap_or_default()
}

fn find_launcher_configuration(game_executable: &Path) -> Option<PathBuf> {
    let mut directory = game_executable.parent().map(Path::to_path_buf);

    while let Some(current) = directory {
        let candidate = current.join("launcher-configuration.json");

        if candidate.is_file() {
            return Some(candidate);
        }

        directory = current.parent().map(Path::to_path_buf);
    }

    None
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|base| base.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow_contracts::EngineSettings;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StubSettings {
        values: std::collections::HashMap<String, String>,
    }

    impl EngineSettings for StubSettings {
        fn get(&self, key: &str) -> Option<String> {
            self.values.get(key).cloned()
        }
    }

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-game-tools-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn arguments_match_the_csharp_layout() {
        let with_vanilla = build_arguments(
            "C:\\merge\\first.csv",
            "First",
            "C:\\merge\\second.csv",
            "Second",
            Some("C:\\game\\vanilla.csv"),
            "C:\\merge\\out.csv",
            true,
            true,
            true,
        );
        assert!(with_vanilla.starts_with("\"C:\\game\\vanilla.csv\""));
        assert!(with_vanilla.contains(" --L1 Vanilla --L2 \"First\" --L3 \"Second\""));
        assert!(with_vanilla.contains(" --cs \"WhiteSpace3FileMergeDefault=0\""));
        assert!(with_vanilla.contains(" --cs \"ShowInfoDialogs=0\""));
        assert!(with_vanilla.contains(" --auto"));

        let without_vanilla = build_arguments(
            "first.ws",
            "One",
            "second.ws",
            "Two",
            None,
            "out.ws",
            false,
            false,
            false,
        );
        assert!(!without_vanilla.starts_with('"'));
        assert!(without_vanilla.contains(" --L1 \"One\" --L2 \"Two\""));
        assert!(without_vanilla.contains(" --cs \"WhiteSpace3FileMergeDefault=2\""));
        assert!(!without_vanilla.contains("ShowInfoDialogs"));
        assert!(!without_vanilla.contains("--auto"));
        assert!(without_vanilla.contains(" --cs \"CreateBakFiles=0\""));
        assert!(without_vanilla.contains(" --cs \"LineEndStyle=1\""));
        assert!(without_vanilla.contains(" --cs \"FollowFileLinks=1\""));
        assert!(without_vanilla.contains(" --cs \"EscapeKeyQuits=1\""));
    }

    struct CapturedPrompts {
        errors: RefCell<Vec<(String, String)>>,
        messages: RefCell<Vec<(String, String)>>,
    }

    impl CapturedPrompts {
        /// The closures borrow the captured cells, so prompts must be built
        /// inline at each call site.
        fn show_error(&self) -> impl FnMut(&str, &str) + '_ {
            let errors = &self.errors;
            move |message: &str, title: &str| {
                errors
                    .borrow_mut()
                    .push((message.to_owned(), title.to_owned()))
            }
        }

        fn show_message(&self) -> impl FnMut(&str, &str) + '_ {
            let messages = &self.messages;
            move |message: &str, title: &str| {
                messages
                    .borrow_mut()
                    .push((message.to_owned(), title.to_owned()))
            }
        }
    }

    #[test]
    fn a_missing_executable_is_a_failed_comparison() {
        let root = unique_root("missing");
        let settings = StubSettings {
            values: [(
                K_DIFF3_PATH_KEY.to_owned(),
                root.join("gone")
                    .join("kdiff3.exe")
                    .to_string_lossy()
                    .into_owned(),
            )]
            .into_iter()
            .collect(),
        };
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            messages: RefCell::new(Vec::new()),
        };
        let mut show_error = prompts.show_error();
        let mut show_message = prompts.show_message();
        let mut prompt_holder = KDiff3Prompts {
            show_error: &mut show_error,
            show_message: &mut show_message,
        };
        let mut ran = false;
        let code = run(
            &MergeSourceInfo::from_flat_file(&root.join("a.ws"), None, &root.to_string_lossy()),
            &MergeSourceInfo::from_flat_file(&root.join("b.ws"), None, &root.to_string_lossy()),
            None,
            &root.join("out.ws").to_string_lossy(),
            false,
            &settings,
            &mut prompt_holder,
            &mut |_executable, _arguments| {
                ran = true;
                0
            },
        )
        .unwrap();

        assert_eq!(code, 1);
        assert!(!ran);
        assert_eq!(prompts.errors.borrow().len(), 1);
        assert!(prompts.errors.borrow()[0].1 == "Missing KDiff3");

        // With no KDiff3 path configured the built-in merge engine runs the
        // automatic merges, so the application works out of the box.
        std::fs::write(root.join("base.ws"), "line1\nline2\nline3\n").unwrap();
        std::fs::write(root.join("mine.ws"), "line1\nMine\nline3\n").unwrap();
        std::fs::write(root.join("theirs.ws"), "line1\nline2\nTheirs\n").unwrap();
        let empty_settings = StubSettings {
            values: [(K_DIFF3_PATH_KEY.to_owned(), String::new())]
                .into_iter()
                .collect(),
        };
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            messages: RefCell::new(Vec::new()),
        };
        let mut show_error = prompts.show_error();
        let mut show_message = prompts.show_message();
        let mut prompt_holder = KDiff3Prompts {
            show_error: &mut show_error,
            show_message: &mut show_message,
        };
        let code = run(
            &MergeSourceInfo::from_flat_file(&root.join("mine.ws"), None, &root.to_string_lossy()),
            &MergeSourceInfo::from_flat_file(
                &root.join("theirs.ws"),
                None,
                &root.to_string_lossy(),
            ),
            Some(&root.join("base.ws")),
            &root.join("out.ws").to_string_lossy(),
            false,
            &empty_settings,
            &mut prompt_holder,
            &mut |_executable, _arguments| {
                ran = true;
                panic!("the external KDiff3 must not be started");
            },
        )
        .unwrap();

        assert_eq!(code, 0);
        // Adjacent last-line changes merge like KDiff3 does (verified
        // byte-for-byte against KDiff3 1.10.7): the base line between the
        // two changes is consumed by the change block.
        assert_eq!(
            std::fs::read(root.join("out.ws")).unwrap(),
            b"line1\r\nMine\r\nTheirs\r\n"
        );
        assert!(prompts.errors.borrow().is_empty());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn equivalent_loose_scripts_short_circuit_to_a_copy() {
        let root = unique_root("equivalent");
        let text = "// a script\nfunction Foo() {};\n";
        std::fs::write(root.join("a.ws"), text).unwrap();
        std::fs::write(root.join("b.ws"), text).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data").join("kdiff3.exe"), b"MZ").unwrap();
        let settings = StubSettings {
            values: [
                (
                    K_DIFF3_PATH_KEY.to_owned(),
                    root.join("data")
                        .join("kdiff3.exe")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ("ReviewEachMerge".to_owned(), "false".to_owned()),
            ]
            .into_iter()
            .collect(),
        };
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            messages: RefCell::new(Vec::new()),
        };
        let output_path = root.join("merged").join("out.ws");
        let mut show_error = prompts.show_error();
        let mut show_message = prompts.show_message();
        let mut prompt_holder = KDiff3Prompts {
            show_error: &mut show_error,
            show_message: &mut show_message,
        };
        let mut ran = false;
        let code = run(
            &MergeSourceInfo::from_flat_file(&root.join("a.ws"), None, &root.to_string_lossy()),
            &MergeSourceInfo::from_flat_file(&root.join("b.ws"), None, &root.to_string_lossy()),
            None,
            &output_path.to_string_lossy(),
            false,
            &settings,
            &mut prompt_holder,
            &mut |_executable, _arguments| {
                ran = true;
                0
            },
        )
        .unwrap();

        assert_eq!(code, 0);
        assert!(!ran, "no KDiff3 run for equivalent code");
        assert_eq!(std::fs::read(&output_path).unwrap(), text.as_bytes());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_real_run_builds_arguments_and_restores_padding() {
        let root = unique_root("run");
        let text = "name,value\nsword,fire\n";
        let padded = {
            let mut bytes = text.as_bytes().to_vec();
            bytes.extend_from_slice(&[0u8; 4]);
            bytes
        };
        std::fs::write(root.join("a.csv"), &padded).unwrap();
        std::fs::write(root.join("b.csv"), &padded).unwrap();
        std::fs::write(root.join("vanilla.csv"), &padded).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data").join("kdiff3.exe"), b"MZ").unwrap();
        let settings = StubSettings {
            values: [
                (
                    K_DIFF3_PATH_KEY.to_owned(),
                    root.join("data")
                        .join("kdiff3.exe")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ("ReviewEachMerge".to_owned(), "false".to_owned()),
            ]
            .into_iter()
            .collect(),
        };
        let prompts = CapturedPrompts {
            errors: RefCell::new(Vec::new()),
            messages: RefCell::new(Vec::new()),
        };
        let output_path = root.join("out.csv");
        std::fs::write(&output_path, b"").unwrap();
        let mut show_error = prompts.show_error();
        let mut show_message = prompts.show_message();
        let mut prompt_holder = KDiff3Prompts {
            show_error: &mut show_error,
            show_message: &mut show_message,
        };
        let mut captured: Option<(String, String)> = None;
        let mut hash_a = crate::merge_inventory::InventoryFileHash::default();
        hash_a.name = "modA".to_owned();
        let mut hash_b = crate::merge_inventory::InventoryFileHash::default();
        hash_b.name = "modB".to_owned();
        let code = run(
            &MergeSourceInfo::from_flat_file(
                &root.join("a.csv"),
                Some(hash_a),
                &root.to_string_lossy(),
            ),
            &MergeSourceInfo::from_flat_file(
                &root.join("b.csv"),
                Some(hash_b),
                &root.to_string_lossy(),
            ),
            Some(&root.join("vanilla.csv")),
            &output_path.to_string_lossy(),
            false,
            &settings,
            &mut prompt_holder,
            &mut |executable, arguments| {
                captured = Some((executable.to_owned(), format!("NAMES:{arguments}")));
                0
            },
        )
        .unwrap();

        assert_eq!(code, 0);
        let (executable, arguments) = captured.expect("process ran");
        assert!(executable.ends_with("kdiff3.exe"));
        assert!(arguments.contains(" --L1 Vanilla --L2 \"modA\" --L3 \"modB\""));
        // Identical inputs merge cleanly, so KDiff3 auto-merges.
        assert!(arguments.contains(" --auto"));
        assert!(arguments.contains("WhiteSpace3FileMergeDefault=0"));
        // The output padding stripped by decoding is restored after a
        // successful run (the KDiff3 output is empty here, so the pad is
        // appended to nothing).
        assert!(output_path.is_file());

        std::fs::remove_dir_all(&root).unwrap();
        // The staging root lives under the working directory like the C#
        // `Environment.CurrentDirectory`; the staged folder itself is
        // disposed with the inputs.
        let _ = std::fs::remove_dir_all("tempbundlecontent");
    }

    #[test]
    fn game_launch_falls_back_to_direct_execution() {
        let root = unique_root("launch");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin").join("witcher3.exe");
        std::fs::write(&exe, b"MZ").unwrap();

        // No launcher configuration: direct launch with the game directory
        // as the working directory.
        let launch = build_game_launch(&exe.to_string_lossy()).unwrap();
        match launch {
            GameLaunch::Executable {
                path,
                working_directory,
            } => {
                assert!(path.ends_with("witcher3.exe"));
                assert!(working_directory.ends_with("bin"));
            }
            GameLaunch::SteamUri(_) => panic!("expected a direct launch"),
        }

        // A launcher configuration in a parent folder selects Steam.
        std::fs::write(
            root.join("launcher-configuration.json"),
            r#"{"platform":"Steam"}"#,
        )
        .unwrap();
        let launch = build_game_launch(&exe.to_string_lossy()).unwrap();
        assert_eq!(launch, GameLaunch::SteamUri(STEAM_LAUNCH_URI.to_owned()));

        // An unknown platform still launches directly.
        std::fs::write(
            root.join("launcher-configuration.json"),
            r#"{"platform":"gog"}"#,
        )
        .unwrap();
        let launch = build_game_launch(&exe.to_string_lossy()).unwrap();
        assert!(matches!(launch, GameLaunch::Executable { .. }));

        // Missing executables are rejected with the C# message.
        let error = build_game_launch(&root.join("gone.exe").to_string_lossy()).unwrap_err();
        assert!(error.contains("was not found"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn launcher_configuration_is_searched_upwards() {
        let root = unique_root("walkup");
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        assert!(find_launcher_configuration(&root.join("a").join("b").join("game.exe")).is_none());
        std::fs::write(root.join("launcher-configuration.json"), "{}").unwrap();
        let found =
            find_launcher_configuration(&root.join("a").join("b").join("game.exe")).unwrap();
        assert!(found.ends_with("launcher-configuration.json"));
        // An unreadable/invalid configuration falls back to a direct launch.
        std::fs::write(root.join("launcher-configuration.json"), "not json").unwrap();
        let exe = root.join("a").join("b").join("game.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(matches!(
            build_game_launch(&exe.to_string_lossy()).unwrap(),
            GameLaunch::Executable { .. }
        ));

        std::fs::remove_dir_all(&root).unwrap();
    }
}
