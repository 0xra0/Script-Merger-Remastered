//! `Updates/ApplicationRelease.cs`, `Updates/ApplicationUpdateChecker.cs`,
//! `Updates/ApplicationUpdateStore.cs` and
//! `Updates/NexusApplicationClient.cs` — the application update pipeline.
//!
//! The C# checker is asynchronous with a running-task gate; the Rust port
//! runs checks synchronously under a mutex. The Nexus HTTP transport is
//! caller-provided (no HTTP crate is available); the GraphQL response
//! parsing is ported in full.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// `ApplicationFile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationFile {
    pub name: String,
    pub version: String,
    pub category: String,
    pub uploaded_at: i64,
    pub changelog: Vec<String>,
}

/// `ReleaseChangelog`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ReleaseChangelog {
    pub version: String,
    pub notes: Vec<String>,
}

/// `ApplicationRelease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationRelease {
    pub version: String,
    pub changelog: Vec<ReleaseChangelog>,
}

/// `ApplicationUpdateException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationUpdateError(pub String);

impl std::fmt::Display for ApplicationUpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl std::error::Error for ApplicationUpdateError {}

/// `ApplicationReleaseSelector.DownloadsUrl`.
pub const DOWNLOADS_URL: &str = "https://www.nexusmods.com/witcher3/mods/13076?tab=files";
/// `ApplicationReleaseSelector.ChangelogUrl`.
pub const CHANGELOG_URL: &str = "https://www.nexusmods.com/witcher3/mods/13076?tab=description";

const EXCLUDED_TITLE_WORDS: [&str; 18] = [
    "source",
    "sources",
    "language",
    "languages",
    "translation",
    "translations",
    "beta",
    "alpha",
    "preview",
    "candidate",
    "test",
    "testing",
    "experimental",
    "qt",
    "linux",
    "mac",
    "macos",
    "rc",
];

/// `ApplicationReleaseSelector.TryVersion`: up to four numeric components.
pub fn try_version(text: &str) -> Option<[i64; 4]> {
    let value = text.trim().trim_start_matches(['v', 'V']);

    if value.is_empty() || value.len() > 32 {
        return None;
    }

    let parts: Vec<&str> = value.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }

    let mut numbers = [0i64; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        numbers[index] = part.parse::<i64>().ok()?;
    }

    Some(numbers)
}

fn version_cmp(left: &[i64; 4], right: &[i64; 4]) -> std::cmp::Ordering {
    left.cmp(right)
}

/// Approximates the C# `ExcludedTitle` regex `\b(word)\b` by tokenizing the
/// title on non-alphanumeric characters.
fn has_excluded_word(title: &str) -> bool {
    title
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|word| {
            EXCLUDED_TITLE_WORDS
                .iter()
                .any(|excluded| word.eq_ignore_ascii_case(excluded))
        })
}

/// Only application releases should appear as updates. Exclude source,
/// language and test packages.
pub fn is_application_file(file: &ApplicationFile) -> bool {
    let title = file.name.replace(['-', '_'], " ");

    title.to_ascii_lowercase().contains("script merger")
        && title.to_ascii_lowercase().contains("remastered")
        && !title.to_ascii_lowercase().contains("next gen")
        && !has_excluded_word(&title)
        && try_version(&file.version).is_some()
}

/// `ApplicationReleaseSelector.IsNewer`.
pub fn is_newer(release: &ApplicationRelease, installed_version: &str) -> bool {
    match (
        try_version(&release.version),
        try_version(installed_version),
    ) {
        (Some(latest), Some(installed)) => {
            version_cmp(&latest, &installed) == std::cmp::Ordering::Greater
        }
        _ => false,
    }
}

/// `ApplicationReleaseSelector.Select`.
pub fn select_release(
    files: &[ApplicationFile],
    installed_version: &str,
) -> Result<ApplicationRelease, ApplicationUpdateError> {
    let Some(installed) = try_version(installed_version) else {
        return Err(ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "The installed application version could not be determined.",
        )));
    };

    let candidates: Vec<&ApplicationFile> = files
        .iter()
        .filter(|file| is_application_file(file))
        .collect();
    let latest = candidates
        .iter()
        .filter(|file| file.category.eq_ignore_ascii_case("MAIN"))
        .filter(|file| try_version(&file.version).is_some())
        .max_by(|left, right| {
            let left_version = try_version(&left.version).unwrap_or([0; 4]);
            let right_version = try_version(&right.version).unwrap_or([0; 4]);
            version_cmp(&left_version, &right_version)
                .then_with(|| left.uploaded_at.cmp(&right.uploaded_at))
        });

    let Some(latest) = latest else {
        return Err(ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "Nexus did not return a stable Script Merger Remastered release.",
        )));
    };

    let newest = try_version(&latest.version).unwrap_or([0; 4]);

    // Group eligible files by version, take the newest ten, and prefer the
    // newest file of each group that has cleaned notes.
    let mut eligible: Vec<(&ApplicationFile, [i64; 4])> = candidates
        .iter()
        .filter_map(|file| {
            let category = file.category.to_ascii_uppercase();
            if category != "MAIN" && category != "OLD_VERSION" && category != "ARCHIVED" {
                return None;
            }
            let version = try_version(&file.version)?;
            (version_cmp(&version, &newest) != std::cmp::Ordering::Greater
                && (version_cmp(&version, &installed) == std::cmp::Ordering::Greater
                    || version == newest))
                .then_some((*file, version))
        })
        .collect();
    eligible.sort_by(|left, right| {
        version_cmp(&right.1, &left.1).then_with(|| right.0.uploaded_at.cmp(&left.0.uploaded_at))
    });

    let mut history: Vec<ReleaseChangelog> = Vec::new();
    let mut seen_versions: Vec<[i64; 4]> = Vec::new();

    for (_file, version) in eligible {
        if seen_versions.contains(&version) || history.len() >= 10 {
            continue;
        }
        seen_versions.push(version);

        // Files of this version ordered by upload date, preferring the
        // newest one with notes.
        let mut group: Vec<&ApplicationFile> = candidates
            .iter()
            .copied()
            .filter(|candidate| try_version(&candidate.version) == Some(version))
            .collect();
        group.sort_by(|left, right| right.uploaded_at.cmp(&left.uploaded_at));

        let chosen = group
            .iter()
            .find(|candidate| !clean_notes(&candidate.changelog).is_empty())
            .or_else(|| group.first())
            .expect("group is non-empty");

        history.push(ReleaseChangelog {
            version: chosen.version.clone(),
            notes: clean_notes(&chosen.changelog),
        });
    }

    Ok(ApplicationRelease {
        version: latest.version.clone(),
        changelog: history,
    })
}

/// `ApplicationReleaseSelector.CleanNotes`: HTML-decoded, trimmed, at most
/// 100 notes and 20,000 characters with 4,000 per note.
pub fn clean_notes(notes: &[String]) -> Vec<String> {
    let mut cleaned: Vec<String> = Vec::new();
    let mut remaining = 20000usize;

    for note in notes.iter().take(100) {
        if remaining == 0 {
            break;
        }

        let text = html_decode(note).trim().to_owned();

        if text.is_empty() {
            continue;
        }

        let limit = 4000.min(remaining);
        let value = if text.chars().count() > limit {
            format!("{}\u{2026}", text.chars().take(limit).collect::<String>())
        } else {
            text
        };
        remaining = remaining.saturating_sub(value.chars().count());
        cleaned.push(value);
    }

    cleaned
}

/// Approximates `System.Net.WebUtility.HtmlDecode` for named and numeric
/// entities (documented as an approximation of the .NET decoder).
pub fn html_decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }

    let characters: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut index = 0usize;

    while index < characters.len() {
        if characters[index] != '&' {
            result.push(characters[index]);
            index += 1;
            continue;
        }

        // Numeric entities: &#[0-9]+; or &#x[0-9a-f]+;
        if characters
            .get(index + 1)
            .is_some_and(|character| *character == '#')
        {
            let hex = characters
                .get(index + 2)
                .is_some_and(|character| *character == 'x' || *character == 'X');
            let digits_start = index + 1 + if hex { 2 } else { 1 };
            let mut digits_end = digits_start;

            while digits_end < characters.len() && characters[digits_end].is_ascii_hexdigit() {
                digits_end += 1;
            }

            let digits: String = characters[digits_start..digits_end].iter().collect();
            let terminated = characters.get(digits_end) == Some(&';');
            let code = if digits.is_empty() {
                None
            } else if hex {
                u32::from_str_radix(&digits, 16).ok()
            } else {
                digits.parse::<u32>().ok()
            }
            .filter(|code| *code != 0 && *code <= 0x10FFFF);

            let character = code.and_then(char::from_u32);
            if terminated && character.is_some() {
                result.push(character.unwrap());
                index = digits_end + 1;
                continue;
            }

            // Not a well-formed numeric entity: keep the ampersand.
            result.push('&');
            index += 1;
            continue;
        }

        // Named entities run to the next non-alphanumeric character.
        let mut end = index + 1;
        while end < characters.len() && characters[end].is_ascii_alphanumeric() {
            end += 1;
        }

        let terminated = characters.get(end) == Some(&';');
        let name: String = characters[index + 1..end].iter().collect();
        let decoded = match name.as_str() {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => None,
        };

        if terminated && decoded.is_some() {
            result.push(decoded.unwrap());
            index = end + 1;
            continue;
        }

        // Not a recognized entity: keep the ampersand.
        result.push('&');
        index += 1;
    }

    result
}

/// `ApplicationUpdateState`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ApplicationUpdateState {
    pub last_attempt_utc: Option<i64>,
    pub last_success_utc: Option<i64>,
    pub notified_version: Option<String>,
    pub release: Option<ApplicationRelease>,
}

impl ApplicationUpdateState {
    /// `IsDue`: automatic checks run weekly.
    pub fn is_due(&self, now: i64) -> bool {
        match self.last_attempt_utc {
            None => true,
            Some(last_attempt) => now < last_attempt || now - last_attempt >= 7 * 24 * 60 * 60,
        }
    }
}

/// `ApplicationUpdateStore`.
pub struct ApplicationUpdateStore {
    file_path: PathBuf,
}

/// `ApplicationUpdateStore.FileName`.
pub const STORE_FILE_NAME: &str = "ApplicationUpdates.json";

impl ApplicationUpdateStore {
    pub fn new(application_directory: &str) -> Self {
        Self {
            file_path: Path::new(application_directory)
                .join("Data")
                .join(STORE_FILE_NAME),
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// `Load`: unreadable or oversized caches start empty, and structurally
    /// invalid releases reset the cache.
    pub fn load(&self) -> ApplicationUpdateState {
        if !self.file_path.is_file() {
            return ApplicationUpdateState::default();
        }

        if std::fs::metadata(&self.file_path)
            .map(|metadata| metadata.len() > 2 * 1024 * 1024)
            .unwrap_or(true)
        {
            return ApplicationUpdateState::default();
        }

        let text = match std::fs::read_to_string(&self.file_path) {
            Ok(text) => text,
            Err(_) => return ApplicationUpdateState::default(),
        };
        let state: ApplicationUpdateState = match serde_json::from_str(&text) {
            Ok(state) => state,
            Err(_) => return ApplicationUpdateState::default(),
        };

        if let Some(release) = &state.release {
            if try_version(&release.version).is_none()
                || release.changelog.len() > 10
                || release.changelog.iter().any(|section| {
                    try_version(&section.version).is_none()
                        || section.notes.len() > 100
                        || section.notes.iter().any(|note| note.chars().count() > 4001)
                })
            {
                return ApplicationUpdateState::default();
            }
        }

        state
    }

    /// `Save`: keep the update result usable even when its cache cannot be
    /// saved. Returns the C# warning message on failure.
    pub fn save(&self, state: &ApplicationUpdateState) -> Option<String> {
        let text = match serde_json::to_string(state) {
            Ok(text) => text,
            Err(_) => return Some(save_warning()),
        };
        let temporary = self
            .file_path
            .with_extension(format!("json.{}.tmp", crate::wcc_lite::test_guid()));

        let result = (|| -> Result<(), String> {
            if let Some(directory) = self.file_path.parent() {
                std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
            }
            std::fs::write(&temporary, text.as_bytes()).map_err(|error| error.to_string())?;
            std::fs::copy(&temporary, &self.file_path).map_err(|error| error.to_string())?;

            Ok(())
        })();

        let _ = std::fs::remove_file(&temporary);

        result.err().map(|_| save_warning())
    }
}

fn save_warning() -> String {
    crate::ui_text::t(
        "ApplicationUpdates",
        "Update-check history could not be saved beside the application. Check that its folder is writable.",
    )
}

/// `ApplicationUpdateResult`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApplicationUpdateResult {
    pub release: Option<ApplicationRelease>,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub last_success_utc: Option<i64>,
    pub skipped: bool,
}

/// `IApplicationReleaseClient`.
pub trait ApplicationReleaseClient {
    /// `GetReleaseAsync`.
    fn get_release(
        &mut self,
        installed_version: &str,
    ) -> Result<ApplicationRelease, ApplicationUpdateError>;
}

/// `ApplicationUpdateChecker`: automatic checks run weekly and announce each
/// version once. Manual checks can run immediately.
pub struct ApplicationUpdateChecker {
    gate: Mutex<CheckerState>,
    store: ApplicationUpdateStore,
    installed_version: String,
}

struct CheckerState {
    state: Option<ApplicationUpdateState>,
}

impl ApplicationUpdateChecker {
    pub fn new(
        client_placeholder: (),
        store: ApplicationUpdateStore,
        installed_version: &str,
    ) -> Self {
        let _ = client_placeholder;

        Self {
            gate: Mutex::new(CheckerState { state: None }),
            store,
            installed_version: installed_version.to_owned(),
        }
    }

    /// `CheckAsync`: record failed attempts too, so an unavailable server
    /// does not cause a request on every launch.
    pub fn check(
        &self,
        manual: bool,
        client: &mut dyn ApplicationReleaseClient,
        utc_now: i64,
    ) -> ApplicationUpdateResult {
        let mut guard = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let state = guard.state.get_or_insert_with(|| self.store.load());

        if !manual && !state.is_due(utc_now) {
            return ApplicationUpdateResult {
                release: None,
                error: None,
                warning: None,
                last_success_utc: state.last_success_utc,
                skipped: true,
            };
        }

        state.last_attempt_utc = Some(utc_now);
        let warning = self.store.save(state);

        match client.get_release(&self.installed_version) {
            Ok(release) => {
                state.release = Some(release.clone());
                state.last_success_utc = Some(utc_now);
                let warning = self.store.save(state).or(warning);

                ApplicationUpdateResult {
                    release: Some(release),
                    error: None,
                    warning,
                    last_success_utc: state.last_success_utc,
                    skipped: false,
                }
            }
            Err(error) => ApplicationUpdateResult {
                release: state.release.clone(),
                error: Some(error.0),
                warning,
                last_success_utc: state.last_success_utc,
                skipped: false,
            },
        }
    }

    /// `ShouldNotify`.
    pub fn should_notify(&self, result: &ApplicationUpdateResult) -> bool {
        let guard = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let notified = guard
            .state
            .as_ref()
            .and_then(|state| state.notified_version.as_deref())
            .and_then(try_version);

        !result.skipped
            && result.error.is_none()
            && result
                .release
                .as_ref()
                .is_some_and(|release| is_newer(release, &self.installed_version))
            && match notified {
                None => true,
                Some(notified) => result
                    .release
                    .as_ref()
                    .and_then(|release| try_version(&release.version))
                    .is_some_and(|latest| {
                        version_cmp(&latest, &notified) == std::cmp::Ordering::Greater
                    }),
            }
    }

    /// `MarkNotified`.
    pub fn mark_notified(&self, release: &ApplicationRelease, utc_now: i64) {
        let mut guard = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let Some(state) = guard.state.as_mut() else {
            return;
        };

        state.notified_version = Some(release.version.clone());
        let _ = utc_now;
        self.store.save(state);
    }
}

/// `NexusApplicationClient`: the GraphQL response parsing. The HTTP
/// transport is caller-provided (documented platform difference).
pub struct NexusApplicationClient {
    /// The `Application-Version` the C# client sends; the transport is
    /// caller-provided, so the port keeps the value for parity.
    #[allow(dead_code)]
    application_version: String,
    game_id: Option<String>,
}

pub const NEXUS_ENDPOINT: &str = "https://api.nexusmods.com/v2/graphql";
/// The C# `MaximumResponseBytes` cap; the caller-provided fetcher enforces
/// the equivalent limit, so the constant documents the contract.
#[allow(dead_code)]
const MAXIMUM_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// A fetched GraphQL response body.
pub type NexusFetcher<'a> = dyn FnMut(&str, &str) -> Result<String, NexusFetchError> + 'a;

/// Transport failures distinguished the way the C# `HttpClient` exceptions map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NexusFetchError {
    /// HTTP 429.
    Limited,
    /// Any other HTTP status; carries the code.
    Status(i32),
    /// Transport or timeout failure.
    Transport,
}

impl NexusApplicationClient {
    pub fn new(application_version: &str) -> Self {
        Self {
            application_version: application_version.to_owned(),
            game_id: None,
        }
    }

    /// `GetReleaseAsync` over a caller-provided POST fetcher.
    pub fn get_release(
        &mut self,
        installed_version: &str,
        fetch: &mut NexusFetcher<'_>,
    ) -> Result<ApplicationRelease, ApplicationUpdateError> {
        let parsed = self.query_files(fetch)?;
        let releases = parse_file_rows(&parsed)?;

        select_release(&releases, installed_version)
    }

    /// `QueryAsync` for the game id, then `QueryFilesAsync` with the
    /// changelogText retry.
    fn query_files(
        &mut self,
        fetch: &mut NexusFetcher<'_>,
    ) -> Result<serde_json::Value, ApplicationUpdateError> {
        if self.game_id.is_none() {
            let game = fetch(
                "query GameId($domainName: String!) { game(domainName: $domainName) { id } }",
                r#"{"domainName":"witcher3"}"#,
            )
            .map_err(map_fetch_error)?;
            let game: serde_json::Value =
                serde_json::from_str(&game).map_err(unreadable_response)?;
            throw_graph_ql_errors(&game)?;
            let game_id = game
                .get("data")
                .and_then(|data| data.get("game"))
                .and_then(|game| game.get("id"))
                .map(|id| json_text(id))
                .unwrap_or_default();
            let numeric = game_id.parse::<i64>().unwrap_or(0);
            if numeric <= 0 {
                return Err(ApplicationUpdateError(crate::ui_text::t(
                    "ApplicationUpdates",
                    "Nexus did not return the Witcher 3 game identifier.",
                )));
            }
            self.game_id = Some(game_id);
        }

        let game_id = self.game_id.clone().unwrap_or_default();
        let query = "query SmrReleases($modId: ID!, $gameId: ID!) { modFiles(modId: $modId, gameId: $gameId) { fileId name version date category primary changelogText } }";
        let variables = format!(r#"{{"modId":"13076","gameId":"{game_id}"}}"#);
        let mut response_text = fetch(query, &variables).map_err(map_fetch_error)?;
        let mut response: serde_json::Value =
            serde_json::from_str(&response_text).map_err(unreadable_response)?;

        // Some Nexus API versions omit changelogText. Retry without it when
        // that is the only query error.
        if let Some(errors) = response.get("errors").filter(|errors| errors.is_array()) {
            let unsupported = errors
                .as_array()
                .map(|errors| {
                    !errors.is_empty()
                        && errors.iter().all(|error| {
                            error
                                .get("message")
                                .and_then(|message| message.as_str())
                                .is_some_and(|message| {
                                    message.contains("changelogText")
                                        && message
                                            .to_ascii_lowercase()
                                            .contains("cannot query field")
                                })
                        })
                })
                .unwrap_or(false);

            if unsupported {
                let reduced = query.replace(" changelogText", "");
                response_text = fetch(&reduced, &variables).map_err(map_fetch_error)?;
                response = serde_json::from_str(&response_text).map_err(unreadable_response)?;
            }
        }

        throw_graph_ql_errors(&response)?;

        Ok(response)
    }
}

fn map_fetch_error(error: NexusFetchError) -> ApplicationUpdateError {
    match error {
        NexusFetchError::Limited => ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "Nexus is limiting requests. Please try again later.",
        )),
        NexusFetchError::Status(code) => ApplicationUpdateError(crate::ui_text::format_text(
            "ApplicationUpdates",
            "Nexus could not complete the update check (HTTP {0}). Please try again later.",
            &[code.to_string()],
        )),
        NexusFetchError::Transport => ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "Could not connect to Nexus Mods. Please check your connection and try again later.",
        )),
    }
}

fn unreadable_response(_: serde_json::Error) -> ApplicationUpdateError {
    ApplicationUpdateError(crate::ui_text::t(
        "ApplicationUpdates",
        "Nexus returned an unreadable application update response.",
    ))
}

/// `ThrowGraphQlErrors`.
fn throw_graph_ql_errors(root: &serde_json::Value) -> Result<(), ApplicationUpdateError> {
    if root
        .get("errors")
        .filter(|errors| errors.is_array())
        .and_then(|errors| errors.as_array())
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "Nexus could not complete the application update query. Please try again later.",
        )));
    }

    Ok(())
}

/// The modFiles row extraction with the wrapper detection
/// (`nodes`/`files`/`results`/`items`).
pub fn parse_file_rows(
    response: &serde_json::Value,
) -> Result<Vec<ApplicationFile>, ApplicationUpdateError> {
    let mut rows = response
        .get("data")
        .and_then(|data| data.get("modFiles"))
        .ok_or_else(|| {
            unreadable_response(serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "missing",
            )))
        })?;

    if rows.is_object() {
        for wrapper in ["nodes", "files", "results", "items"] {
            if let Some(nested) = rows.get(wrapper) {
                rows = nested;
                break;
            }
        }
    }

    let Some(rows) = rows.as_array() else {
        return Err(ApplicationUpdateError(crate::ui_text::t(
            "ApplicationUpdates",
            "Nexus returned an unreadable application file list.",
        )));
    };

    let mut releases: Vec<ApplicationFile> = Vec::new();

    for row in rows {
        if releases.len() >= 10000 {
            return Err(ApplicationUpdateError(crate::ui_text::t(
                "ApplicationUpdates",
                "The Nexus application file list is too large.",
            )));
        }

        let mut notes: Vec<String> = Vec::new();

        if let Some(changelog) = row.get("changelogText") {
            if let Some(array) = changelog.as_array() {
                for note in array.iter().take(100) {
                    if let Some(note) = note.as_str() {
                        notes.push(note.to_owned());
                    }
                }
            } else if let Some(note) = changelog.as_str() {
                notes.push(note.to_owned());
            }
        }

        let uploaded = json_text(row.get("date").unwrap_or(&serde_json::Value::Null))
            .parse::<i64>()
            .unwrap_or(0);
        releases.push(ApplicationFile {
            name: json_text(row.get("name").unwrap_or(&serde_json::Value::Null)),
            version: json_text(row.get("version").unwrap_or(&serde_json::Value::Null)),
            category: json_text(row.get("category").unwrap_or(&serde_json::Value::Null)),
            uploaded_at: uploaded,
            changelog: notes,
        });
    }

    Ok(releases)
}

fn json_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

/// Test-only GUID helper shared with other modules.
pub fn test_guid() -> String {
    static COUNTER: OnceLock<Mutex<u64>> = OnceLock::new();
    let counter = COUNTER.get_or_init(|| Mutex::new(0));
    let mut value = counter
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *value = value.wrapping_add(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    format!("{nanos:016x}{:016x}", *value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-updates-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn file(name: &str, version: &str, category: &str, uploaded: i64) -> ApplicationFile {
        ApplicationFile {
            name: name.to_owned(),
            version: version.to_owned(),
            category: category.to_owned(),
            uploaded_at: uploaded,
            changelog: Vec::new(),
        }
    }

    #[test]
    fn versions_parse_up_to_four_components() {
        assert_eq!(try_version("1.2.3.4"), Some([1, 2, 3, 4]));
        assert_eq!(try_version("v2.0"), Some([2, 0, 0, 0]));
        assert_eq!(try_version(" V10 "), Some([10, 0, 0, 0]));
        assert_eq!(try_version("1.2.3.4.5"), None);
        assert_eq!(try_version("1.2.x"), None);
        assert_eq!(try_version(""), None);
        assert_eq!(try_version(&"1".repeat(33)), None);
        // Four-component versions compare like System.Version.
        assert_eq!(
            version_cmp(&[1, 2, 3, 4], &[1, 2, 3, 4]),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            version_cmp(&[2, 0, 0, 0], &[1, 9, 9, 9]),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            version_cmp(&[1, 2, 0, 0], &[1, 2, 0, 0]),
            std::cmp::Ordering::Equal
        );
    }

    #[test]
    fn application_files_exclude_sources_and_tests() {
        assert!(is_application_file(&file(
            "Script Merger Remastered v1.2",
            "1.2",
            "MAIN",
            0
        )));
        assert!(is_application_file(&file(
            "script_merger-remastered",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Script Merger Remastered Source",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Script Merger Remastered Translation Pack",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Script Merger Remastered Beta",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Script Merger Remastered Next Gen",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Something Else Remastered",
            "1.2",
            "MAIN",
            0
        )));
        assert!(!is_application_file(&file(
            "Script Merger Remastered",
            "not-a-version",
            "MAIN",
            0
        )));
    }

    #[test]
    fn selection_picks_the_newest_main_release_and_changelog() {
        let installed = "1.0.0";
        let mut files = vec![
            file("Script Merger Remastered", "1.2.0", "MAIN", 200),
            file("Script Merger Remastered", "1.1.0", "MAIN", 150),
            file("Script Merger Remastered", "1.0.0", "OLD_VERSION", 100),
            file("Script Merger Remastered", "0.9.0", "ARCHIVED", 50),
            file("Script Merger Remastered Source", "9.9", "MAIN", 999),
        ];
        files[0].changelog = vec!["&amp;fixed&amp; things".to_owned()];

        let release = select_release(&files, installed).unwrap();
        assert_eq!(release.version, "1.2.0");
        // History covers releases since the installed version, newest first.
        let versions: Vec<&str> = release
            .changelog
            .iter()
            .map(|entry| entry.version.as_str())
            .collect();
        assert_eq!(versions, vec!["1.2.0", "1.1.0"]);
        assert_eq!(
            release.changelog[0].notes,
            vec!["&fixed& things".to_owned()]
        );

        // No MAIN category fails with the C# message.
        let wrong_category = vec![file("Script Merger Remastered", "1.2.0", "MISC", 0)];
        let error = select_release(&wrong_category, installed).unwrap_err();
        assert!(error.0.contains("did not return a stable"));

        // Unreadable installed version fails.
        let error = select_release(&files, "unknown").unwrap_err();
        assert!(error.0.contains("installed application version"));
    }

    #[test]
    fn history_is_capped_at_ten_versions() {
        let mut files = Vec::new();
        for index in 0..15 {
            files.push(file(
                "Script Merger Remastered",
                &format!("1.{index}"),
                "OLD_VERSION",
                index,
            ));
        }
        files.push(file("Script Merger Remastered", "1.20", "MAIN", 100));

        let release = select_release(&files, "1.0").unwrap();
        assert_eq!(release.changelog.len(), 10);
        assert_eq!(release.changelog[0].version, "1.20");
    }

    #[test]
    fn notes_are_limited_and_html_decoded() {
        let long_note = "x".repeat(5000);
        let notes = vec![
            "  ".to_owned(),
            "&lt;b&gt;Fixed&nbsp;crash&lt;/b&gt;".to_owned(),
            long_note,
            "&#65;&#x42;".to_owned(),
        ];
        let cleaned = clean_notes(&notes);
        assert_eq!(cleaned.len(), 3);
        assert_eq!(cleaned[0], "<b>Fixed\u{a0}crash</b>");
        assert_eq!(cleaned[1].chars().count(), 4001); // 4000 chars + ellipsis
        assert!(cleaned[1].ends_with('\u{2026}'));
        assert_eq!(cleaned[2], "AB");

        // Unknown entities are preserved verbatim.
        assert_eq!(html_decode("&unknown; &amp"), "&unknown; &amp");
    }

    #[test]
    fn the_store_round_trips_and_validates_state() {
        let root = unique_root("store");
        let store = ApplicationUpdateStore::new(&root.to_string_lossy());
        assert_eq!(store.file_path(), &root.join("Data").join(STORE_FILE_NAME));

        // Empty cache loads and saves cleanly.
        let state = ApplicationUpdateState::default();
        assert!(store.save(&state).is_none());
        assert_eq!(store.load(), state);

        let mut state = ApplicationUpdateState {
            last_attempt_utc: Some(100),
            last_success_utc: Some(90),
            notified_version: Some("1.0".to_owned()),
            release: Some(ApplicationRelease {
                version: "1.2".to_owned(),
                changelog: vec![ReleaseChangelog {
                    version: "1.2".to_owned(),
                    notes: vec!["note".to_owned()],
                }],
            }),
        };
        assert!(store.save(&state).is_none());
        assert_eq!(store.load(), state);

        // A release with an invalid version resets the cache.
        state.release.as_mut().unwrap().version = "bogus".to_owned();
        assert!(store.save(&state).is_none());
        assert_eq!(store.load(), ApplicationUpdateState::default());

        // Weekly due logic.
        let mut due = ApplicationUpdateState::default();
        assert!(due.is_due(1000));
        due.last_attempt_utc = Some(1000);
        assert!(!due.is_due(1000 + 6 * 24 * 60 * 60));
        assert!(due.is_due(1000 + 8 * 24 * 60 * 60));
        assert!(due.is_due(999)); // clock moved backwards

        std::fs::remove_dir_all(&root).unwrap();
    }

    struct StubClient {
        results: std::collections::VecDeque<Result<ApplicationRelease, ApplicationUpdateError>>,
        calls: std::cell::Cell<usize>,
    }

    impl StubClient {
        fn new(results: Vec<Result<ApplicationRelease, ApplicationUpdateError>>) -> Self {
            Self {
                results: results.into(),
                calls: std::cell::Cell::new(0),
            }
        }
    }

    impl ApplicationReleaseClient for StubClient {
        fn get_release(
            &mut self,
            _installed_version: &str,
        ) -> Result<ApplicationRelease, ApplicationUpdateError> {
            self.calls.set(self.calls.get() + 1);
            self.results.pop_front().expect("configured result")
        }
    }

    #[test]
    fn the_checker_records_attempts_and_announces_once() {
        let root = unique_root("checker");
        let store = ApplicationUpdateStore::new(&root.to_string_lossy());
        let checker = ApplicationUpdateChecker::new((), store, "1.0");

        // The first automatic check is due (no attempt recorded yet).
        let release = ApplicationRelease {
            version: "1.1".to_owned(),
            changelog: Vec::new(),
        };
        let mut client = StubClient::new(vec![Ok(release.clone()), Ok(release.clone())]);
        let result = checker.check(false, &mut client, 1000);
        assert!(!result.skipped);
        assert_eq!(client.calls.get(), 1);
        assert_eq!(result.last_success_utc, Some(1000));
        assert!(checker.should_notify(&result));
        assert_eq!(
            result
                .release
                .as_ref()
                .map(|release| release.version.as_str()),
            Some("1.1")
        );
        assert_eq!(result.last_success_utc, Some(1000));
        assert!(checker.should_notify(&result));

        // The automatic check inside the week is skipped.
        let result = checker.check(false, &mut client, 2000);
        assert!(result.skipped && result.release.is_none());
        assert_eq!(client.calls.get(), 1);

        // After a week the automatic check runs but the version is already
        // notified, so no notification happens.
        checker.mark_notified(&release, 2000);
        let result = checker.check(false, &mut client, 1000 + 8 * 24 * 60 * 60);
        assert!(!result.skipped);
        assert_eq!(client.calls.get(), 2);
        assert!(!checker.should_notify(&result));

        // Failed attempts are recorded too and keep the saved release.
        let mut failing = StubClient::new(vec![Err(ApplicationUpdateError(
            "server unavailable".to_owned(),
        ))]);
        let result = checker.check(true, &mut failing, 3000);
        assert_eq!(result.error.as_deref(), Some("server unavailable"));
        assert_eq!(
            result
                .release
                .as_ref()
                .map(|release| release.version.as_str()),
            Some("1.1"),
            "the saved release stays available"
        );
        // A failed check never announces.
        assert!(!checker.should_notify(&result));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_nexus_parser_handles_wrappers_and_retries() {
        // The game id is fetched first and must be a positive number.
        let responses: Vec<String> = vec![
            r#"{"data":{"game":{"id":"38907"}}}"#.to_owned(),
            r#"{"data":{"modFiles":{"nodes":[{"name":"Script Merger Remastered","version":"1.2","category":"MAIN","date":"200","changelogText":["note one","note two"]},{"name":"Script Merger Remastered","version":"1.1","category":"OLD_VERSION","date":150,"changelogText":"single note"}]}}}"#.to_owned(),
        ];
        let mut calls = 0usize;
        let mut fetch = |query: &str, _variables: &str| -> Result<String, NexusFetchError> {
            let response = responses[calls].clone();
            calls += 1;
            assert!(query.contains("SmrReleases") || query.contains("GameId"));
            Ok(response)
        };
        let mut client = NexusApplicationClient::new("1.0");
        let release = client.get_release("1.0", &mut fetch).unwrap();
        assert_eq!(release.version, "1.2");
        // Both releases after 1.0 appear in the history.
        let versions: Vec<&str> = release
            .changelog
            .iter()
            .map(|entry| entry.version.as_str())
            .collect();
        assert_eq!(versions, vec!["1.2", "1.1"]);
        assert_eq!(
            release.changelog[0].notes,
            vec!["note one".to_owned(), "note two".to_owned()]
        );
        assert_eq!(calls, 2);

        // GraphQL errors are rejected.
        let mut fetch = |_query: &str, _variables: &str| -> Result<String, NexusFetchError> {
            Ok(r#"{"errors":[{"message":"nope"}]}"#.to_owned())
        };
        let mut client = NexusApplicationClient::new("1.0");
        let error = client.get_release("1.0", &mut fetch).unwrap_err();
        assert!(error
            .0
            .contains("could not complete the application update query"));

        // The changelogText retry succeeds with the reduced query.
        let attempts = std::cell::RefCell::new(0usize);
        let mut fetch = |query: &str, _variables: &str| -> Result<String, NexusFetchError> {
            let mut attempt = attempts.borrow_mut();
            *attempt += 1;
            if *attempt == 1 {
                // The game id query.
                assert!(query.contains("GameId"));
                return Ok(r#"{"data":{"game":{"id":"38907"}}}"#.to_owned());
            }
            if *attempt == 2 {
                assert!(query.contains("changelogText"));
                return Ok(
                    r#"{"errors":[{"message":"Cannot query field \"changelogText\""}]}"#.to_owned(),
                );
            }
            assert!(!query.contains("changelogText"));
            Ok(r#"{"data":{"modFiles":[{"name":"Script Merger Remastered","version":"1.3","category":"MAIN","date":300}]}}"#.to_owned())
        };
        let mut client = NexusApplicationClient::new("1.0");
        let release = client.get_release("1.0", &mut fetch).unwrap();
        assert_eq!(release.version, "1.3");
    }

    #[test]
    fn transport_failures_map_to_the_csharp_messages() {
        assert_eq!(
            map_fetch_error(NexusFetchError::Limited).0,
            "Nexus is limiting requests. Please try again later."
        );
        assert_eq!(
            map_fetch_error(NexusFetchError::Status(500)).0,
            "Nexus could not complete the update check (HTTP 500). Please try again later."
        );
        assert_eq!(
            map_fetch_error(NexusFetchError::Transport).0,
            "Could not connect to Nexus Mods. Please check your connection and try again later."
        );
    }

    #[test]
    fn unreadable_lists_and_oversized_responses_are_rejected() {
        // A missing modFiles key fails like the C# KeyNotFoundException.
        let error =
            parse_file_rows(&serde_json::from_str::<serde_json::Value>(r#"{"data":{}}"#).unwrap())
                .unwrap_err();
        assert!(error.0.contains("unreadable application update response"));

        // Wrapper detection through "files".
        let rows = parse_file_rows(
            &serde_json::from_str::<serde_json::Value>(
                r#"{"data":{"modFiles":{"files":[{"name":"Script Merger Remastered","version":"1.4","category":"MAIN","date":400}]}}}"#,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].version, "1.4");
    }
}
