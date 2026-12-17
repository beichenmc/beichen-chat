//! `plugins/chat/config.yml`: chat settings (`enabled`, `format`, `group_formats`,
//! `team_prefix`). A missing key keeps its default; a `group_formats` table replaces
//! the whole default table.
//!
//! Defaults provide LPC-compatible chat formats and a `@` team-chat prefix.

use std::collections::BTreeMap;

/// Default `chat-format`.
pub const CHAT_FORMAT: &str = "<{prefix}&r%team_color%%team_prefix%{name}&f> &7{message}";

/// Default `group-formats` table.
pub const CHAT_GROUP_FORMATS: &[(&str, &str)] = &[
    ("default", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &7{message}"),
    ("admin", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("mod", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("helper", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("host", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("mvp+", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("mvp", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("vip+", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
    ("vip", "<{prefix}&r%team_color%%team_prefix%%team_color%{name}{suffix}&f%team_suffix%&f> &f{message}"),
];

/// The chat plugin's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `true`: every message is rendered with the LPC format and sent as an
    /// unsigned `SystemChat` line; `false`: vanilla signed `PlayerChat`.
    pub enabled: bool,
    /// LPC `chat-format`: used when the sender's LuckPerms primary group has
    /// no `group_formats` entry.
    pub format: String,
    /// LPC `group-formats`, keyed by LuckPerms primary group (matched
    /// case-insensitively).
    pub group_formats: BTreeMap<String, String>,
    /// Message prefix that routes a line to team chat (the vanilla `/teammsg`
    /// path, AutoTeamChat `useBuiltInTeamMessages: true`). Empty disables the route.
    pub team_prefix: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            format: CHAT_FORMAT.into(),
            group_formats: CHAT_GROUP_FORMATS
                .iter()
                .map(|(g, f)| ((*g).to_string(), (*f).to_string()))
                .collect(),
            team_prefix: "@".into(),
        }
    }
}

impl Config {
    /// The file's keys over the defaults. Keys the file does not set keep their default.
    pub fn from_yaml_over_defaults(text: &str) -> Result<Self, serde_yaml::Error> {
        let v: serde_yaml::Value = serde_yaml::from_str(text)?;
        let mut cfg = Self::default();
        if let Some(flag) = v.get("enabled").and_then(|x| x.as_bool()) {
            cfg.enabled = flag;
        }
        if let Some(format) = v
            .get("format")
            .or_else(|| v.get("chat-format"))
            .and_then(|x| x.as_str())
        {
            cfg.format = format.to_string();
        }
        if let Some(map) = v
            .get("group_formats")
            .or_else(|| v.get("group-formats"))
            .and_then(|x| x.as_mapping())
        {
            cfg.group_formats = map
                .iter()
                .filter_map(|(k, f)| Some((k.as_str()?.to_string(), f.as_str()?.to_string())))
                .collect();
        }
        if let Some(prefix) = v.get("team_prefix").and_then(|x| x.as_str()) {
            cfg.team_prefix = prefix.to_string();
        }
        Ok(cfg)
    }

    /// `LPC` picks the group's format by the sender's primary group, else `format`.
    pub fn template_for(&self, primary_group: &str) -> &str {
        self.group_formats
            .iter()
            .find(|(group, _)| group.eq_ignore_ascii_case(primary_group))
            .map_or(self.format.as_str(), |(_, format)| format.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_lookup_is_case_insensitive_with_chat_format_fallback() {
        let cfg = Config::default();
        assert!(cfg.template_for("VIP").contains("&f{message}"));
        assert_eq!(cfg.template_for("nobody"), cfg.format);
    }

    #[test]
    fn yaml_keys_override_defaults_and_group_table_replaces_the_default_table() {
        let cfg = Config::from_yaml_over_defaults("enabled: true\nteam_prefix: \"#\"\ngroup_formats:\n  staff: \"S {message}\"\n")
            .expect("valid yaml");
        assert!(cfg.enabled);
        assert_eq!(cfg.team_prefix, "#");
        assert_eq!(cfg.format, CHAT_FORMAT);
        assert_eq!(cfg.group_formats.len(), 1);
        assert_eq!(cfg.template_for("staff"), "S {message}");
    }

    #[test]
    fn an_empty_file_is_the_default() {
        assert_eq!(Config::from_yaml_over_defaults("").expect("empty yaml"), Config::default());
    }

    #[test]
    fn lpc_chat_format_and_group_formats_aliases_are_accepted() {
        let cfg = Config::from_yaml_over_defaults(
            "enabled: true\nchat-format: \"<{name}> &f{message}\"\ngroup-formats:\n  staff: \"<{name}> &a{message}\"\n",
        )
        .expect("valid yaml");
        assert!(cfg.enabled);
        assert_eq!(cfg.format, "<{name}> &f{message}");
        assert_eq!(cfg.group_formats.len(), 1);
        assert_eq!(cfg.template_for("staff"), "<{name}> &a{message}");
        assert_eq!(cfg.template_for("vip"), cfg.format);
    }
}
