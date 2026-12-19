# Changelog

## 0.1.6 - 2026-12-19
- Strip complete `§` formatting sequences (`§0-9a-fk-or`, `§#RRGGBB`, `§x§R§R§G§G§B§B`) in `format::sanitize` for console logs without altering in-game chat rendering.
- Expand unit tests covering legacy codes, hex codes, stray `§`, multi-byte UTF-8, and literal `&` codes.

## 0.1.4 - 2026-12-17
- Accept LPC config key aliases `chat-format` (for `format`) and `group-formats` (for `group_formats`) when loading `config.yml`.
- Add unit test covering LPC `chat-format` and `group-formats` YAML alias parsing.

## 0.1.3 - 2026-12-10
- Use `server::get_player_info` instead of scanning all online players, drop `mc-protocol` and `mc-nbt` dependencies, and shrink release WASM binary and stack size.

## 0.1.2 - 2026-12-10
- Clean up `/chat team` channel membership on `PlayerQuit` so disconnecting players do not leak `team_chat` entries or desynchronize with host state on reconnect.
- Add unit tests for `render_message` covering server-injected `§` legacy/hex codes, gated `&` codes, and multi-byte UTF-8 safety.
