# SSH and command-line agent: roadmap

Status: draft, waiting for approval. Each milestone gets its own design before it is built.

## Goal

Studio is where you work on a server over SSH with a local model that is fast
and safe on small LiteRT models. Warp is the reference for the experience.
Ideas only: Warp is mostly AGPL, so no code is copied.

## Rules for every milestone

- Nothing runs without a click unless the approval level or "Always allow" says so.
- Passwords never reach the model. Nothing is written to the host unasked.
- It works on a small model: each request carries only what the step needs.
- Each milestone ships as its own release.

## Order

| # | Milestone | What you get | Done when |
|---|---|---|---|
| 0 | Model bench | 20 to 30 server tasks (disk full, service down, log search) run against each installed model on fixed fake outputs: task success, valid tool calls, time to first token, tokens per step, per accelerator | One command prints the table, and the app's default model is picked from it |
| 1 | Blocks | Each command is a card: fold, copy, rerun, send to model, Explain on failure | A failed command over SSH is explained from its own output only |
| 2 | Lean context | Old outputs become one-line summaries, long outputs keep the error lines, only relevant tools are sent, the prompt prefix stays stable for caching | Bench tokens per step drop with no loss of success |
| 3 | Diff and undo | Model file edits show a diff, Accept or Reject, undo, local and over SSH | No model write lands unseen below Auto |
| 4 | Runbooks | Saved commands with fill-in fields, made from a block, run on any host | "Restart service X" runs on two hosts from one entry |
| 5 | Agent plan | The model states its steps, you approve, it runs them, checks each exit status and stops on failure | A bench task of 3 or more steps completes with each step visible |
| 6 | Interactive control | The model can answer prompts and drive `top`, REPLs and installers, with Take over always visible | It never types into a password prompt |
| 7 | Server context | Per host notes: OS, services, past fixes, your rules | A second session on a host starts knowing them |
| 8 | Project search | Find the right files of a folder instead of reading them whole | Deferred until SSH work is complete |

0 comes first because "efficient" needs a number. 1 and 2 come before the
bigger agent features because they decide what the model reads.

## Today's limits this replaces

- A tool result is cut to 8000 characters, keeping head and tail, so an error
  in the middle is lost (`tools.rs`, `clip`).
- A reply stops after 10 tool rounds; a command is waited on for 60 s.
- Which models handle tool calls well on these tasks has not been measured.

## Not doing

Teams, cloud sync, accounts, cloud models.
