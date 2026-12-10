//! chat — Chat line formatting, unsigned system-chat delivery,
//! the `@` team route and `/chat` team mode. The line format is
//! `format.rs`, the settings `config.rs`; this file makes the host calls.
//!
//! - **Delivery.** `AsyncChat` at `Highest`, ignoring cancelled lines. The dispatcher merges the
//!   result of `Highest` (and game-mode / colorizer listeners at `Normal` / `High` before it); a
//!   `Monitor` handler's result is discarded, so a line taken over at monitor would still reach the
//!   vanilla signed path. A line this guest takes over is cancelled (the host then skips the vanilla
//!   `PlayerChat`).
//! - **Order, as the host had it** (`chat.rs` before this guest): AutoTeamChat team mode first, which
//!   also runs with `enabled` off; then, when `enabled`, the `@` route, else the LPC line.
//! - **Deferred work.** `/teammsg` (`player.perform-command`) runs the command dispatch, which reaches
//!   other guests' listeners, and a spam count can kick the sender. Neither runs inside the chat
//!   dispatch still on the stack: they are queued and run by the next tick's task (`Deferred`).
//!   The team message therefore reaches its receivers one tick after the line; the cancel does not wait.
//! - **Channel state.** `/chat team` membership is kept here and mirrored to the host with
//!   `player.set-chat-team-channel`: the UHC FAQ gate reads it through `server.chat-auto-team-chat`.
//!   The `team_prefix` is published with `server.set-chat-team-prefix` (`none` while `enabled` is off).
//!
//! Config: `plugins/chat/config.yml`, see `config.rs`. Missing keys use the deployed defaults.

mod bindings;
mod config;
mod format;

use std::collections::BTreeSet;

use parking_lot::Mutex;

use beichen_plugin_types::legacy::{Line, TRUSTED};
use bindings::beichenmc::plugin::commands::CommandSender;
use bindings::beichenmc::plugin::events::{self, Event, EventKind};
use bindings::beichenmc::plugin::types::{ChatTarget, Priority};
use bindings::beichenmc::plugin::{log, player, scheduler, scoreboard, server, storage};
use bindings::Guest;
use mc_protocol::text::Text;

/// The config file in the plugin's data directory (`plugins/chat/`).
const CONFIG_FILE: &str = "config.yml";

/// `plugin.yml` `permission` of `chat` (the `/teammsg` node): Bukkit's default for it is op.
const TEAMMSG_NODE: &str = "minecraft.command.teammsg";
/// LPC's colour-code nodes: both default to false.
const COLOUR_CODES_NODE: &str = "lpc.colorcodes";
const RGB_CODES_NODE: &str = "lpc.rgbcodes";

/// `plugin.yml` `usage: /chat <all|team>`: Bukkit prints it when `onCommand` returns false.
const CHAT_USAGE: &str = "/chat <all|team>";
/// Paper `messages.no-permission` (`config/paper-global.yml:79`), which `Command.testPermission` sends (red).
const NO_PERMISSION: &str = "I'm sorry, but you do not have permission to perform this command. Please contact the server administrators if you believe that this is in error.";
/// Brigadier's answer to a `/teammsg` with no message argument.
const INCORRECT_ARGUMENT: &str = "Incorrect argument for command";

/// Work the chat handler queues for the next tick, because it cannot run inside the `AsyncChat`
/// dispatch: a command dispatch re-enters the plugin host, and a kick removes the sender mid-line.
enum Deferred {
    /// `Player.performCommand`; `output` sends the printed lines to the sender (the `@` route does,
    /// AutoTeamChat's `performCommand` does not).
    Command { player: String, command: String, output: bool },
    /// `broadcastChatMessage`'s spam count for a line this guest delivered.
    Spam { player: String },
}

struct State {
    config: config::Config,
    /// AutoTeamChat's `teamChatPlayers`, by player id. Mirrored to the host for the FAQ gate.
    team_chat: BTreeSet<String>,
    /// Queued by `defer`, drained by `on_task`.
    deferred: Vec<Deferred>,
}

/// Never held across a host call: a host call can re-enter the guest, and this mutex is not reentrant.
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock();
    let state = guard.get_or_insert_with(|| State {
        config: config::Config::default(),
        team_chat: BTreeSet::new(),
        deferred: Vec::new(),
    });
    f(state)
}

/// Queue `item` for the next tick. One task is scheduled per batch: only the first item of an empty
/// queue schedules it.
fn defer(item: Deferred) {
    let schedule = with_state(|s| {
        let first = s.deferred.is_empty();
        s.deferred.push(item);
        first
    });
    if schedule {
        let _ = scheduler::run_task_later(1);
    }
}

/// Legacy `&`/`§` text as a component (Spigot `sendMessage`: `§` codes become styles).
fn legacy(s: &str) -> Text {
    let mut line = Line::default();
    line.coded(s, TRUSTED);
    line.finish()
}

/// `Text` → the JSON component the host's `send-chat` takes.
fn text_json(t: &Text) -> String {
    serde_json::to_string(&mc_nbt::nbt_to_json(&t.to_nbt())).unwrap_or_default()
}

/// JSON component → `Text` (the chat-name answer the host stores as JSON).
fn json_text(json: &str) -> Option<Text> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    Text::from_nbt(&mc_nbt::json_to_nbt(&v)).ok()
}

/// One system line to one player.
fn tell(player: &str, content: &Text) {
    server::send_chat(&ChatTarget::Player(player.to_string()), &text_json(content));
}

/// The profile name of an online player, `None` when offline.
fn profile_name(player: &str) -> Option<String> {
    player::online_players()
        .into_iter()
        .find(|p| p.player == player)
        .map(|p| p.name)
}

fn in_team_channel(player: &str) -> bool {
    with_state(|s| s.team_chat.contains(player))
}

/// Set the `/chat team` channel of `player` and mirror it to the host.
fn set_team_channel(player: &str, on: bool) {
    with_state(|s| {
        if on {
            s.team_chat.insert(player.to_string());
        } else {
            s.team_chat.remove(player);
        }
    });
    player::set_chat_team_channel(player, on);
}

/// The LPC line to every player as unsigned system chat (FreedomChat `rewrite-chat`).
/// `false` when the sender is not online.
fn broadcast(player: &str, message: &str) -> bool {
    let Some(name) = profile_name(player) else {
        return false;
    };
    let log_message = format::sanitize(message);
    let identity = player::chat_name(player).as_deref().and_then(json_text);
    // While the mode overrides the identity the team block is dropped too: a team colour or
    // prefix would betray who the garbled nick is (`chat.rs` `speaker_of` before this guest).
    let team = if identity.is_some() {
        None
    } else {
        scoreboard::player_team(player).map(|info| format::Team {
            name: info.name,
            prefix: info.prefix,
            suffix: info.suffix,
            color: info.color,
        })
    };
    let group = player::primary_group(player);
    let primary_group = group.as_deref().unwrap_or("default");
    let prefix = scoreboard::rank_prefix(player).unwrap_or_default();
    let suffix = scoreboard::rank_suffix(player).unwrap_or_default();
    let template = with_state(|s| s.config.template_for(primary_group).to_string());
    let speaker = format::Speaker {
        name: &name,
        identity,
        prefix: &prefix,
        suffix: &suffix,
        team: team.as_ref(),
        colour_codes: player::has_permission(player, COLOUR_CODES_NODE),
        rgb_codes: player::has_permission(player, RGB_CODES_NODE),
    };
    let line = format::render_line(&template, &speaker, message);
    log::log(log::Level::Info, &format!("<{name}> {log_message}"));
    server::send_chat(&ChatTarget::All, &text_json(&line));
    true
}

/// `AutoTeamChat` team mode (`PluginListener.onPlayerChat`): a player in team mode sends the line to
/// their team; without a team they are moved back to all chat with the plugin's message.
enum AutoTeam {
    NotInTeamMode,
    /// Queued as `/teammsg` (`Deferred::Command`).
    Sent,
    /// Team mode without a team: reverted to all chat; the line goes out as public chat.
    Reverted,
}

fn auto_team_chat(player: &str, message: &str) -> AutoTeam {
    if !in_team_channel(player) {
        return AutoTeam::NotInTeamMode;
    }
    if scoreboard::player_team(player).is_none() {
        tell(player, &legacy("You're not on a team. You've been moved to \u{a7}bALL\u{a7}r chat."));
        set_team_channel(player, false);
        return AutoTeam::Reverted;
    }
    // The plugin runs the command after the chat event (`performCommand` one tick later).
    defer(Deferred::Command {
        player: player.to_string(),
        command: format!("teammsg {message}"),
        output: false,
    });
    AutoTeam::Sent
}

/// The `@` route (`chat::deliver`): the text after the team prefix goes out as `/teammsg`.
fn team_route(player: &str, text: &str) {
    if text.is_empty() {
        tell(player, &Text::literal(INCORRECT_ARGUMENT).named("red"));
        return;
    }
    // `TeamMsgCommand`'s not-on-team error, sent red as the host sent it.
    if scoreboard::player_team(player).is_none() {
        tell(player, &Text::translatable("commands.teammsg.failed.noteam").named("red"));
        return;
    }
    defer(Deferred::Command {
        player: player.to_string(),
        command: format!("teammsg {text}"),
        output: true,
    });
}

/// Whether the chat plugin took the line over (it cancels the line then). A line it leaves alone
/// goes to the vanilla signed broadcast.
fn chat_line(player: &str, message: &str) -> bool {
    let (enabled, team_prefix) = with_state(|s| (s.config.enabled, s.config.team_prefix.clone()));
    match auto_team_chat(player, message) {
        AutoTeam::Sent => return true,
        AutoTeam::Reverted if enabled => return broadcast(player, message),
        AutoTeam::Reverted | AutoTeam::NotInTeamMode => {}
    }
    if !enabled {
        return false;
    }
    match message.strip_prefix(team_prefix.as_str()) {
        Some(text) if !team_prefix.is_empty() => {
            team_route(player, text);
            true
        }
        _ => broadcast(player, message),
    }
}

/// One `AsyncChat` line: `true` when the chat plugin delivered it (and it counts toward spam).
fn on_chat(player: &str, message: &str) -> bool {
    let handled = chat_line(player, message);
    if handled {
        defer(Deferred::Spam { player: player.to_string() });
    }
    handled
}

/// `PluginCommands.joinAllChat`.
fn join_all(player: &str) {
    if !in_team_channel(player) {
        tell(player, &legacy("You are already in all chat!"));
        return;
    }
    set_team_channel(player, false);
    tell(player, &legacy("You are now in \u{a7}bALL\u{a7}r chat"));
}

/// `PluginCommands.joinTeamChat`: refused without a scoreboard team, the mode unchanged then.
fn join_team(player: &str) {
    if in_team_channel(player) {
        tell(player, &legacy("You are already in team chat!"));
        return;
    }
    if scoreboard::player_team(player).is_none() {
        tell(player, &legacy("You're not on a team! Join a team before using team chat."));
        return;
    }
    set_team_channel(player, true);
    tell(player, &legacy("You are now in \u{a7}aTEAM\u{a7}r chat"));
}

/// `PluginCommands.onCommand` for `/chat` and `/autoteamchat:chat`. A console sender gets the usage
/// lines (Bukkit prints them when `onCommand` returns false). Players pass the `teammsg` permission
/// check first, as `Command.testPermission` runs before the plugin.
fn channel_command(sender: &CommandSender, args: &[String]) {
    let Some(player) = sender.player.as_deref() else {
        for line in ["Only players can use this command.", CHAT_USAGE] {
            server::send_chat(&ChatTarget::Console, &text_json(&Text::literal(line)));
        }
        return;
    };
    if !player::has_permission(player, TEAMMSG_NODE) {
        tell(player, &Text::literal(NO_PERMISSION).named("red"));
        return;
    }
    match args.first().map(|a| a.to_ascii_lowercase()).as_deref() {
        // No argument flips the mode.
        None => {
            if in_team_channel(player) {
                join_all(player);
            } else {
                join_team(player);
            }
        }
        Some("all" | "a") => join_all(player),
        Some("team" | "t") => join_team(player),
        Some(_) => {
            tell(player, &legacy("That is not a valid chat channel! Usage:\n \u{a7}b/chat team\n/chat all"));
            tell(player, &Text::literal(CHAT_USAGE));
        }
    }
}

struct Chat;

impl Guest for Chat {
    fn on_enable() {
        // Highest: runs after game-mode chat/team/spectator handlers (Normal) and chat colorizers
        // (High), while its result is still merged (Monitor's is discarded). Ignore cancelled: a
        // line another listener already took over is not delivered twice.
        events::register(EventKind::AsyncChat, Priority::Highest, true);
        events::register(EventKind::PlayerQuit, Priority::Monitor, false);
        let config = match storage::read_config(CONFIG_FILE) {
            Some(text) => config::Config::from_yaml_over_defaults(&text).unwrap_or_else(|e| {
                log::log(log::Level::Warn, &format!("chat: {CONFIG_FILE} unreadable ({e}), using the defaults"));
                config::Config::default()
            }),
            None => config::Config::default(),
        };
        server::set_chat_team_prefix(config.enabled.then_some(config.team_prefix.as_str()));
        *STATE.lock() = Some(State {
            config,
            team_chat: BTreeSet::new(),
            deferred: Vec::new(),
        });
    }

    fn on_event(_handler: u32, event: Event) -> Event {
        match event {
            Event::AsyncChat(mut e) => {
                if on_chat(&e.player, &e.message) {
                    e.cancelled = true;
                }
                Event::AsyncChat(e)
            }
            Event::PlayerQuit(e) => {
                with_state(|s| {
                    s.team_chat.remove(&e.player);
                });
                Event::PlayerQuit(e)
            }
            other => other,
        }
    }

    fn on_command(sender: CommandSender, name: String, args: Vec<String>) -> bool {
        if !matches!(name.as_str(), "chat" | "autoteamchat:chat") {
            return false;
        }
        channel_command(&sender, &args);
        true
    }

    fn on_task(_task: u32) {
        // Drained outside any chat dispatch: the queue is taken, so work a command queues while
        // running schedules its own task.
        let items = with_state(|s| std::mem::take(&mut s.deferred));
        for item in items {
            match item {
                Deferred::Command { player, command, output } => {
                    let printed = player::perform_command(&player, &command);
                    if output {
                        for line in printed.lines() {
                            tell(&player, &Text::literal(line).named("red"));
                        }
                    }
                }
                Deferred::Spam { player } => player::count_chat_spam(&player),
            }
        }
    }

    fn on_disable() {}

    fn on_tab_complete(_sender: CommandSender, label: String, args: Vec<String>) -> Vec<String> {
        if !matches!(label.as_str(), "chat" | "autoteamchat:chat") || args.len() > 1 {
            return Vec::new();
        }
        let typed = args.first().map(|a| a.to_ascii_lowercase()).unwrap_or_default();
        ["all", "team"]
            .into_iter()
            .filter(|word| word.starts_with(typed.as_str()))
            .map(str::to_string)
            .collect()
    }
}

bindings::export!(Chat with_types_in bindings);
