//! Canonical load-order model and comparison.
//!
//! This is the Rust counterpart of `LoadOrder/LoadOrderComparer.cs` and
//! `LoadOrder/ModLoadSetting.cs`. Mods load by runtime group, then priority,
//! then folder name; a null `IsEnabled` leaves enablement unspecified while
//! preserving Vortex's VK value when saving.

use serde::{Deserialize, Serialize};

/// `ModLoadSetting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModLoadSetting {
    pub mod_name: String,
    #[serde(default)]
    pub vk: Option<String>,
    /// A `None` leaves enablement unspecified.
    #[serde(default)]
    pub is_enabled: Option<bool>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default = "default_state_known")]
    pub state_known: bool,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub mod_io_id: i64,
}

fn default_state_known() -> bool {
    true
}

impl ModLoadSetting {
    pub fn new(mod_name: impl Into<String>) -> Self {
        Self {
            mod_name: mod_name.into(),
            vk: None,
            is_enabled: None,
            priority: None,
            is_external: false,
            state_known: true,
            origin: None,
            mod_io_id: 0,
        }
    }

    /// `ToString` renders the localized summary.
    pub fn display(&self) -> String {
        let state = if !self.is_enabled.unwrap_or(true) {
            "disabled"
        } else {
            "enabled"
        };
        format!(
            "{}, priority {}, {}",
            self.mod_name,
            self.priority
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_owned()),
            state
        )
    }
}

/// Negative when `first` loads ahead of `second`, which means `first` wins.
pub fn compare_runtime_order(
    first_name: &str,
    first_setting: Option<&ModLoadSetting>,
    second_name: &str,
    second_setting: Option<&ModLoadSetting>,
) -> i32 {
    let group_comparison =
        runtime_group(first_name, first_setting).cmp(&runtime_group(second_name, second_setting));
    if group_comparison != std::cmp::Ordering::Equal {
        return ordering_to_i32(group_comparison);
    }

    let first_has_priority = first_setting.and_then(|setting| setting.priority).is_some();
    let second_has_priority = second_setting
        .and_then(|setting| setting.priority)
        .is_some();

    if is_mod_io(first_name, first_setting) && is_mod_io(second_name, second_setting) {
        return match (
            first_setting.and_then(|s| s.priority),
            second_setting.and_then(|s| s.priority),
        ) {
            (Some(first), Some(second)) => ordering_to_i32(first.cmp(&second)),
            _ => 0,
        };
    }

    if first_has_priority && second_has_priority {
        let first = first_setting.and_then(|setting| setting.priority).unwrap();
        let second = second_setting.and_then(|setting| setting.priority).unwrap();
        let comparison = first.cmp(&second);
        if comparison != std::cmp::Ordering::Equal {
            return ordering_to_i32(comparison);
        }
    }

    compare_alphabetically(first_name, second_name)
}

fn runtime_group(name: &str, setting: Option<&ModLoadSetting>) -> u8 {
    let disabled =
        setting.is_some_and(|setting| setting.state_known && setting.is_enabled == Some(false));

    if disabled {
        return 3;
    }

    if is_mod_io(name, setting) {
        return 0;
    }

    if setting.is_some_and(|setting| setting.priority.is_some()) {
        return 1;
    }

    2
}

/// `IsModIo`: Mod.io packages are marked external or carry the marker suffix.
pub fn is_mod_io(name: &str, setting: Option<&ModLoadSetting>) -> bool {
    setting.is_some_and(|setting| setting.is_external)
        || name.to_ascii_lowercase().contains("[mod.io #")
}

/// `CompareAlphabetically`: ordinal comparison over lowercased names.
pub fn compare_alphabetically(first: &str, second: &str) -> i32 {
    let first = first.to_lowercase();
    let second = second.to_lowercase();
    ordering_to_i32(first.cmp(&second))
}

fn ordering_to_i32(ordering: std::cmp::Ordering) -> i32 {
    match ordering {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// `CustomLoadOrder.ParseSettings`: parse `mods.settings` content. Returns
/// `None` after warning when the file is malformed.
pub fn parse_settings(
    lines: &[String],
    keep_vortex_key: bool,
    warn: &mut dyn FnMut(&str),
) -> Option<Vec<ModLoadSetting>> {
    use crate::ui_text;

    let mut mods: Vec<ModLoadSetting> = Vec::new();
    let mut current: Option<ModLoadSetting> = None;

    let complete = |current: &ModLoadSetting| -> Option<String> {
        if current.is_enabled.is_some() {
            return None;
        }

        Some(ui_text::format_text(
            "CustomLoadOrder",
            "{0} settings are incomplete. 'Enabled' is required.",
            std::slice::from_ref(&current.mod_name),
        ))
    };

    for line in lines {
        let trimmed = line.trim();

        if trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if let Some(current_mod) = &current {
                if let Some(message) = complete(current_mod) {
                    warn(&message);
                    return None;
                }

                mods.push(current_mod.clone());
            }

            let name = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned();
            current = Some(ModLoadSetting {
                mod_name: name,
                vk: None,
                is_enabled: None,
                priority: None,
                is_external: false,
                state_known: crate::load_order::default_state_known(),
                mod_io_id: 0,
                origin: None,
            });

            continue;
        }

        let parts: Vec<&str> = trimmed.split('=').collect();
        let current_name = current.as_ref().map(|setting| setting.mod_name.clone());

        if parts.len() != 2 || current.is_none() {
            let message = ui_text::format_text(
                "CustomLoadOrder",
                "Unrecognized setting or value for mod {0},on line:\n\n{1}",
                &[current_name.clone().unwrap_or_default(), line.to_owned()],
            );
            warn(&message);

            return None;
        }

        let key = parts[0];
        let value = parts[1];
        let current_mod = current.as_mut().expect("checked above");

        if key.eq_ignore_ascii_case("Priority") {
            if value.trim().is_empty() {
                current_mod.priority = None;

                continue;
            }

            let parsed = value
                .parse::<i32>()
                .ok()
                .filter(|priority| (0..=9999).contains(priority));
            let priority = match parsed {
                Some(priority) => priority,
                None => {
                    let message = ui_text::format_text(
                        "CustomLoadOrder",
                        "The priority for mod {0} isn't within the valid range of 0 to 9999:\n\n{1}",
                        &[current_mod.mod_name.clone(), line.to_owned()],
                    );
                    warn(&message);

                    return None;
                }
            };

            current_mod.priority = Some(priority);
        } else if key.eq_ignore_ascii_case("Enabled") {
            if value != "0" && value != "1" {
                let message = ui_text::format_text(
                    "CustomLoadOrder",
                    "The 'Enabled' setting for mod {0} isn't within the valid range of 0 or 1:\n\n{1}",
                    &[current_name.clone().unwrap_or_default(), line.to_owned()],
                );
                warn(&message);

                return None;
            }

            current_mod.is_enabled = Some(value == "1");
        } else if !key.eq_ignore_ascii_case("VK") {
            let message = ui_text::format_text(
                "CustomLoadOrder",
                "Unrecognized setting for mod {0},on line:\n\n{1}",
                &[current_name.clone().unwrap_or_default(), line.to_owned()],
            );
            warn(&message);

            return None;
        } else if keep_vortex_key {
            current_mod.vk = Some(value.to_owned());
        }
    }

    if let Some(current_mod) = &current {
        if let Some(message) = complete(current_mod) {
            warn(&message);
            return None;
        }

        mods.push(current_mod.clone());
    }

    Some(mods)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(name: &str, priority: Option<i32>, is_enabled: Option<bool>) -> ModLoadSetting {
        ModLoadSetting {
            priority,
            is_enabled,
            ..ModLoadSetting::new(name)
        }
    }

    #[test]
    fn groups_order_mod_io_then_priorities_then_alphabetical() {
        // Mod.io (group 0) loads ahead of prioritized (1) and alphabetical (2).
        let mut mod_io = ModLoadSetting::new("package [Mod.io #7]");
        mod_io.is_external = true;
        mod_io.priority = Some(5);

        let prioritized = setting("modB", Some(10), Some(true));
        let alphabetical = setting("modA", None, Some(true));

        assert_eq!(
            compare_runtime_order(
                "package [Mod.io #7]",
                Some(&mod_io),
                "modB",
                Some(&prioritized)
            ),
            -1
        );
        assert_eq!(
            compare_runtime_order("modB", Some(&prioritized), "modA", Some(&alphabetical)),
            -1
        );
        assert_eq!(
            compare_runtime_order(
                "modA",
                Some(&alphabetical),
                "package [Mod.io #7]",
                Some(&mod_io)
            ),
            1
        );
    }

    #[test]
    fn disabled_settings_load_last() {
        let disabled = setting("modA", Some(1), Some(false));
        let enabled = setting("modZ", Some(9), Some(true));

        assert_eq!(
            compare_runtime_order("modZ", Some(&enabled), "modA", Some(&disabled)),
            -1
        );
        // A disabled mod with unknown state still behaves by group rules.
        let mut unknown = setting("modA", Some(1), Some(false));
        unknown.state_known = false;
        assert_eq!(
            compare_runtime_order("modZ", Some(&enabled), "modA", Some(&unknown)),
            1
        );
    }

    #[test]
    fn priorities_and_names_break_ties() {
        let low = setting("modB", Some(1), Some(true));
        let high = setting("modA", Some(2), Some(true));
        assert_eq!(
            compare_runtime_order("modA", Some(&high), "modB", Some(&low)),
            1
        );

        let same_priority = setting("modB", Some(2), Some(true));
        assert_eq!(
            compare_runtime_order("modA", Some(&high), "modB", Some(&same_priority)),
            -1
        );

        // Case-insensitive alphabetical fallback.
        assert_eq!(compare_alphabetical_order("modAlpha", "modALPHA"), 0);
        assert_eq!(compare_alphabetical_order("modbeta", "modAlpha"), 1);
    }

    fn compare_alphabetical_order(first: &str, second: &str) -> i32 {
        compare_runtime_order(first, None, second, None)
    }

    #[test]
    fn display_renders_the_localized_summary() {
        let setting = ModLoadSetting {
            priority: Some(3),
            is_enabled: Some(false),
            ..ModLoadSetting::new("modX")
        };
        assert_eq!(setting.display(), "modX, priority 3, disabled");

        let unprioritized = ModLoadSetting::new("modX");
        assert_eq!(unprioritized.display(), "modX, priority none, enabled");
    }
}
