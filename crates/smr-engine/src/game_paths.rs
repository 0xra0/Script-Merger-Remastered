//! Resolved game installation folders.
//!
//! This is the Rust counterpart of `GameContent/GamePaths.cs`. Paths are
//! resolved on access so later game selections take effect, matching the C#
//! accessor behavior. All joins use Windows separators because the original
//! code runs against Windows layouts and the port contract preserves the
//! original path shape.

use std::path::Path;

/// `GamePaths.VanillaScriptBase`.
pub const VANILLA_SCRIPT_BASE: &str = r"content\content0\scripts";
/// `GamePaths.BundleBase`.
pub const BUNDLE_BASE: &str = "content";
/// `GamePaths.ModScriptBase`.
pub const MOD_SCRIPT_BASE: &str = r"content\scripts";
/// `GamePaths.InventoryFile`.
pub const INVENTORY_FILE: &str = "MergeInventory.xml";

/// Resolve a child directory of `parent` by name, tolerating case
/// differences on case-sensitive filesystems.
///
/// The original application runs on Windows, where `Path.Combine` plus
/// directory lookups treat `DLC` and `dlc` as the same folder. Linux
/// installations (for example Proton prefixes) frequently use lowercase
/// names, so this shim performs the case-insensitive lookup the Windows
/// behavior implies. When no case-insensitive match exists, `None` is
/// returned and the caller falls back to the exact-name path.
pub fn resolve_child_directory(parent: &str, name: &str) -> Option<String> {
    let exact = Path::new(parent).join(name);
    if exact.is_dir() {
        return Some(exact.to_string_lossy().into_owned());
    }

    let Ok(entries) = std::fs::read_dir(parent) else {
        return None;
    };

    entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .find(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
        })
        .map(|entry| entry.path().to_string_lossy().into_owned())
}

/// `GamePaths.ModScriptBase` as built by C# `Path.Combine`, which uses the
/// platform separator. The Windows-shaped constants above are kept for
/// stored-path semantics such as inventory records.
pub fn mod_script_base() -> String {
    Path::new("content")
        .join("scripts")
        .to_string_lossy()
        .into_owned()
}

/// `GamePaths.VanillaScriptBase` with the same platform behavior.
pub fn vanilla_script_base() -> String {
    Path::new("content")
        .join("content0")
        .join("scripts")
        .to_string_lossy()
        .into_owned()
}

/// The folder locations used by scans, merges and the inventory.
///
/// The C# class resolves paths through a `Func<string?>` game-directory
/// callback so a later selection updates every consumer. The Rust port stores
/// the current values directly; callers that observe a new selection rebuild
/// the instance. Accessors that would throw a `NullReferenceException` in C#
/// when no game directory is selected return `None` instead.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamePaths {
    game_directory: Option<String>,
    configured_mods_directory: Option<String>,
    explicit_scripts_directory: Option<String>,
}

impl GamePaths {
    /// `GamePaths.ForFolders`: supplies vanilla scripts outside a game
    /// installation, used by tests and tools.
    pub fn for_folders(
        game_directory: Option<&str>,
        mods_directory: &str,
        scripts_directory: &str,
    ) -> Self {
        Self {
            game_directory: game_directory.map(str::to_owned),
            configured_mods_directory: Some(mods_directory.to_owned()),
            explicit_scripts_directory: Some(scripts_directory.to_owned()),
        }
    }

    /// `GamePaths.ForModsDirectory`: only a Mods folder; the game directory
    /// remains unset.
    pub fn for_mods_directory(mods_directory: &str) -> Self {
        Self {
            game_directory: None,
            configured_mods_directory: Some(mods_directory.to_owned()),
            explicit_scripts_directory: None,
        }
    }

    pub fn from_parts(
        game_directory: Option<&str>,
        configured_mods_directory: Option<&str>,
        explicit_scripts_directory: Option<&str>,
    ) -> Self {
        Self {
            game_directory: game_directory.map(str::to_owned),
            configured_mods_directory: configured_mods_directory.map(str::to_owned),
            explicit_scripts_directory: explicit_scripts_directory.map(str::to_owned),
        }
    }

    pub fn game_directory(&self) -> Option<&str> {
        self.game_directory.as_deref()
    }

    /// Whether `ModsDirectory` is derived from the game directory because no
    /// configured directory exists.
    pub fn is_mods_directory_derived(&self) -> bool {
        match &self.configured_mods_directory {
            None => true,
            Some(value) => value.trim().is_empty(),
        }
    }

    /// The active Mods directory, or `None` when neither a configured
    /// directory nor a game directory is available.
    pub fn mods_directory(&self) -> Option<String> {
        if self.is_mods_directory_derived() {
            self.game_directory().map(|game| {
                resolve_child_directory(game, "Mods")
                    .unwrap_or_else(|| Path::new(game).join("Mods").to_string_lossy().into_owned())
            })
        } else {
            self.configured_mods_directory.clone()
        }
    }

    /// The vanilla scripts directory.
    pub fn scripts_directory(&self) -> Option<String> {
        match &self.explicit_scripts_directory {
            Some(explicit) => Some(explicit.clone()),
            None => self.game_directory().map(|game| {
                resolve_child_directory(game, "content")
                    .map(|content| {
                        Path::new(&content)
                            .join("content0")
                            .join("scripts")
                            .to_string_lossy()
                            .into_owned()
                    })
                    .unwrap_or_else(|| {
                        Path::new(game)
                            .join(VANILLA_SCRIPT_BASE)
                            .to_string_lossy()
                            .into_owned()
                    })
            }),
        }
    }

    /// `ScriptsDirectoryIfSelected`: the scripts directory only when it can
    /// be resolved right now.
    pub fn scripts_directory_if_selected(&self) -> Option<String> {
        match &self.explicit_scripts_directory {
            Some(explicit) => Some(explicit.clone()),
            None => {
                if self.game_directory.is_none() {
                    None
                } else {
                    self.scripts_directory()
                }
            }
        }
    }

    pub fn dlc_directory(&self) -> Option<String> {
        self.game_directory().map(|game| {
            resolve_child_directory(game, "DLC")
                .unwrap_or_else(|| Path::new(game).join("DLC").to_string_lossy().into_owned())
        })
    }

    pub fn bundles_directory(&self) -> Option<String> {
        self.game_directory().map(|game| {
            Path::new(game)
                .join(BUNDLE_BASE)
                .to_string_lossy()
                .into_owned()
        })
    }

    /// `EnsureModsDirectory`: creates the Mods directory when it is missing.
    pub fn ensure_mods_directory(&self) -> std::io::Result<String> {
        let mods = self.mods_directory().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no mods directory")
        })?;

        if !Path::new(&mods).exists() {
            std::fs::create_dir_all(&mods)?;
        }

        Ok(mods)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_mods_directory_requires_a_game_directory() {
        let paths = GamePaths::for_mods_directory(r"C:\Mods");
        assert!(!paths.is_mods_directory_derived());
        assert_eq!(paths.mods_directory().as_deref(), Some(r"C:\Mods"));

        let paths = GamePaths::for_folders(Some(r"C:\Game"), "", r"C:\Scripts");
        assert!(paths.is_mods_directory_derived());
        assert_eq!(
            paths.mods_directory().unwrap().replace('\\', "/"),
            r"C:/Game/Mods"
        );
    }

    #[test]
    fn derived_mods_directory_is_unavailable_without_a_game_selection() {
        let paths = GamePaths::from_parts(None, None, None);
        assert!(paths.is_mods_directory_derived());
        assert_eq!(paths.mods_directory(), None);
        assert_eq!(paths.scripts_directory(), None);
        assert_eq!(paths.scripts_directory_if_selected(), None);
        assert_eq!(paths.dlc_directory(), None);
        assert_eq!(paths.bundles_directory(), None);
    }

    #[test]
    fn explicit_scripts_directory_wins_and_is_reported_without_a_game() {
        let paths = GamePaths::from_parts(None, Some(r"C:\Mods"), Some(r"C:\Vanilla"));
        assert_eq!(paths.scripts_directory().as_deref(), Some(r"C:\Vanilla"));
        assert_eq!(
            paths.scripts_directory_if_selected().as_deref(),
            Some(r"C:\Vanilla")
        );

        let paths = GamePaths::from_parts(Some(r"C:\Game"), Some(r"C:\Mods"), None);
        assert_eq!(
            paths.scripts_directory().unwrap().replace('\\', "/"),
            r"C:/Game/content/content0/scripts"
        );
        assert_eq!(
            paths.dlc_directory().unwrap().replace('\\', "/"),
            r"C:/Game/DLC"
        );
        assert_eq!(
            paths.bundles_directory().unwrap().replace('\\', "/"),
            r"C:/Game/content"
        );
    }

    #[test]
    fn ensure_mods_directory_creates_the_folder() {
        let base = std::env::temp_dir().join(format!("smr-game-paths-{}", std::process::id()));
        let mods = base.join("Mods");
        let _ = std::fs::remove_dir_all(&base);

        let paths = GamePaths::for_mods_directory(mods.to_str().unwrap());
        paths.ensure_mods_directory().unwrap();
        assert!(mods.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
