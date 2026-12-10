//! Chat line formatter: renders a group format template with its placeholders replaced,
//! styled in a single pass.
//! The host's `chat.rs` rendered it before this guest existed; the parser is
//! `beichen_plugin_types::legacy`, shared with the host's team messages.
//!
//! Vanilla anchors: `ChatListener.playerIdentity` `ChatListener` (the
//! chat identity override), `PlayerTeam.getFormattedName` `PlayerTeam`
//! (the team block), `StringUtil` (`§` is never chat text).

use beichen_plugin_types::legacy::{Line, TRUSTED};
use mc_protocol::text::Text;

/// LPC and PlaceholderAPI TeamsExpansion tokens the production formats use.
#[derive(Clone, Copy)]
enum Token {
    Prefix,
    Suffix,
    Name,
    Message,
    TeamColor,
    TeamPrefix,
    TeamSuffix,
    TeamName,
}

const TOKENS: [(&str, Token); 8] = [
    ("{prefix}", Token::Prefix),
    ("{suffix}", Token::Suffix),
    ("{name}", Token::Name),
    ("{message}", Token::Message),
    ("%team_color%", Token::TeamColor),
    ("%team_prefix%", Token::TeamPrefix),
    ("%team_suffix%", Token::TeamSuffix),
    ("%team_name%", Token::TeamName),
];

/// `PlayerTeam` as the chat line reads it: the name, the legacy prefix and
/// suffix, and the `§<code>` colour (`Entity.getTeam`).
pub struct Team {
    pub name: String,
    pub prefix: String,
    pub suffix: String,
    pub color: Option<char>,
}

/// The sender as LPC sees them.
pub struct Speaker<'a> {
    /// The profile name.
    pub name: &'a str,
    /// The mode's chat identity (`set-chat-name`), shown instead of `name` for
    /// `{name}` with no team colour, prefix or suffix around it — Teams Reveal's
    /// `<obf>` scramble (`ChatListener.playerIdentity`). `None` = the profile name.
    pub identity: Option<Text>,
    /// LuckPerms `prefix` (`""` without a snapshot).
    pub prefix: &'a str,
    /// LuckPerms `suffix`.
    pub suffix: &'a str,
    /// Scoreboard team; `None` while `identity` overrides the name.
    pub team: Option<&'a Team>,
    /// `lpc.colorcodes` verdict on the sender.
    pub colour_codes: bool,
    /// `lpc.rgbcodes` verdict on the sender.
    pub rgb_codes: bool,
}

/// `isAllowedChatCharacter` (`StringUtil`): `§` never reaches a line,
/// so a message cannot inject a colour past the permission gate.
pub fn sanitize(message: &str) -> String {
    message.replace('§', "")
}

/// Render `{message}`: server-injected `§` codes (e.g. from `chatcolor` at `Priority::High`;
/// clients cannot send `§` because `play.rs` rejects it before `AsyncChat`) are applied as
/// trusted formatting (`§0-9a-fk-or` and `§#RRGGBB`), while user-typed `&` / `&#RRGGBB` codes
/// remain strictly gated by `message_set` (`lpc.colorcodes` / `lpc.rgbcodes`).
fn render_message(line: &mut Line, message: &str, message_set: beichen_plugin_types::legacy::CodeSet) {
    if !message.contains('§') {
        line.coded(message, message_set);
        return;
    }
    let mut run = 0usize;
    let mut i = 0usize;
    while i < message.len() {
        let rest = &message[i..];
        if let Some(after_sec) = rest.strip_prefix('§') {
            if let Some(hex_rest) = after_sec.strip_prefix('#')
                && hex_rest.len() >= 6
                && hex_rest.as_bytes()[..6].iter().all(u8::is_ascii_hexdigit)
            {
                if run < i {
                    line.coded(&message[run..i], message_set);
                }
                let code = format!("&#{}", &hex_rest[..6]);
                line.coded(&code, TRUSTED);
                i += '§'.len_utf8() + 7;
                run = i;
                continue;
            }
            if let Some(ch) = after_sec.chars().next()
                && matches!(
                    ch.to_ascii_lowercase(),
                    '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
                )
            {
                if run < i {
                    line.coded(&message[run..i], message_set);
                }
                let mut buf = [0u8; 4];
                let mut code = String::with_capacity(4);
                code.push('§');
                code.push_str(ch.encode_utf8(&mut buf));
                line.coded(&code, TRUSTED);
                i += '§'.len_utf8() + ch.len_utf8();
                run = i;
                continue;
            }
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    if run < message.len() {
        line.coded(&message[run..], message_set);
    }
}

/// Render one LPC line: the group's format with its placeholders replaced,
/// styled in a single pass.
pub fn render_line(template: &str, speaker: &Speaker, message: &str) -> Text {
    let message_set = beichen_plugin_types::legacy::CodeSet {
        legacy: speaker.colour_codes,
        rgb: speaker.rgb_codes,
    };
    let mut line = Line::default();
    let mut lit = 0;
    let mut i = 0;
    while i < template.len() {
        let rest = &template[i..];
        let Some((len, token)) = TOKENS
            .iter()
            .find(|(s, _)| rest.starts_with(*s))
            .map(|(s, t)| (s.len(), *t))
        else {
            i += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        line.coded(&template[lit..i], TRUSTED);
        match token {
            Token::Prefix => line.coded(speaker.prefix, TRUSTED),
            Token::Suffix => line.coded(speaker.suffix, TRUSTED),
            Token::Name => match &speaker.identity {
                // Decoration lives on the identity node: the format's colour
                // codes before it still apply to the line prefix.
                Some(identity) => line.node(identity.clone()),
                None => line.plain(speaker.name),
            },
            Token::Message => render_message(&mut line, message, message_set),
            Token::TeamColor => {
                if let Some(code) = speaker.team.and_then(|team| team.color) {
                    if let Some(idx) = code.to_digit(16) {
                        line.set_colour(idx as usize);
                    }
                }
            }
            Token::TeamPrefix => {
                if let Some(team) = speaker.team {
                    line.coded(&team.prefix, TRUSTED);
                }
            }
            // `PlayerTeam.getPlayerSuffix()`; the Meetups manager sets none
            // (`MeetupsTeamManager`), `/team modify suffix` does.
            Token::TeamSuffix => {
                if let Some(team) = speaker.team {
                    line.coded(&team.suffix, TRUSTED);
                }
            }
            Token::TeamName => {
                if let Some(team) = speaker.team {
                    line.plain(&team.name);
                }
            }
        }
        i += len;
        lit = i;
    }
    line.coded(&template[lit..], TRUSTED);
    line.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_protocol::text::{TextColor, TextContent};

    /// Plain text of a component tree, in order.
    fn plain(t: &Text) -> String {
        leaves(t).into_iter().map(|(s, _)| s).collect()
    }

    /// `(text, colour)` for every non-empty leaf, colour as the leaf's own style.
    fn leaves(t: &Text) -> Vec<(String, Option<TextColor>)> {
        let mut out = Vec::new();
        collect(t, &mut out);
        out
    }

    fn collect(t: &Text, out: &mut Vec<(String, Option<TextColor>)>) {
        if let TextContent::Text(s) = &t.content {
            if !s.is_empty() {
                out.push((s.clone(), t.style.color.clone()));
            }
        }
        for child in &t.extra {
            collect(child, out);
        }
    }

    fn speaker<'a>(name: &'a str, team: Option<&'a Team>) -> Speaker<'a> {
        Speaker {
            name,
            identity: None,
            prefix: "",
            suffix: "",
            team,
            colour_codes: false,
            rgb_codes: false,
        }
    }

    #[test]
    fn message_codes_are_literal_without_the_colour_permission() {
        let s = speaker("Ann", None);
        let t = render_line("{message}", &s, "&cred");
        assert_eq!(plain(&t), "&cred");
        let coloured = Speaker { colour_codes: true, ..speaker("Ann", None) };
        let t = render_line("{message}", &coloured, "&cred");
        assert_eq!(plain(&t), "red");
        assert_eq!(leaves(&t)[0].1, TextColor::named("red"));
    }

    #[test]
    fn team_placeholders_render_colour_and_prefix() {
        let team = Team { name: "red".into(), prefix: "§c[R] ".into(), suffix: String::new(), color: Some('c') };
        let s = Speaker { prefix: "&c[ADMIN] &r", ..speaker("Alice", Some(&team)) };
        let t = render_line("<{prefix}&r%team_color%%team_prefix%{name}&f> &7{message}", &s, "hi");
        assert_eq!(plain(&t), "<[ADMIN] [R] Alice> hi");
        let got = leaves(&t);
        let alice = got.iter().find(|(text, _)| text == "Alice").expect("name leaf");
        assert_eq!(alice.1, TextColor::named("red"));
    }

    #[test]
    fn missing_team_renders_empty_placeholders() {
        let s = speaker("Bob", None);
        let t = render_line("[%team_name%%team_color%%team_prefix%%team_suffix%]{name}", &s, "");
        assert_eq!(plain(&t), "[]Bob");
    }

    #[test]
    fn unknown_placeholders_stay_literal_like_lpc() {
        let s = speaker("Cy", None);
        let t = render_line("{displayname} {name}", &s, "");
        assert_eq!(plain(&t), "{displayname} Cy");
    }

    #[test]
    fn the_chat_identity_replaces_the_name_node_and_keeps_its_own_style() {
        let identity = Text::literal("Mask");
        let s = Speaker { identity: Some(identity), ..speaker("Real", None) };
        let t = render_line("<{name}> {message}", &s, "x");
        assert_eq!(plain(&t), "<Mask> x");
    }

    #[test]
    fn section_signs_are_stripped_from_chat_text() {
        assert_eq!(sanitize("a§cb"), "acb");
    }

    #[test]
    fn trusted_section_codes_apply_while_user_ampersand_codes_stay_gated() {
        let s = speaker("Ann", None);
        // Server-injected `§c` and `§#FF8800` (from chatcolor) apply even without lpc.colorcodes/rgbcodes,
        // while user-typed `&a` stays literal.
        let t = render_line("{message}", &s, "§chi &abob");
        assert_eq!(plain(&t), "hi &abob");
        assert_eq!(leaves(&t)[0].1, TextColor::named("red"));

        let t_hex = render_line("{message}", &s, "§#FF8800orange");
        assert_eq!(plain(&t_hex), "orange");
        assert_eq!(leaves(&t_hex)[0].1, Some(TextColor::rgb(0xff8800)));

        // Multi-byte UTF-8 after `§#` must not panic.
        let t_utf8 = render_line("{message}", &s, "§#日本語テスト");
        assert_eq!(plain(&t_utf8), "§#日本語テスト");
    }
}
