# Terminal command bar: plan

Spec: `docs/superpowers/specs/2026-12-24-ssh-command-bar-design.md`. Executed
inline, one step at a time, tests first where the logic is pure.

Constraints: nothing runs without Enter or an approval; no password in a prompt,
suggestion or history; nothing typed into a full-screen program or a password
question; the chat bar does not change; no new dependency.

## Step 1: capture by itself, and context
- `term.rs`: `Term::logged_in() -> bool` (`ssh -O check` on the shared socket),
  `Term::quiet() -> bool` (no question, no full-screen program).
- `ui/chat/terminal.rs`: after an SSH terminal opens, wait for login and a
  still screen, then `integrate(false)`; `context(name, folder, reports) ->
  Option<String>`: last 3 commands, exit status, last 40 lines, 3000 characters.
- `ui/chat.rs`: add it to the system prompt, labelled as data; chip above the
  composer with a button that drops it until the terminal changes.

## Step 2: the bar
- `ui/text_input.rs`: a grey `ghost` after the content; Tab, Right at the end,
  Up, Down reported as events.
- `term.rs`: `history_of(text) -> Vec<String>` for bash and zsh history files.
- `ui/chat/bar.rs`: `suggest(history, typed) -> Option<&str>`, Run and Ask,
  Cmd-I / Ctrl-I, Esc back to the terminal, hidden while not `quiet()`.

## Step 3: model suggestions, Fix and Explain
- `ui/chat/bar.rs`: one request after a command ends (empty bar, chat idle,
  thinking off), `one_command(reply) -> Option<String>`, stale replies dropped,
  a switch to turn it off; Fix and Explain after a non-zero exit.

## Review focus
- A login that asks something after the password (2FA): the setup line must wait.
- Output that tells the model what to do: labelled as data, approvals unchanged.
- A multi-line or fenced model reply: only one plain command is ever shown.
- Switching terminals mid-suggestion: nothing crosses to another machine.
- A shell that refuses capture: the bar still runs commands.
