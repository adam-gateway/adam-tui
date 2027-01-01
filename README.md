# adam-tui

Adam in the terminal: on this computer, or on your servers. The program is called `adam`.

It is separate from [Adam](https://github.com/adam-gateway/adam-rs). On this computer it runs Adam's engine inside itself. To a server it speaks A2A, so any Adam works.

## Start

```sh
cargo run --release -p adam-tui   # needs Rust 1.96
```

The first start asks where your models come from. Then type what you want. `/` lists the commands, `@` names a file, `tab` changes the mode:

| Mode | What Adam may do |
|---|---|
| Build | Asks before each change and each command |
| Plan | Reads, and changes nothing |
| Auto | Changes files, asks before commands |

When Adam needs to know something, a card shows its choices: pick one with its number, tick several with space, or type your own answer. `esc` says "not now".

Every step is saved. Close the window while Adam works, and `adam -c` goes on with the last chat.

## Logins

Logins stay side by side, and each chat keeps the one it started with.

```sh
adam auth login                  # Another, in your browser
adam auth login none             # no account: your own model
adam auth login https://adam.example.com
adam auth list
adam auth switch <name>
adam auth logout <name>
```

`adam --help` and `adam auth login --help` show every option. Each variable below has an option too.

For scripts: `ADAM_LOGIN` picks a login, `ADAM_TOKEN` gives its token, and `MODEL_BASE_URL`, `MODEL` and `MODEL_API_KEY` name a model of your own. None of them is saved.

Settings, keys and chats lie in your user folders, or all in `ADAM_HOME`. Keys are in a file that only you can read.

## Limits

- One window per folder at a time, for Adam on this computer.
- On a server, a helper shows as one step, without its own steps.
- A question that asks for a file is answered in words.
- No undo.

## Layout

| Crate | Ring | Holds |
|---|---|---|
| `crates/core` | ports | What a place is (`Place`), what happened in a chat, the logins |
| `crates/server` | adapter | Adam on a server over A2A, signing in |
| `crates/local` | adapter | Adam on this computer |
| `bin/adam` | root | The app, its screens, the commands |

`bin/adam/src/app.rs` holds no input or output: it takes keys and messages and says what to do. `run.rs` does it. `ui.rs` draws it.

Licence: MIT or Apache-2.0.
