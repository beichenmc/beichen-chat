//! Integration tests for the `chat` guest (`plugins/chat`): LPC-compatible chat line
//! formatting, unsigned system-chat delivery, team chat (`@` → `/teammsg`, `/tm`), and `/chat`
//! channel mode. Extracted from the host's former `crates/testkit/tests/chat_format.rs`.
//!
//! Covers `chat-format`, `group-formats`, `team_prefix`, `enabled`, and `/chat <all|team>`.
//!
//! The guest is staged from `BEICHEN_PLUGIN_WASM_DIR` (a Cargo target dir: the guest lives at
//! `<dir>/wasm32-wasip2/{release,debug}/chat.wasm`). The tests skip when it is not built;
//! `BEICHEN_REQUIRE_PLUGIN_WASM=1` makes that a failure.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use beichen_net::{NetEvent, offline_uuid};
use beichen_player::PermSnapshot;
use beichen_plugin_types::host::TeamOp;
use beichen_server::plugins::api::Api;
use beichen_server::plugins::ctx::PluginState;
use beichen_testkit::{FakeClient, TestServer};
use mc_nbt::Tag;
use mc_protocol::packets::play_clientbound_ui as up;
use mc_protocol::text::{Text, TextArg, TextColor, TextContent};

/// `plugin.yml` permission of `/chat` (the `/teammsg` node).
const TEAMMSG: &str = "minecraft.command.teammsg";
/// Paper `messages.no-permission` (`config/paper-global.yml:79`).
const NO_PERMISSION: &str = "I'm sorry, but you do not have permission to perform this command. Please contact the server administrators if you believe that this is in error.";
/// AutoTeamChat's team-mode revert (`PluginListener`).
const REVERTED: &str = "You're not on a team. You've been moved to ALL chat.";
/// Chat on, as the Meetups profile configures it (`chat/config.yml`).
const ENABLED: &str = "enabled: true\n";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/profiles")
}

/// Boot the `test-chat` fixture with `config` as the guest's `chat/config.yml` (`None`: no file, so
/// the defaults, `enabled: false`), then install the guest. `None` when the guest is not built.
fn boot(config: Option<&str>) -> Option<TestServer> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let built = ["release", "debug"]
        .into_iter()
        .any(|p| beichen_testkit::plugin_wasm_dir(&root).join(p).join("chat.wasm").is_file());
    if !built {
        assert!(
            std::env::var("BEICHEN_REQUIRE_PLUGIN_WASM").is_err(),
            "the chat guest is not built and BEICHEN_REQUIRE_PLUGIN_WASM is set: \
             (cd plugins && cargo build --release -p chat --target wasm32-wasip2)"
        );
        eprintln!("skipping: chat.wasm absent");
        return None;
    }
    let mut srv = TestServer::with_profile_dir("test-chat", fixtures_dir()).expect("boot the chat fixture");
    if let Some(text) = config {
        let dir = srv.server.core.config.plugins_dir.clone().expect("the staged plugins dir").join("chat");
        std::fs::create_dir_all(&dir).expect("chat data dir");
        std::fs::write(dir.join("config.yml"), text).expect("write chat config");
    }
    beichen_server::plugins::install(&mut srv.server);
    srv.setup_platform();
    Some(srv)
}

/// A LuckPerms snapshot for a `default`-group player with these user rows.
fn snapshot(user_rows: &[(&str, bool)]) -> Arc<PermSnapshot> {
    Arc::new(PermSnapshot::from_nodes(user_rows.iter().copied()))
}

/// A snapshot whose prefix the guest would resolve from `prefix.<n>.<text>`: the fixture sets the
/// prefix directly, since `from_nodes` keeps only the nodes.
fn snapshot_with_prefix(user_rows: &[(&str, bool)], prefix: &str) -> Arc<PermSnapshot> {
    Arc::new(PermSnapshot::new(
        user_rows.iter().map(|(n, v)| (n.to_string(), *v)),
        "default".to_string(),
        Some(prefix.to_string()),
        None,
        0,
    ))
}

fn grant(srv: &mut TestServer, name: &str, perms: Arc<PermSnapshot>) {
    srv.server.set_player_perms(offline_uuid(name), Some(Arc::unwrap_or_clone(perms)));
    srv.tick();
}

/// Scoreboard team `team` (colour `color`, prefix `prefix`) with `members`,
/// applied through the Meetups host the way a round does.
fn team(srv: &mut TestServer, team: &str, prefix: &str, color: &'static str, members: &[&str]) {
    let mut ops = vec![TeamOp::Upsert {
        name: team.into(),
        prefix: prefix.into(),
        color: Cow::Borrowed(color),
        friendly_fire: false,
        nametag: Default::default(),
    }];
    ops.extend(members.iter().map(|m| TeamOp::AddMember {
        team: team.into(),
        entry: (*m).into(),
    }));
    apply_ops(srv, &ops);
}

/// Take `name` off `team`, as a round's team reset does.
fn leave(srv: &mut TestServer, team: &str, name: &str) {
    apply_ops(
        srv,
        &[TeamOp::RemoveMember {
            team: team.into(),
            entry: name.into(),
        }],
    );
}

/// The host's guest API against this server: `plugins/api` is the one implementation the wasm
/// bridge calls.
fn apply_ops(srv: &mut TestServer, ops: &[TeamOp]) {
    let store = srv.server.core.config.world_dir.join("meetups");
    let mut state = PluginState::load(store, srv.server.core.config.rng_seed);
    let mut api = Api::new(&mut srv.server, &mut state, "meetups");
    api.apply_team_ops(ops);
}

/// Pump every client so the frames the server has sent are in its journal.
fn settle(srv: &mut TestServer, clients: &mut [&mut FakeClient]) {
    for c in clients.iter_mut() {
        c.sync(srv, 10);
    }
}

/// Plain text of a component tree, in order.
fn plain(t: &Text) -> String {
    let mut out = match &t.content {
        TextContent::Text(s) => s.clone(),
        _ => String::new(),
    };
    for child in &t.extra {
        out.push_str(&plain(child));
    }
    out
}

/// `(text, colour)` for every non-empty leaf; a leaf without its own colour
/// inherits its parent's.
fn leaves(t: &Text, inherited: Option<TextColor>) -> Vec<(String, Option<TextColor>)> {
    let colour = t.style.color.or(inherited);
    let mut out = Vec::new();
    if let TextContent::Text(s) = &t.content {
        if !s.is_empty() {
            out.push((s.clone(), colour));
        }
    }
    for child in &t.extra {
        out.extend(leaves(child, colour));
    }
    out
}

/// Every system line a client has received, oldest first.
fn system_lines(c: &FakeClient) -> Vec<Text> {
    c.all::<up::SystemChat>()
        .into_iter()
        .map(|s| s.content)
        .collect()
}

fn last_system(c: &FakeClient) -> Text {
    system_lines(c).pop().expect("a system chat line")
}

/// The line `text` (plain), if the client received it.
fn find_line(c: &FakeClient, text: &str) -> Text {
    system_lines(c)
        .into_iter()
        .find(|l| plain(l) == text)
        .unwrap_or_else(|| panic!("{} never received {text:?}", c.name))
}

/// `(translation key, args)` of a translatable line.
fn translatable(t: &Text) -> (String, Vec<Text>) {
    match &t.content {
        TextContent::Translatable { key, args, .. } => {
            let args = args
                .iter()
                .map(|a| match a {
                    TextArg::Component(c) => (**c).clone(),
                    // A plain-text component collapses to an NBT string on the wire.
                    TextArg::Primitive(Tag::String(s)) => Text::literal(s.clone()),
                    TextArg::Primitive(other) => panic!("unexpected chat arg {other:?}"),
                })
                .collect();
            (key.clone(), args)
        }
        other => panic!("expected a translatable line, got {other:?}"),
    }
}

/// A public LPC line is plain text, never a translatable team line.
fn is_public(t: &Text) -> bool {
    matches!(t.content, TextContent::Text(_))
}

#[test]
fn lpc_line_carries_the_group_format_prefix_and_team_colour() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    grant(&mut srv, "Alice", snapshot_with_prefix(&[], "&c[ADMIN] &r"));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice"]);

    alice.chat_send(&mut srv, "hi");
    settle(&mut srv, &mut [&mut alice]);

    let line = last_system(&alice);
    // `default` group format (LPC/config.yml): <prefix>&r team_color team_prefix team_color name …> msg
    assert_eq!(plain(&line), "<[ADMIN] [R] Alice> hi");
    let name = leaves(&line, None)
        .into_iter()
        .find(|(text, _)| text == "Alice")
        .expect("name leaf");
    assert_eq!(name.1, TextColor::named("red"), "team colour applies to the name");
    assert!(!alice.saw::<up::PlayerChat>(), "LPC chat is never a signed PlayerChat");
}

#[test]
fn chat_is_unsigned_system_chat_for_every_recipient() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");

    alice.chat_send(&mut srv, "hello");
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    assert_eq!(plain(&last_system(&alice)), "<Alice> hello");
    assert_eq!(plain(&last_system(&bob)), "<Alice> hello");
    assert!(!alice.saw::<up::PlayerChat>(), "sender got no PlayerChat");
    assert!(!bob.saw::<up::PlayerChat>(), "recipient got no PlayerChat");
}

#[test]
fn at_prefix_reaches_only_teammates_in_teammsg_form() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    let mut carol = FakeClient::connect(&mut srv, "Carol");
    let mut dan = FakeClient::connect(&mut srv, "Dan");
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);
    team(&mut srv, "blue", "§9[B] ", "blue", &["Carol"]);
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol, &mut dan]);
    let carol_before = system_lines(&carol).len();
    let dan_before = system_lines(&dan).len();

    alice.chat_send(&mut srv, "@hola");
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol, &mut dan]);

    // Teammate: `chat.type.team.text` (target, sender, content).
    let (key, args) = translatable(&last_system(&bob));
    assert_eq!(key, "chat.type.team.text");
    assert_eq!(args.len(), 3);
    assert_eq!(plain(&args[0]), "[red]");
    assert_eq!(plain(&args[1]), "[R] Alice");
    assert_eq!(plain(&args[2]), "hola");

    // Sender: `chat.type.team.sent`.
    let (key, args) = translatable(&last_system(&alice));
    assert_eq!(key, "chat.type.team.sent");
    assert_eq!(plain(&args[2]), "hola");

    // Off-team players see nothing; nobody gets a signed line.
    assert_eq!(system_lines(&carol).len(), carol_before, "other team hears nothing");
    assert_eq!(system_lines(&dan).len(), dan_before, "unteamed player hears nothing");
    assert!(!bob.saw::<up::PlayerChat>());
    assert!(!alice.saw::<up::PlayerChat>());
}

#[test]
fn at_prefix_without_a_team_is_refused_in_red() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut dan = FakeClient::connect(&mut srv, "Dan");
    team(&mut srv, "red", "§c[R] ", "red", &["Alice"]);
    settle(&mut srv, &mut [&mut alice, &mut dan]);
    let alice_before = system_lines(&alice).len();

    dan.chat_send(&mut srv, "@hi");
    settle(&mut srv, &mut [&mut alice, &mut dan]);

    let line = last_system(&dan);
    let (key, _) = translatable(&line);
    assert_eq!(key, "commands.teammsg.failed.noteam");
    assert_eq!(line.style.color, TextColor::named("red"));
    assert_eq!(system_lines(&alice).len(), alice_before, "no team message went out");
}

#[test]
fn tm_command_sends_the_same_team_line() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);

    alice.command(&mut srv, "tm yo");
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    let (key, args) = translatable(&last_system(&bob));
    assert_eq!(key, "chat.type.team.text");
    assert_eq!(plain(&args[2]), "yo");
}

#[test]
fn ampersand_codes_need_the_colour_permission() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");

    alice.chat_send(&mut srv, "&chi");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "<Alice> &chi", "literal without lpc.colorcodes");

    grant(&mut srv, "Alice", snapshot(&[("lpc.colorcodes", true)]));
    alice.chat_send(&mut srv, "&chi");
    settle(&mut srv, &mut [&mut alice]);
    let line = last_system(&alice);
    assert_eq!(plain(&line), "<Alice> hi");
    let coloured = leaves(&line, None)
        .into_iter()
        .find(|(text, _)| text == "hi")
        .expect("message leaf");
    assert_eq!(coloured.1, TextColor::named("red"));
}

#[test]
fn disabled_chat_keeps_vanilla_player_chat() {
    let Some(mut srv) = boot(None) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");

    alice.chat_send(&mut srv, "hi");
    settle(&mut srv, &mut [&mut alice]);

    assert!(alice.saw::<up::PlayerChat>(), "vanilla signed chat when [chat] is off");
}

// ---------------------------------------------------------------------------
// AutoTeamChat `/chat` channel mode
// ---------------------------------------------------------------------------

#[test]
fn chat_team_mode_routes_plain_lines_to_teammates_as_teammsg() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    let mut carol = FakeClient::connect(&mut srv, "Carol");
    let mut dan = FakeClient::connect(&mut srv, "Dan");
    grant(&mut srv, "Alice", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);
    team(&mut srv, "blue", "§9[B] ", "blue", &["Carol"]);
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol, &mut dan]);

    alice.command(&mut srv, "chat team");
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol, &mut dan]);
    assert_eq!(plain(&last_system(&alice)), "You are now in TEAM chat");
    let carol_before = system_lines(&carol).len();
    let dan_before = system_lines(&dan).len();

    alice.chat_send(&mut srv, "hola");
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol, &mut dan]);

    let (key, args) = translatable(&last_system(&bob));
    assert_eq!(key, "chat.type.team.text", "teammate gets the teammsg line");
    assert_eq!(plain(&args[2]), "hola");
    let (key, args) = translatable(&last_system(&alice));
    assert_eq!(key, "chat.type.team.sent", "sender gets the sent form");
    assert_eq!(plain(&args[2]), "hola");
    assert_eq!(system_lines(&carol).len(), carol_before, "other team hears nothing");
    assert_eq!(system_lines(&dan).len(), dan_before, "unteamed player hears nothing");
    assert!(!bob.saw::<up::PlayerChat>(), "no signed chat in team mode");

    // The plugin sends the line verbatim, so an `@` is not a route in team mode.
    alice.chat_send(&mut srv, "@x");
    settle(&mut srv, &mut [&mut alice, &mut bob]);
    let (_, args) = translatable(&last_system(&bob));
    assert_eq!(plain(&args[2]), "@x");
}

#[test]
fn chat_all_restores_public_lpc_chat() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    let mut carol = FakeClient::connect(&mut srv, "Carol");
    grant(&mut srv, "Alice", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol]);

    alice.command(&mut srv, "chat team");
    alice.command(&mut srv, "chat all");
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol]);
    assert_eq!(plain(&last_system(&alice)), "You are now in ALL chat");

    alice.chat_send(&mut srv, "hi");
    settle(&mut srv, &mut [&mut alice, &mut bob, &mut carol]);
    for c in [&bob, &carol] {
        let line = last_system(c);
        assert!(is_public(&line), "{} got public chat, not teammsg", c.name);
        assert_eq!(plain(&line), "<[R] Alice> hi");
    }
}

#[test]
fn chat_team_without_a_team_is_refused_and_leaves_the_mode_off() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut dan = FakeClient::connect(&mut srv, "Dan");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    grant(&mut srv, "Dan", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Bob"]);
    settle(&mut srv, &mut [&mut dan, &mut bob]);

    dan.command(&mut srv, "chat team");
    settle(&mut srv, &mut [&mut dan, &mut bob]);
    assert_eq!(plain(&last_system(&dan)), "You're not on a team! Join a team before using team chat.");
    assert!(srv.server.players.team_chat.is_empty(), "the mode is not entered");

    dan.chat_send(&mut srv, "hola");
    settle(&mut srv, &mut [&mut dan, &mut bob]);
    let line = last_system(&bob);
    assert!(is_public(&line), "plain chat stays public");
    assert_eq!(plain(&line), "<Dan> hola");
}

#[test]
fn team_mode_without_a_team_reverts_and_the_line_goes_public() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    grant(&mut srv, "Alice", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    alice.command(&mut srv, "chat team");
    leave(&mut srv, "red", "Alice");
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    alice.chat_send(&mut srv, "hi");
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    // The plugin's message, with AQUA "ALL" (`§b`) and a reset before " chat.".
    let revert = find_line(&alice, REVERTED);
    let all = leaves(&revert, None)
        .into_iter()
        .find(|(text, _)| text == "ALL")
        .expect("ALL leaf");
    assert_eq!(all.1, TextColor::named("aqua"));

    // The plugin hands the line back to the chat path, so it goes out publicly.
    let bob_line = last_system(&bob);
    assert!(is_public(&bob_line), "reverted line is public chat, not teammsg");
    assert_eq!(plain(&bob_line), "<Alice> hi");
    assert!(srv.server.players.team_chat.is_empty(), "reverted to all chat");

    // And the next line is ordinary public chat.
    alice.chat_send(&mut srv, "again");
    settle(&mut srv, &mut [&mut alice, &mut bob]);
    assert_eq!(plain(&last_system(&bob)), "<Alice> again");
}

#[test]
fn chat_toggle_and_aliases_follow_the_plugin() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    grant(&mut srv, "Alice", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice"]);
    settle(&mut srv, &mut [&mut alice]);

    // No argument: flip. Off → team.
    alice.command(&mut srv, "chat");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "You are now in TEAM chat");
    // On → all.
    alice.command(&mut srv, "chat");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "You are now in ALL chat");

    // Aliases `t` / `a`, and Bukkit's namespaced `autoteamchat:chat`.
    alice.command(&mut srv, "chat t");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "You are now in TEAM chat");
    alice.command(&mut srv, "autoteamchat:chat a");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "You are now in ALL chat");
    alice.command(&mut srv, "chat a");
    settle(&mut srv, &mut [&mut alice]);
    assert_eq!(plain(&last_system(&alice)), "You are already in all chat!");

    // An unknown channel: the plugin's message, then Bukkit's usage line.
    alice.command(&mut srv, "chat sideways");
    settle(&mut srv, &mut [&mut alice]);
    let lines = system_lines(&alice);
    let n = lines.len();
    assert_eq!(
        plain(&lines[n - 2]),
        "That is not a valid chat channel! Usage:\n /chat team\n/chat all"
    );
    assert_eq!(plain(&lines[n - 1]), "/chat <all|team>");
}

#[test]
fn chat_without_the_permission_is_denied_with_the_server_message() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut eve = FakeClient::connect(&mut srv, "Eve");
    settle(&mut srv, &mut [&mut eve]);

    eve.command(&mut srv, "chat team");
    settle(&mut srv, &mut [&mut eve]);

    let line = last_system(&eve);
    assert_eq!(plain(&line), NO_PERMISSION);
    assert_eq!(line.style.color, TextColor::named("red"));
    assert!(srv.server.players.team_chat.is_empty(), "a denied sender never enters the mode");
}

#[test]
fn team_mode_survives_a_rejoin_in_the_same_run() {
    let Some(mut srv) = boot(Some(ENABLED)) else { return };
    let mut alice = FakeClient::connect(&mut srv, "Alice");
    let mut bob = FakeClient::connect(&mut srv, "Bob");
    grant(&mut srv, "Alice", snapshot(&[(TEAMMSG, true)]));
    team(&mut srv, "red", "§c[R] ", "red", &["Alice", "Bob"]);
    settle(&mut srv, &mut [&mut alice, &mut bob]);
    alice.command(&mut srv, "chat team");
    settle(&mut srv, &mut [&mut alice, &mut bob]);

    // Quit: the guest's channel set has no quit listener, so it keeps the UUID (and the host mirror too).
    let conn = srv.player("Alice").conn_id;
    srv.inject(NetEvent::Disconnected(conn));
    srv.tick();
    assert!(
        srv.server.players.players.values().all(|p| p.identity.name != "Alice"),
        "Alice left"
    );
    assert!(
        srv.server.players.team_chat.contains(&offline_uuid("Alice")),
        "team mode is kept across the quit"
    );

    // Rejoin: plain chat is still teammsg.
    let mut alice2 = FakeClient::connect(&mut srv, "Alice");
    settle(&mut srv, &mut [&mut alice2, &mut bob]);
    alice2.chat_send(&mut srv, "back");
    settle(&mut srv, &mut [&mut alice2, &mut bob]);
    let (key, args) = translatable(&last_system(&bob));
    assert_eq!(key, "chat.type.team.text");
    assert_eq!(plain(&args[2]), "back");
}
