# Agent guide: adam-tui

`CLAUDE.md` is a symlink to this file. What this is and the commands: [README.md](README.md).

Load the `aa-ssdlc` skill before any change, and `aa-hexagonal` before a new port or adapter (`npx skills add vaam-apps/aa-ssdlc`).

- Words from a model, a server or a file go through `clean` or `line` before they reach the screen.
- What waits for a yes is shown whole, or the card says that it is cut.
- A key goes only to the address the person named. No redirects, and `http://` only on this computer.
- All `adam-*` crates of adam-rs are pinned to one revision. Move them together.
- Nothing CI makes stays on GitHub: no artifact upload and no Actions cache.
- No secret, price, customer or internal hostname in this repository.

Check: `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
