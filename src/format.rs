//! Chat line formatter: renders a group format template with its placeholders replaced,
//! styled in a single pass directly into Minecraft JSON text components.

use serde_json::{Map, Value, json};

/// Vanilla legacy chat colour names indexed by hex digit `0..16`.
const LEGACY_COLORS: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];

/// Which colour codes a piece of text may carry.
#[derive(Clone, Copy)]
pub struct CodeSet {
    /// `&0-9a-fk-or` (and `§`) — colour-code permission for the message.
    pub legacy: bool,
    /// `&#rrggbb` / `&x&r&r&g&g&b&b` — RGB-code permission for the message.
    pub rgb: bool,
}

/// Format strings and server metadata are operator-configured, so all codes are enabled.
pub const TRUSTED: CodeSet = CodeSet { legacy: true, rgb: true };

#[derive(Default, Clone, PartialEq, Eq)]
struct Style {
    color: Option<String>,
    bold: bool,
    italic: bool,
    underlined: bool,
    strikethrough: bool,
    obfuscated: bool,
}

enum Code {
    Colour(usize),
    Rgb(u32),
    Decoration(fn(&mut Style)),
    Reset,
}

fn parse_code(rest: &str, set: CodeSet) -> Option<(usize, Code)> {
    let mut chars = rest.chars();
    let marker = chars.next()?;
    let code = chars.next()?;
    let mlen = marker.len_utf8();
    if set.rgb && code == '#' {
        let hex = rest.get(mlen + 1..mlen + 7)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return Some((mlen + 7, Code::Rgb(u32::from_str_radix(hex, 16).ok()?)));
    }
    if set.rgb && code.eq_ignore_ascii_case(&'x') {
        let mut off = mlen + 1;
        let mut digits = [0u8; 6];
        let mut ok = true;
        for slot in &mut digits {
            if !rest[off..].starts_with(marker) {
                ok = false;
                break;
            }
            off += mlen;
            match rest.as_bytes().get(off).copied() {
                Some(b) if b.is_ascii_hexdigit() => {
                    *slot = b;
                    off += 1;
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            let hex = std::str::from_utf8(&digits).ok()?;
            return Some((off, Code::Rgb(u32::from_str_radix(hex, 16).ok()?)));
        }
    }
    if !set.legacy {
        return None;
    }
    let parsed = match code.to_ascii_lowercase() {
        c @ ('0'..='9' | 'a'..='f') => Code::Colour(c.to_digit(16)? as usize),
        'k' => Code::Decoration(|s| s.obfuscated = true),
        'l' => Code::Decoration(|s| s.bold = true),
        'm' => Code::Decoration(|s| s.strikethrough = true),
        'n' => Code::Decoration(|s| s.underlined = true),
        'o' => Code::Decoration(|s| s.italic = true),
        'r' => Code::Reset,
        _ => return None,
    };
    Some((mlen + code.len_utf8(), parsed))
}

/// Accumulates one styled JSON text-component line: one running style across every segment,
/// a colour code clears decorations, and `&r` clears everything.
#[derive(Default)]
pub struct Line {
    nodes: Vec<Value>,
    style: Style,
}

impl Line {
    /// Literal text in the running style.
    pub fn plain(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let mut map = Map::new();
        map.insert("text".to_string(), Value::String(s.to_string()));
        if let Some(ref c) = self.style.color {
            map.insert("color".to_string(), Value::String(c.clone()));
        }
        if self.style.bold {
            map.insert("bold".to_string(), Value::Bool(true));
        }
        if self.style.italic {
            map.insert("italic".to_string(), Value::Bool(true));
        }
        if self.style.underlined {
            map.insert("underlined".to_string(), Value::Bool(true));
        }
        if self.style.strikethrough {
            map.insert("strikethrough".to_string(), Value::Bool(true));
        }
        if self.style.obfuscated {
            map.insert("obfuscated".to_string(), Value::Bool(true));
        }
        self.nodes.push(Value::Object(map));
    }

    /// A pre-built JSON component — styling it carries is its own; the running line
    /// style is not merged over it.
    pub fn node(&mut self, value: Value) {
        self.nodes.push(value);
    }

    /// Text that may carry legacy and hex codes, applied per `set`.
    pub fn coded(&mut self, s: &str, set: CodeSet) {
        if !set.legacy && !set.rgb {
            self.plain(s);
            return;
        }
        let mut run = 0;
        let mut i = 0;
        while let Some(c) = s[i..].chars().next() {
            if c == '&' || c == '§' {
                if let Some((n, code)) = parse_code(&s[i..], set) {
                    self.plain(&s[run..i]);
                    self.apply(code);
                    i += n;
                    run = i;
                    continue;
                }
            }
            i += c.len_utf8();
        }
        self.plain(&s[run..]);
    }

    fn apply(&mut self, code: Code) {
        match code {
            Code::Colour(idx) => self.set_colour(idx),
            Code::Rgb(rgb) => {
                self.style = Style {
                    color: Some(format!("#{rgb:06X}")),
                    ..Style::default()
                };
            }
            Code::Decoration(set) => set(&mut self.style),
            Code::Reset => self.style = Style::default(),
        }
    }

    /// Set a legacy colour by hex index (`0..16`), clearing active decorations.
    pub fn set_colour(&mut self, idx: usize) {
        self.style = Style {
            color: Some(LEGACY_COLORS[idx].to_string()),
            ..Style::default()
        };
    }

    pub fn finish(self) -> Value {
        if self.nodes.is_empty() {
            json!({ "text": "" })
        } else {
            json!({ "text": "", "extra": self.nodes })
        }
    }
}

/// Legacy `&`/`§` text as a JSON text component string.
pub fn legacy_json(s: &str) -> String {
    let mut line = Line::default();
    line.coded(s, TRUSTED);
    line.finish().to_string()
}

/// Plain literal JSON text component string.
pub fn literal_json(s: &str) -> String {
    json!({ "text": s }).to_string()
}

/// Named-colour literal JSON text component string.
pub fn literal_colored_json(s: &str, color: &str) -> String {
    json!({ "text": s, "color": color }).to_string()
}

/// Named-colour translatable JSON text component string.
pub fn translatable_colored_json(key: &str, color: &str) -> String {
    json!({ "translate": key, "color": color }).to_string()
}

/// Parse a JSON component string from the host (`player::chat_name`).
pub fn parse_json_component(json: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(json).ok()?;
    (v.is_object() || v.is_string() || v.is_array()).then_some(v)
}

/// LPC and PlaceholderAPI TeamsExpansion tokens the formats use.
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

/// Scoreboard team metadata as the chat line reads it: the name, the legacy prefix and
/// suffix, and the `§<code>` colour.
pub struct Team {
    pub name: String,
    pub prefix: String,
    pub suffix: String,
    pub color: Option<char>,
}

/// The sender as the chat formatter sees them.
pub struct Speaker<'a> {
    /// The profile name.
    pub name: &'a str,
    /// Optional JSON component chat identity (`set-chat-name`), shown instead of `name` for
    /// `{name}` with no team colour, prefix or suffix around it. `None` = the profile name.
    pub identity: Option<Value>,
    /// Rank `prefix` (`""` without a snapshot).
    pub prefix: &'a str,
    /// Rank `suffix`.
    pub suffix: &'a str,
    /// Scoreboard team; `None` while `identity` overrides the name.
    pub team: Option<&'a Team>,
    /// `lpc.colorcodes` verdict on the sender.
    pub colour_codes: bool,
    /// `lpc.rgbcodes` verdict on the sender.
    pub rgb_codes: bool,
}

/// Strip `§` formatting sequences (`§0-9a-fk-or`, `§#RRGGBB`, `§x§R§R§G§G§B§B`)
/// and any stray `§` from plain log text so chat logs stay clean.
pub fn sanitize(message: &str) -> String {
    if !message.contains('§') {
        return message.to_string();
    }
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while let Some(c) = message[i..].chars().next() {
        if c == '§' {
            if let Some((n, _)) = parse_code(&message[i..], TRUSTED) {
                i += n;
                continue;
            }
            i += c.len_utf8();
            continue;
        }
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Render `{message}`: server-injected `§` codes (e.g. from `chatcolor` at `Priority::High`;
/// clients cannot send `§` because the server rejects it before `AsyncChat`) are applied as
/// trusted formatting (`§0-9a-fk-or` and `§#RRGGBB`), while user-typed `&` / `&#RRGGBB` codes
/// remain strictly gated by `message_set` (`lpc.colorcodes` / `lpc.rgbcodes`).
fn render_message(line: &mut Line, message: &str, message_set: CodeSet) {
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

/// Render one formatted chat line: the group's format with its placeholders replaced,
/// styled in a single pass into a JSON text component.
pub fn render_line(template: &str, speaker: &Speaker, message: &str) -> Value {
    let message_set = CodeSet {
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

    /// Plain text of a JSON component tree, in order.
    fn plain(t: &Value) -> String {
        leaves(t).into_iter().map(|(s, _)| s).collect()
    }

    /// `(text, colour)` for every non-empty leaf, colour as the leaf's own style.
    fn leaves(t: &Value) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        collect(t, &mut out);
        out
    }

    fn collect(t: &Value, out: &mut Vec<(String, Option<String>)>) {
        if let Some(s) = t.as_str() {
            if !s.is_empty() {
                out.push((s.to_string(), None));
            }
            return;
        }
        if let Some(obj) = t.as_object() {
            if let Some(s) = obj.get("text").and_then(Value::as_str)
                && !s.is_empty()
            {
                let color = obj.get("color").and_then(Value::as_str).map(str::to_string);
                out.push((s.to_string(), color));
            }
            if let Some(extra) = obj.get("extra").and_then(Value::as_array) {
                for child in extra {
                    collect(child, out);
                }
            }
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
        assert_eq!(leaves(&t)[0].1.as_deref(), Some("red"));
    }

    #[test]
    fn rgb_and_server_section_codes_render_hex_and_decorations() {
        let s = speaker("Ann", None);
        // User-typed hex stays literal without rgb permission.
        let t = render_line("{message}", &s, "&#37cfecHi");
        assert_eq!(plain(&t), "&#37cfecHi");

        // Server-injected `§#RRGGBB` and `§l` always render as trusted formatting.
        let t = render_line("{message}", &s, "§#37cfec§lHi");
        assert_eq!(plain(&t), "Hi");
        let extra = t.get("extra").unwrap().as_array().unwrap();
        assert_eq!(extra[0].get("color").and_then(Value::as_str), Some("#37CFEC"));
        assert_eq!(extra[0].get("bold").and_then(Value::as_bool), Some(true));

        // RGB permission enables both `&#RRGGBB` and `&x&R&R&G&G&B&B`.
        let rgb = Speaker { rgb_codes: true, ..speaker("Ann", None) };
        let t2 = render_line("{message}", &rgb, "&x&0&0&f&f&0&0Go");
        assert_eq!(plain(&t2), "Go");
        assert_eq!(leaves(&t2)[0].1.as_deref(), Some("#00FF00"));
    }

    #[test]
    fn team_placeholders_render_colour_and_prefix() {
        let team = Team { name: "red".into(), prefix: "§c[R] ".into(), suffix: String::new(), color: Some('c') };
        let s = Speaker { prefix: "&c[ADMIN] &r", ..speaker("Alice", Some(&team)) };
        let t = render_line("<{prefix}&r%team_color%%team_prefix%{name}&f> &7{message}", &s, "hi");
        assert_eq!(plain(&t), "<[ADMIN] [R] Alice> hi");
        let got = leaves(&t);
        let alice = got.iter().find(|(text, _)| text == "Alice").expect("name leaf");
        assert_eq!(alice.1.as_deref(), Some("red"));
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
        let identity = parse_json_component(r#"{"text":"Mask","obfuscated":true,"hover_event":{"action":"show_text","value":{"text":"Hidden"}}}"#).unwrap();
        let s = Speaker { identity: Some(identity), ..speaker("Real", None) };
        let t = render_line("<{name}> {message}", &s, "x");
        assert_eq!(plain(&t), "<Mask> x");
        let extra = t.get("extra").unwrap().as_array().unwrap();
        let mask = extra.iter().find(|n| n.get("text").and_then(Value::as_str) == Some("Mask")).unwrap();
        assert_eq!(mask.get("obfuscated").and_then(Value::as_bool), Some(true));
        assert!(mask.get("hover_event").is_some());
    }

    #[test]
    fn section_signs_are_stripped_from_chat_text() {
        assert_eq!(sanitize("a§cb"), "ab");
        assert_eq!(sanitize("§4HOLA"), "HOLA");
        assert_eq!(sanitize("§#FF8800§lTest"), "Test");
        assert_eq!(sanitize("§x§0§0§f§f§0§0Go"), "Go");
        assert_eq!(sanitize("§#日本語"), "#日本語");
        assert_eq!(sanitize("hi§"), "hi");
        assert_eq!(sanitize("§zplain"), "zplain");
        assert_eq!(sanitize("&cred"), "&cred");
        assert_eq!(sanitize("hello"), "hello");
    }

    #[test]
    fn trusted_section_codes_apply_while_user_ampersand_codes_stay_gated() {
        let s = speaker("Ann", None);
        // Server-injected `§c` and `§#FF8800` (from chatcolor) apply even without lpc.colorcodes/rgbcodes,
        // while user-typed `&a` stays literal.
        let t = render_line("{message}", &s, "§chi &abob");
        assert_eq!(plain(&t), "hi &abob");
        assert_eq!(leaves(&t)[0].1.as_deref(), Some("red"));

        let t_hex = render_line("{message}", &s, "§#FF8800orange");
        assert_eq!(plain(&t_hex), "orange");
        assert_eq!(leaves(&t_hex)[0].1.as_deref(), Some("#FF8800"));

        // Multi-byte UTF-8 after `§#` must not panic.
        let t_utf8 = render_line("{message}", &s, "§#日本語テスト");
        assert_eq!(plain(&t_utf8), "§#日本語テスト");
    }
}
