# 0001: the first version

- **Problem:** Adam has no app for the terminal. People want one that works with Adam on their computer and on servers.
- **Out of scope:** undo, a shell in the app, chats that were started on other devices, the system's password store.
- **Risk tier:** high, because it signs people in and runs commands on their computer.

## Threat note

| Threat | Answer | Check |
|---|---|---|
| A server asks for a key that belongs to another one | The sign-in server must be on the server's own site, unless the person names it. An agent card may name a path only | `a_server_cannot_ask_for_the_key_of_another_one` |
| A key travels in clear or to a redirect | `https://` only, except on this computer. No redirects | `a_token_never_leaves_the_computer_in_clear` |
| Another user of the computer reads a key | The file is readable by its owner only | `keys_are_private_and_the_ones_given_are_not_written` |
| A model hides part of a command from the person | The whole command is shown while it waits, and cut arguments are named as cut | `a_command_that_waits_for_a_yes_is_shown_to_its_end`, `nothing_of_a_change_stays_hidden` |
| A key pressed while the question appears counts as a yes | The card ignores keys for its first 0.7 seconds | `a_key_pressed_while_the_question_appears_is_no_yes` |
| Output drives the terminal | Control characters are removed | `words_cannot_drive_the_terminal` |

## Decisions

Reversible, made by the agent: the names `adam` and `adam-tui`, the apples, A2A to servers, Adam's engine built in, keys in a private file.
