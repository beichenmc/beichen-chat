# Changelog

## 0.1.2 - 2026-12-10
- Clean up `/chat team` channel membership on `PlayerQuit` so disconnecting players do not leak `team_chat` entries or desynchronize with host state on reconnect.
- Add unit tests for `render_message` covering server-injected `§` legacy/hex codes, gated `&` codes, and multi-byte UTF-8 safety.
