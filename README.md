# beichen-chat

Independent Rust/WASM chat plugin for BeichenMC with LPC-compatible formats, unsigned delivery, `@` team routing, and `/chat` team mode.

Target runtime: **BeichenMC `v0.3.0-mc26.4`** (`beichenmc:plugin` WIT / `wasm32-wasip2`).

## Build

```bash
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
```

Output component: `target/wasm32-wasip2/release/chat.wasm`

## Interoperability Notice

This is an independent Rust implementation built for BeichenMC. No upstream source code is copied or bundled. It is not affiliated with or endorsed by the authors of LPC, FreedomChat, or AutoTeamChat.

## License

MIT License (see `LICENSE`).
