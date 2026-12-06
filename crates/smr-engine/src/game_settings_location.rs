//! Game settings folder resolution.
//!
//! This is the Rust counterpart of `GameContent/GameSettingsLocation.cs`.

use std::path::Path;

/// `GameSettingsLocation.Resolve`.
///
/// A configured path wins after trimming; otherwise the game settings live in
/// `The Witcher 3` inside the user's documents folder. An empty documents
/// path yields an empty location, matching the C# fallback.
pub fn resolve(configured_path: Option<&str>, documents_path: Option<&str>) -> String {
    match configured_path {
        Some(configured) if !configured.trim().is_empty() => configured.trim().to_owned(),
        _ => match documents_path {
            Some(documents) if !documents.trim().is_empty() => Path::new(documents)
                .join("The Witcher 3")
                .to_string_lossy()
                .into_owned(),
            _ => String::new(),
        },
    }
}

/// `GameSettingsLocation.DirectoryPath`.
pub fn directory_path(configured_path: Option<&str>, documents_path: Option<&str>) -> String {
    resolve(configured_path, documents_path)
}

/// `GameSettingsLocation.FilePath`.
pub fn file_path(
    configured_path: Option<&str>,
    documents_path: Option<&str>,
    name: &str,
) -> String {
    let directory = directory_path(configured_path, documents_path);

    if directory.trim().is_empty() {
        return String::new();
    }

    Path::new(&directory)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_paths_win_over_the_documents_folder() {
        assert_eq!(
            resolve(Some(r" D:\GameSettings "), Some(r"C:\Users\me\Documents")),
            r"D:\GameSettings"
        );
        assert_eq!(
            resolve(None, Some(r"C:\Users\me\Documents")).replace('\\', "/"),
            r"C:/Users/me/Documents/The Witcher 3"
        );
        assert_eq!(
            resolve(Some("  "), Some(r"C:\Users\me\Documents")).replace('\\', "/"),
            r"C:/Users/me/Documents/The Witcher 3"
        );
        assert_eq!(resolve(None, None), "");
        assert_eq!(resolve(None, Some(" ")), "");
    }

    #[test]
    fn file_paths_join_the_resolved_directory() {
        assert_eq!(
            file_path(Some(r"D:\Settings"), None, "modioModsConfig.json").replace('\\', "/"),
            r"D:/Settings/modioModsConfig.json"
        );
        assert_eq!(file_path(None, None, "modioModsConfig.json"), "");
    }
}
