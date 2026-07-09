# pensieve

Ready-to-resume ritual for parallel coding-agent sessions.

Running 3–5 agent sessions (Claude Code, Codex, …) across repos means constant context
switching, and the two costs are well studied: attention residue on the way out, resumption
lag on the way back. Both drop when you write a short structured note before switching —
if the note is yours, specific, and names a concrete first action.

pensieve makes that a sub-60-second ritual. The machine auto-captures everything it can
observe (agent status, current command, git diff, last output); you write only what it
cannot know — **what's in flight in your head** and **the very first step on return**.

Full rationale and design in [SPEC.md](SPEC.md). How to actually use it — and the
research behind each practice — in [TUTORIAL.md](TUTORIAL.md).

## How it works

Two local processes, no network:

```
┌─────────────────────────┐        unix socket        ┌──────────────────┐
│  pensieved (daemon)      │ ◄───────────────────────► │  pensieve (TUI)   │
│  · collectors           │                           │  · board         │
│  · state store (SQLite) │                           │  · suspend       │
│  · event stream         │                           │  · resume        │
└─────────────────────────┘                           │  · archive       │
                                                      └──────────────────┘
```

`pensieved` watches your agent sessions every few seconds and persists workstream
snapshots to SQLite (`~/.pensieve/pensieve.db`). `pensieve` is the stateless TUI; it starts
the daemon automatically if none is listening. Everything is read-only toward your agents
except one action: focusing the tmux pane on resume.

Two collectors feed the daemon:

- **Claude Code (native)** — discovers CLI *and* Desktop sessions from the shared
  transcript store (`~/.claude/projects/<slug>/<session-id>.jsonl`; Desktop session
  metadata under `~/Library/Application Support/Claude/claude-code-sessions/` links in
  via `cliSessionId` and contributes titles). The transcript tail decides the state:
  turn ended → *awaiting your input*, mid-turn → *running*, API error → *failed*, a
  "running" transcript that stopped growing → *awaiting*. Run `pensieve install-hooks`
  once and Claude Code itself pushes transitions (Stop, Notification, UserPromptSubmit,
  SessionStart, SessionEnd) to the daemon the moment they happen — no polling latency.
- **Generic fallback** — tmux pane + git state for any other agent (Codex native
  adapter is M4).

## Install

```sh
cargo install --path .
```

Two binaries: `pensieve` (TUI) and `pensieved` (daemon). Keep `pensieve` in a dedicated tmux
pane; the resume flow uses `tmux switch-client` to jump you to the workstream's pane.

For instant status updates from Claude Code (CLI and Desktop):

```sh
pensieve install-hooks     # registers `pensieve hook` in ~/.claude/settings.json
```

Idempotent, additive (your existing hooks are untouched), reversible with
`pensieve uninstall-hooks`. Applies to sessions started after installing.

## The loop

Once per session, press `n` to **track** it: the picker lists recent Claude Code
sessions (CLI and Desktop, with their titles) and tmux panes (repo, branch, agent
detected from the foreground command). A Claude CLI session inside tmux gets its pane
bound too, so resume can jump to it. From then on, the journey is:

1. **Work in the agent's tab or pane.** pensieve watches; you do nothing.
2. **Switching? Open pensieve and select the session.** The board sorts by who needs
   you (`⏺ awaiting your input` and `✕ failed` on top, suspended next, running at the
   bottom); `/` filters, `j/k` moves, `Enter` opens the **workstream view**.
3. **Review where you left off, then write the new entry.** The view is read-only:
   your last NEXT rendered large, the delta since then (status, command, diff
   movement, last output), IN FLIGHT as a checklist, DONE collapsed under `d`.
   From it, `s` starts a fresh note — done / in flight / next bullet fields under the
   auto-captured agent state, unresolved IN FLIGHT carried in — or `e` amends the last
   note instead. NEXT is the one required field (amber verb nudge on bullet 1); the
   live timer top-right is permission, not pressure. The form opens in insert mode;
   `Esc` drops to a small vim grammar (`dd`, `o`, `ciw`, `v` select + `m` to move
   bullets across fields).
4. **`Ctrl-S` saves the note and returns you to the board** (and suspends the
   workstream). It is the only thing that persists bullets; backing out of a modified
   form warns once before discarding.
5. **Look anytime without modifying anything.** `Enter` on any row is always the
   read-only view — `Esc` backs out, nothing changed. `A` inside the view lists every
   past note and event for that workstream; on the board it opens the full archive.
   When you're back for real, `Enter` on the suspended row's view marks it resumed
   and attaches the tmux pane; `x` ticks resolved IN FLIGHT items (unticked ones
   carry into your next note automatically).

**Archive** (`a`, from the board or the view) removes the workstream from the board
and draws a line under its notes: everything stays searchable in the archive, but
tracking the same repo again starts a clean slate — no stale NEXT, no carried bullets
from the previous life.

## Enforcement

The ritual only works if it is unavoidable, so the daemon watches tmux focus. When you
switch away from a workstream pane that had activity in the last few minutes without
suspending, what happens is configured in `~/.pensieve/config`:

- `enforce = strict` (default) — the suspend ritual pops over the switch in a tmux popup.
  Escape hatch: `Ctrl-Alt-S` on an empty form (or `Esc Esc`) skips — and logs a `skipped`
  event you'll see in the archive. Friction preserved, honesty preserved.
- `enforce = nag` — the switch goes through; the board row wears an amber "no note"
  badge until a note is written.
- `enforce = off` — no switch detection.

Detection is tmux-scoped (`pane-focus-in` / `client-session-changed` hooks, installed
and re-asserted by the daemon — nothing touches your tmux.conf). Outside tmux the
ritual stays voluntary. Idle sessions never trigger: only a pane whose window saw
activity within `activity_window_secs` (default 300) counts as abandoned.

## Metrics

Every success metric in the spec is instrumented locally and shows up in the archive
view (`A`) header: median note duration, median **resumption lag** (resume → your first
prompt to the agent, closed by the Claude Code `UserPromptSubmit` hook), and the
strict-mode skip count. Per-event rows ("read the note for 9s before attaching",
"first prompt 42s after resume") land in the history.

### Keys

| View | Keys |
|---|---|
| board | `j/k` move · `Enter` view · `s` suspend · `n` track · `a` archive · `/` filter · `A` archive view · `r` refresh · `q` quit |
| suspend (insert) | `Tab`/`Shift-Tab` field · `Enter` new bullet (on empty bullet: next field) · `Esc` normal mode · `Ctrl-S` save |
| suspend (normal) | `h j k l w b e 0 $ G` motions · `i a A I o O` insert · `dd` delete bullet · `x D C ciw cw dw` edits · `u`/`Ctrl-R` undo/redo · `v` visual · `m` + `d/f/n` move bullet to done/in flight/next · `Ctrl-S` save · `Esc` cancel |
| suspend (visual) | `j/k` extend · `d` delete · `m` + `d/f/n` move selection · `Esc` back |
| view / resume | `s` new note · `e` amend · `Enter` resume & attach (suspended) / jump to pane · `x` tick in-flight · `d` toggle done · `A` this workstream's history · `a` archive · `Esc` back |
| archive | `/` search · `j/k` move · `Esc` back |

## Storage

Everything lives in `~/.pensieve/` (override with `PENSIEVE_DIR`):

- `pensieve.db` — SQLite (WAL). Workstreams, snapshots, append-only suspend notes with
  atomic bullets (typed `done`/`in_flight`/`next`, `carried_from` lineage on carry-over),
  archive events (resume/skip/resumption-lag, with metadata). Notes double as a
  per-workstream changelog and decision trace.
- `config` — enforcement mode + activity window (written with commented defaults on
  first daemon start).
- `pensieved.sock` — the JSON-lines IPC socket.
- `pensieved.log` — daemon output when auto-spawned by the TUI.

## Daemon

`pensieve` auto-starts `pensieved` when needed. To run it as a proper user agent instead,
point launchd/systemd at the `pensieved` binary — it takes no arguments and logs to stderr.

## Theme

Aiven palette on cool charcoal, Claude Code's TUI restraint: one red accent in small spans
only (mode marker, NEXT chrome, attention dots), lifecycle states in green/amber, attention
vs failure distinguished by glyph and wording (`⏺` vs `✕`), rounded borders on exactly two
elements — the read-only agent-state block and the NEXT field. Truecolor when
`COLORTERM` says so; otherwise a hand-mapped 256-color fallback with the red pinned to
index 197 so it doesn't drift pink.

## Status / roadmap

This is **M1 (skeleton)** + **M2 (Claude Code native)** + **M3 (ritual polish)**:
usable end-to-end with Claude Code sessions (CLI and Desktop) via transcript tailing +
hooks, and with any other agent in a tmux pane via the generic collector; strict-mode
enforcement, the vim editing grammar with cross-field moves, and the resumption-lag
metric all ship.

- **M4** — Codex adapter, archive export (markdown/JSON), packaging/Homebrew.

## Development

```sh
cargo test                              # 57 unit tests
cargo clippy --all-targets -- -D warnings
```

Module map: `model.rs` (domain types, board priority, nudge heuristics) · `store.rs`
(SQLite) · `collector.rs` (generic tmux/git collector + multi-collector dispatch) ·
`claude.rs` (Claude Code native collector: transcript tailing, Desktop metadata, hook
event mapping) · `hooks.rs` (`pensieve hook` forwarder + settings.json install) ·
`enforce.rs` (config, focus tracking, intercept decision, tmux hooks, popup) ·
`daemon.rs` (socket server + poll loop) · `proto.rs` (JSON-lines protocol) · `client.rs`
(sync TUI client, daemon auto-spawn) · `theme.rs` (Aiven tokens + 256 fallback) · `tui/`
(board, suspend, resume, discover, archive, bullet editor, vim grammar).

## License

[MIT](LICENSE)
