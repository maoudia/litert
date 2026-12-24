# A command bar for the terminal

Status: waiting for approval.

## Why

The model can work in an SSH session, but it feels bolted on: you type in the
raw terminal, ask in a separate chat box, and over SSH nothing is captured until
you click "Track commands". We want one smooth place to type, with suggestions,
where the model already knows what just happened. Warp is the reference for how
it should feel. Its code is not used: most of it is AGPL, this project is MIT.

## Goals

- Type a command or a question in one place, and switch with one key.
- Grey suggestions, accepted with Tab or Right arrow.
- The model knows the machine, the folder and the last commands without copying.
- Command capture over SSH turns itself on.

## Not goals (first version)

- Completion of paths, flags or programs.
- Suggestions inside the raw terminal grid.
- Keeping command history on disk.

## Must never happen

- A command runs without the user pressing Enter or allowing it.
- A password reaches the model, a suggestion or the history.
- The bar types into a full-screen program or a password question.

## Approaches

| | What | Trade-off |
|---|---|---|
| **A, chosen** | A bar of our own under the terminal screen | Most work; never guesses what is on the shell's line |
| B | Grey text inside the raw terminal | Feels most like a shell; breaks with remote completion and custom prompts |
| C | A switch key and automatic context only | Smallest; no suggestions |

## What it does

The Terminal tab gets a bar under the screen. The chat bar does not change.

```
| $ systemctl status nginx            |
| failed (exit 3)                     |
|-------------------------------------|
| [Fix] [Explain]                     |
| Run  $ journalctl -u nginx -n 50    |   grey part: Tab to accept
|      Cmd-I: Run <-> Ask             |
```

- **Run mode.** Enter types the line into the session. It is the user's own
  command, so nothing asks. Up and Down walk the history.
- **Ask mode.** Enter sends a chat message about this terminal. The model's
  commands are approved as they are today.
- **Cmd-I** (Ctrl-I elsewhere) from the terminal focuses the bar; in the bar it
  switches mode. Esc goes back to the terminal.
- **Fix / Explain** show after a command that failed. Each sends an Ask with
  that command and its output.
- The bar hides while a full-screen program or a password question is up.

## Suggestions

1. **History, instant.** The newest command that starts with what is typed:
   this session's commands, then the remote shell's history file, read once over
   the existing connection, kept in memory only.
2. **The model's next command.** After a command ends and while the bar is empty
   and no chat reply is running: one request, thinking off, one line back, shown
   grey. A reply for an older command is dropped. A switch in the bar turns this
   off.

## Context

A message sent while a terminal is open carries the machine, the folder and the
last 3 commands, each with its exit status and last 40 lines. A chip above the
chat box says so and can remove it.

## Capture over SSH

Once the shared connection answers (so login is over), send the existing
"Track commands" setup. If the shell refuses, the bar still runs commands; it
only lacks exit status and capture, and says so.

## Steps

1. Capture turns on by itself; the context chip.
2. The bar: Run and Ask, Cmd-I, history suggestions.
3. Model suggestions, Fix and Explain.

Each step ships with tests and can be tried on its own.

## Left to the builder

How the bar is split into modules, and the wording of the model's prompts.

## Risks

- The setup line could land in the wrong program if it is sent before the shell
  is at its prompt. It waits for login and uses the existing checks.
- A small local model will sometimes suggest a poor command. It stays grey until
  the user accepts it, and still needs Enter.
- Windows has no shared SSH connection, so capture there stays a button.
