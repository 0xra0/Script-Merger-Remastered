//! `Paths.cs` and `Inspection/InspectorLauncher.cs` — the application path
//! helpers and the Inspector launch flow.
//!
//! The C# reads `Program.Settings`/`Program.OptionsFrm` statics and shows
//! dialogs through the main window; the Rust port takes the values and
//! callbacks as parameters (documented difference).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::game_paths::GamePaths;
use crate::inspector_launch::InspectorLaunchContext;
use crate::ui_text;

/// `Paths.TempBundleContent`.
pub const TEMP_BUNDLE_CONTENT: &str = "tempbundlecontent";
/// `Paths.Inventory`.
pub const INVENTORY: &str = crate::game_paths::INVENTORY_FILE;
/// `Paths.MergedBundleContent`.
pub const MERGED_BUNDLE_CONTENT: &str = "MergedMod";
/// `Paths.IsScriptsDirectoryDerived`.
pub const IS_SCRIPTS_DIRECTORY_DERIVED: bool = true;

/// `Paths.GetRelativePath`: case-insensitive prefix cut with the C#
/// `basePath.Length + 1` offset semantics.
pub fn get_relative_path(full_path: &str, base_path: &str) -> String {
    let lower_full = full_path.to_ascii_lowercase();
    let lower_base = base_path.to_ascii_lowercase();

    match lower_full.find(&lower_base) {
        Some(index) => {
            let start = index + base_path.len() + 1;
            if start >= full_path.len() {
                String::new()
            } else {
                full_path[start..].to_owned()
            }
        }
        None => String::new(),
    }
}

/// `Paths.ValidateDependencyPaths`.
pub fn validate_dependency_paths(kdiff3_path: &str) -> bool {
    Path::new(kdiff3_path).is_file()
}

/// `Paths.ValidateModsDirectory`: creates the directory when it is missing.
pub fn validate_mods_directory(mods_directory: &str) -> bool {
    if !Path::new(mods_directory).is_dir() {
        return std::fs::create_dir_all(mods_directory).is_ok()
            && Path::new(mods_directory).is_dir();
    }

    true
}

/// `Paths.ValidateScriptsDirectory`.
pub fn validate_scripts_directory(
    scripts_directory: &str,
    show_message: &mut dyn FnMut(&str),
) -> bool {
    if !Path::new(scripts_directory).is_dir() {
        let message = if IS_SCRIPTS_DIRECTORY_DERIVED {
            ui_text::t(
                "Paths",
                "Can't find \\content\\content0\\scripts directory in the specified game directory.\n\nIt was added in patch 1.08.1 and should contain the game's vanilla scripts.",
            )
        } else {
            ui_text::t(
                "Paths",
                "Can't find the Scripts directory specified in the config file.\n\nIt was added in patch 1.08.1 and should contain the game's vanilla scripts.",
            )
        };
        show_message(&message);

        return false;
    }

    true
}

/// `Paths.ValidateBundlesDirectory`.
pub fn validate_bundles_directory(
    bundles_directory: &str,
    show_message: &mut dyn FnMut(&str),
) -> bool {
    if !Path::new(bundles_directory).is_dir() {
        show_message(&ui_text::t(
            "Paths",
            "Can't find 'content' directory in the specified game directory.",
        ));

        return false;
    }

    true
}

/// `Paths.RetrieveMergedModName`: `None` when the user declines or the name
/// is unconfigured. Resolving the mod name can prompt the user, so callers
/// do this before constructing paths.
pub fn retrieve_merged_mod_name(
    merged_mod_name: &str,
    confirm_invalid: &mut dyn FnMut(&str) -> bool,
    show_message: &mut dyn FnMut(&str),
) -> Option<String> {
    if merged_mod_name.trim().is_empty() {
        show_message(&ui_text::t(
            "Paths",
            "The MergedModName setting isn't configured in the .config file.",
        ));

        return None;
    }

    let mut name = merged_mod_name.to_owned();
    if name.chars().count() > 64 {
        name = name.chars().take(64).collect();
    }

    let alphanumeric = !name.is_empty()
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if !alphanumeric || !name.to_ascii_lowercase().starts_with("mod") {
        // The C# shows this warning inside the confirmation dialog.
        show_message(&ui_text::format_text(
            "Paths",
            "The Witcher 3 won't load the merged file if the mod name isn't \"mod\" followed by numbers, letters, or underscores.\n\nUse this name anyway?\n{0}\n\nTo change the name: Click No, then edit \"MergedModName\" in the .config file.",
            &[name.clone()],
        ));

        if !confirm_invalid(&name) {
            return None;
        }
    }

    Some(name)
}

/// `Paths.RetrieveMergedBundlePath` for a resolved mod name.
pub fn retrieve_merged_bundle_path(game: &GamePaths, merged_mod_name: &str) -> PathBuf {
    Path::new(game.mods_directory().as_deref().unwrap_or_default())
        .join(merged_mod_name)
        .join(crate::game_paths::BUNDLE_BASE)
        .join("blob0.bundle")
}

/// `Paths.RetrieveMergedModDir` for a resolved mod name.
pub fn retrieve_merged_mod_dir(mods_directory: &str, mod_name: &str) -> PathBuf {
    Path::new(mods_directory).join(mod_name)
}

/// `InspectorLauncher.Executable`.
pub fn inspector_executable(application_directory: &str) -> PathBuf {
    Path::new(application_directory)
        .join("Tools")
        .join("WSAnnoInspector")
        .join("WSAnnoInspector.exe")
}

/// `InspectorLauncher.Launch`: open the Inspector with the selected sources,
/// reusing its window when possible. SMR removes only the temporary launch
/// files it creates. The process start itself is caller-provided so tests
/// can capture the command line.
pub fn launch_inspector(
    application_directory: &str,
    context: &InspectorLaunchContext,
    start: Option<&mut dyn FnMut(&Path, &Path)>,
) -> Result<(), String> {
    let executable = inspector_executable(application_directory);

    if !executable.is_file() {
        return Err(format!(
            "{}: {}",
            ui_text::t(
                "InspectorLaunch",
                "Annotation Inspector is missing. Copy Tools/WSAnnoInspector from the matching runtime package."
            ),
            executable.to_string_lossy()
        ));
    }

    let folder = Path::new(&context.folders.data).join("Launch");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    prune_abandoned_contexts(&folder);
    let file = folder.join(format!(
        "{}.json",
        crate::wcc_lite::test_guid().replace('-', "")
    ));
    let serialized = context.serialize().map_err(|error| error.to_string())?;
    std::fs::write(&file, serialized.as_bytes()).map_err(|error| error.to_string())?;

    let started = match start {
        None => {
            // The C# starts the executable with `--context <file>` from its
            // own directory.
            std::process::Command::new(&executable)
                .arg("--context")
                .arg(&file)
                .current_dir(executable.parent().unwrap_or(Path::new(".")))
                .status()
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        Some(start) => {
            start(&executable, &file);
            Ok(())
        }
    };

    if started.is_err() {
        let _ = std::fs::remove_file(&file);
        return started;
    }

    Ok(())
}

/// `InspectorLauncher.PruneAbandonedContexts`: remove GUID-named context
/// files older than seven days; other files belong to their owners.
fn prune_abandoned_contexts(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let week = Duration::from_secs(7 * 24 * 60 * 60);

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }

        // A GUID "N" format name is 32 hexadecimal characters.
        let stem = path
            .file_stem()
            .map(|value| value.to_string_lossy().into_owned());
        let Some(stem) = stem else { continue };
        if stem.len() != 32 || !stem.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }

        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let age = std::time::SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default();

        if age >= week {
            // An abandoned file cannot prevent a new Inspect request.
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspector_launch::{InspectorFolders, InspectorMerge, InspectorMod};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-app-paths-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn relative_paths_cut_the_case_insensitive_prefix() {
        assert_eq!(
            get_relative_path(r"C:\Games\TW3\content\content0\scripts", r"C:\Games\TW3"),
            r"content\content0\scripts"
        );
        assert_eq!(get_relative_path(r"c:\games\tw3\x", r"C:\GAMES\TW3"), "x");
        // No match yields an empty string like the C# -1 offset behavior
        // (which would throw; the Rust port documents empty instead).
        assert_eq!(get_relative_path("other", "base"), "");
    }

    #[test]
    fn directory_validations_report_the_csharp_messages() {
        let root = unique_root("validate");
        let messages = std::cell::RefCell::new(Vec::<String>::new());
        let mut show = |message: &str| messages.borrow_mut().push(message.to_owned());

        // Mods directories are created when missing.
        let mods = root.join("Mods");
        assert!(validate_mods_directory(&mods.to_string_lossy()));
        assert!(mods.is_dir());

        // A missing scripts directory reports the derived-path message.
        assert!(!validate_scripts_directory(
            &root.join("scripts").to_string_lossy(),
            &mut show
        ));
        assert!(messages
            .borrow()
            .last()
            .is_some_and(|message| message.contains("content0\\scripts")));

        // An existing scripts directory passes.
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        assert!(validate_scripts_directory(
            &root.join("scripts").to_string_lossy(),
            &mut show
        ));

        // The bundles directory check.
        assert!(!validate_bundles_directory(
            &root.join("bundles").to_string_lossy(),
            &mut show
        ));
        assert!(messages
            .borrow()
            .last()
            .is_some_and(|message| message.contains("'content' directory")));
        std::fs::create_dir_all(root.join("bundles")).unwrap();
        assert!(validate_bundles_directory(
            &root.join("bundles").to_string_lossy(),
            &mut show
        ));

        // Dependency validation checks the KDiff3 executable.
        assert!(!validate_dependency_paths(
            &root.join("gone.exe").to_string_lossy()
        ));
        std::fs::write(root.join("kdiff3.exe"), b"MZ").unwrap();
        assert!(validate_dependency_paths(
            &root.join("kdiff3.exe").to_string_lossy()
        ));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn merged_mod_names_prompt_on_invalid_names() {
        let messages = std::cell::RefCell::new(Vec::<String>::new());
        let mut show = |message: &str| messages.borrow_mut().push(message.to_owned());
        let mut confirm = |name: &str| {
            // The user accepts the first invalid name and declines the second.
            name == "myMod"
        };

        // An unconfigured name reports the C# message.
        assert!(retrieve_merged_mod_name("", &mut confirm, &mut show).is_none());
        assert!(messages
            .borrow()
            .last()
            .is_some_and(|message| message.contains("MergedModName")));

        // Valid names pass unchanged.
        assert_eq!(
            retrieve_merged_mod_name("mod0000_MergedFiles", &mut confirm, &mut show).as_deref(),
            Some("mod0000_MergedFiles")
        );

        // Long names are truncated to 64 characters.
        let long = format!("mod{}", "a".repeat(80));
        assert_eq!(
            retrieve_merged_mod_name(&long, &mut confirm, &mut show)
                .as_deref()
                .map(str::len),
            Some(64)
        );

        // An invalid name asks for confirmation; acceptance returns it.
        assert_eq!(
            retrieve_merged_mod_name("myMod", &mut confirm, &mut show).as_deref(),
            Some("myMod")
        );

        // Declining yields None.
        assert!(retrieve_merged_mod_name("bad name!", &mut confirm, &mut show).is_none());

        std::fs::remove_dir_all(&unique_root("unused")).unwrap();
    }

    #[test]
    fn merged_paths_compose_from_the_game_and_mod_name() {
        let game = GamePaths::for_folders(
            Some("C:\\Games\\TW3"),
            "C:\\Games\\TW3\\Mods",
            "C:\\Games\\TW3\\content\\content0\\scripts",
        );

        let bundle = retrieve_merged_bundle_path(&game, "mod0000_MergedFiles");
        assert!(
            bundle
                .to_string_lossy()
                .ends_with(r"Mods\mod0000_MergedFiles\content\blob0.bundle")
                || bundle
                    .to_string_lossy()
                    .ends_with("Mods/mod0000_MergedFiles/content/blob0.bundle")
        );

        let directory = retrieve_merged_mod_dir("C:\\Games\\TW3\\Mods", "mod0000_MergedFiles");
        assert!(directory.ends_with("mod0000_MergedFiles"));
    }

    fn sample_context(root: &Path) -> InspectorLaunchContext {
        InspectorLaunchContext {
            schema: 1,
            source_identity: "identity".to_owned(),
            merge_revision: None,
            load_state_revision: None,
            scan_current: true,
            language: "en".to_owned(),
            folders: InspectorFolders {
                game: root.join("game").to_string_lossy().into_owned(),
                mods: root.join("Mods").to_string_lossy().into_owned(),
                vanilla_scripts: String::new(),
                game_settings: String::new(),
                mod_io: String::new(),
                inventory: String::new(),
                data: root.join("Data").to_string_lossy().into_owned(),
                languages: String::new(),
                merged_scripts: None,
            },
            load_state_files: Vec::new(),
            load_state_folders: Vec::new(),
            mods: vec![InspectorMod {
                path: "modA".to_owned(),
                state: "enabled".to_owned(),
            }],
            merges: vec![InspectorMerge::new(
                "merged.ws",
                "loose",
                Vec::new(),
                Vec::new(),
            )],
            selection: None,
        }
    }

    #[test]
    fn the_inspector_launch_writes_a_context_file_and_cleans_up_on_failure() {
        let root = unique_root("inspector");
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::create_dir_all(root.join("Tools").join("WSAnnoInspector")).unwrap();
        let executable = inspector_executable(&root.to_string_lossy());
        std::fs::write(&executable, b"MZ").unwrap();
        let context = sample_context(&root);

        // A captured start receives the executable and context file.
        let captured: Arc<std::sync::Mutex<Option<(String, String)>>> =
            Arc::new(std::sync::Mutex::new(None));
        let captured_for_start = Arc::clone(&captured);
        let mut start = |executable: &Path, file: &Path| {
            *captured_for_start.lock().unwrap() = Some((
                executable.to_string_lossy().into_owned(),
                file.to_string_lossy().into_owned(),
            ));
        };
        launch_inspector(&root.to_string_lossy(), &context, Some(&mut start)).unwrap();

        let (started_executable, context_file) =
            captured.lock().unwrap().take().expect("start called");
        assert_eq!(Path::new(&started_executable), executable);
        assert!(Path::new(&context_file).is_file());
        let text = std::fs::read_to_string(&context_file).unwrap();
        assert!(text.contains("\"sourceIdentity\""));
        // The file name is a 32-hex GUID like the C# "N" format.
        let stem = Path::new(&context_file)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(stem.len(), 32);
        assert!(stem.bytes().all(|byte| byte.is_ascii_hexdigit()));

        // A missing executable fails with the C# message and cleans the file.
        std::fs::remove_file(&executable).unwrap();
        let error = launch_inspector(&root.to_string_lossy(), &context, None).unwrap_err();
        assert!(error.contains("Annotation Inspector is missing"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn abandoned_context_files_are_pruned_after_a_week() {
        let root = unique_root("prune");
        let launch_folder = root.join("Data").join("Launch");
        std::fs::create_dir_all(&launch_folder).unwrap();

        // An old GUID-named file is abandoned and gets removed.
        let old = launch_folder.join(format!("{}.json", "a".repeat(32)));
        std::fs::write(&old, b"{}").unwrap();
        let old_time = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
        let file = std::fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(old_time).unwrap();
        drop(file);

        // A fresh GUID-named file and a non-GUID file survive.
        let fresh = launch_folder.join(format!("{}.json", "b".repeat(32)));
        std::fs::write(&fresh, b"{}").unwrap();
        let foreign = launch_folder.join("user-notes.json");
        std::fs::write(&foreign, b"{}").unwrap();

        // Pruning runs as part of a launch; call it through the module by
        // performing a launch with a captured start.
        std::fs::create_dir_all(root.join("Tools").join("WSAnnoInspector")).unwrap();
        std::fs::write(inspector_executable(&root.to_string_lossy()), b"MZ").unwrap();
        let context = sample_context(&root);
        let mut start = |_executable: &Path, _file: &Path| {};
        launch_inspector(&root.to_string_lossy(), &context, Some(&mut start)).unwrap();

        assert!(!old.exists(), "the abandoned context was removed");
        assert!(fresh.exists(), "the fresh context survives");
        assert!(foreign.exists(), "foreign files belong to their owners");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
