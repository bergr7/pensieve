# handoff

Ready-to-resume ritual for parallel coding-agent sessions.

Running 3–5 agent sessions (Claude Code, Codex, …) across repos means constant context
switching, and the two costs are well studied: attention residue on the way out, resumption
lag on the way back. Both drop when you write a short structured note before switching —
if the note is yours, specific, and names a concrete first action.

handoff makes that a sub-60-second ritual. The machine auto-captures everything it can
observe (agent status, current command, git diff, last output); you write only what it
cannot know — **what's in flight in your head** and **the very first step on return**.

Full rationale and design in [SPEC.md](SPEC.md). How to actually use it — and the
research behind each practice — in [TUTORIAL.md](TUTORIAL.md).

## How it works

Two local processes, no network:

```
┌─────────────────────────┐        unix socket        ┌──────────────────┐
│  handoffd (daemon)      │ ◄───────────────────────► │  handoff (TUI)   │
│  · collectors           │                           │  · board         │
│  · state store (SQLite) │                           │  · suspend       │
│  · event stream         │                           │  · resume        │
└─────────────────────────┘                           │  · archive       │
                                                      └──────────────────┘
```

`handoffd` watches your agent sessions every few seconds and persists workstream
snapshots to SQLite (`~/.handoff/handoff.db`). `handoff` is the stateless TUI; it starts
the daemon automatically if none is listening. Everything is read-only toward your agents
except one action: focusing the tmux pane on resume.

Two collectors feed the daemon:

- **Claude Code (native)** — discovers CLI *and* Desktop sessions from the shared
  transcript store (`~/.claude/projects/<slug>/<session-id>.jsonl`; Desktop session
  metadata under `~/Library/Application Support/Claude/claude-code-sessions/` links in
  via `cliSessionId` and contributes titles). The transcript tail decides the state:
  turn ended → *awaiting your input*, mid-turn → *running*, API error → *failed*, a
  "running" transcript that stopped growing → *awaiting*. Run `handoff install-hooks`
  once and Claude Code itself pushes transitions (Stop, Notification, UserPromptSubmit,
  SessionStart, SessionEnd) to the daemon the moment they happen — no polling latency.
- **Generic fallback** — tmux pane + git state for any other agent (Codex native
  adapter is M4).

## Install

```sh
cargo install --path .
```

Two binaries: `handoff` (TUI) and `handoffd` (daemon). Keep `handoff` in a dedicated tmux
pane; the resume flow uses `tmux switch-client` to jump you to the workstream's pane.

For instant status updates from Claude Code (CLI and Desktop):

```sh
handoff install-hooks     # registers `handoff hook` in ~/.claude/settings.json
```

Idempotent, additive (your existing hooks are untouched), reversible with
`handoff uninstall-hooks`. Applies to sessions started after installing.

## The loop

1. **Track** — `n` on the board lists untracked sessions: recent Claude Code sessions
   (CLI and Desktop, with their titles) and tmux panes (repo, branch, agent detected
   from the foreground command). `Enter` tracks one as a workstream. A Claude CLI
   session running inside tmux gets its pane bound too, so resume can jump to it.
2. **Suspend** — before you switch away, `s` (or `Enter` on a non-suspended row). The form
   shows the auto-captured agent state read-only, then three bullet fields:
   - **done** — last thing completed (optional)
   - **in flight** — open decisions, things that exist only in your head (optional;
     prefilled with the unresolved in-flight bullets from your previous note)
   - **next** — first action on return. **Required: Ctrl-S is rejected while it's empty.**
     If bullet 1 doesn't start with an imperative verb or a conditional, it gets an amber
     nudge — signal, never a block.
   A live timer sits top-right: permission, not pressure. Median under a minute is the goal.
   The form opens in insert mode; `Esc` drops to a small vim grammar for surgery —
   `dd` delete bullet, `o` new bullet, `ciw`, and `v` select + `m` to move bullets across
   fields (wrote it in DONE, realized it belongs in IN FLIGHT).
   **`Ctrl-S` is the only thing that persists the note** (and suspends the workstream);
   backing out of a modified form warns once before discarding. To return to a saved
   note, `Enter` the suspended row: the resume view *is* your note, and `e` amends it.
3. **Work elsewhere.** The board sorts by who needs you: `⏺ awaiting your input` and
   `✕ failed` on top, suspended (oldest note first) next, running (spinner + gerund +
   elapsed) at the bottom. The daemon pushes changes; no polling terminals.
4. **Resume** — `Enter` on a suspended row. Your own note comes before raw logs: NEXT
   bullet 1 rendered large, then the delta since you left (status, command, diff movement,
   last output line), then in flight as a checklist (`x` to tick resolved — unticked items
   carry into your next suspend note automatically), done collapsed under `d`. `Enter`
   marks the workstream resumed and attaches the tmux pane; `e` amends the note; `a`
   archives the workstream.
5. **Archive** — `a` removes the workstream from the board and draws a line under its
   notes: everything stays searchable in the archive view (`A`), but tracking the same
   repo again reopens the workstream with a clean slate — no stale NEXT, no carried
   bullets from the previous life.

## Enforcement

The ritual only works if it is unavoidable, so the daemon watches tmux focus. When you
switch away from a workstream pane that had activity in the last few minutes without
suspending, what happens is configured in `~/.handoff/config`:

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
| board | `j/k` move · `Enter` open · `s` suspend · `n` new · `a` archive · `/` filter · `A` archive view · `r` refresh · `q` quit |
| suspend (insert) | `Tab`/`Shift-Tab` field · `Enter` new bullet (on empty bullet: next field) · `Esc` normal mode · `Ctrl-S` save |
| suspend (normal) | `h j k l w b e 0 $ G` motions · `i a A I o O` insert · `dd` delete bullet · `x D C ciw cw dw` edits · `u`/`Ctrl-R` undo/redo · `v` visual · `m` + `d/f/n` move bullet to done/in flight/next · `Ctrl-S` save · `Esc` cancel |
| suspend (visual) | `j/k` extend · `d` delete · `m` + `d/f/n` move selection · `Esc` back |
| resume | `Enter` attach · `x` tick in-flight · `e` amend · `a` archive · `d` toggle done · `Esc` back |
| archive | `/` search · `j/k` move · `Esc` back |

## Storage

Everything lives in `~/.handoff/` (override with `HANDOFF_DIR`):

- `handoff.db` — SQLite (WAL). Workstreams, snapshots, append-only suspend notes with
  atomic bullets (typed `done`/`in_flight`/`next`, `carried_from` lineage on carry-over),
  archive events (resume/skip/resumption-lag, with metadata). Notes double as a
  per-workstream changelog and decision trace.
- `config` — enforcement mode + activity window (written with commented defaults on
  first daemon start).
- `handoffd.sock` — the JSON-lines IPC socket.
- `handoffd.log` — daemon output when auto-spawned by the TUI.

## Daemon

`handoff` auto-starts `handoffd` when needed. To run it as a proper user agent instead,
point launchd/systemd at the `handoffd` binary — it takes no arguments and logs to stderr.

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
event mapping) · `hooks.rs` (`handoff hook` forwarder + settings.json install) ·
`enforce.rs` (config, focus tracking, intercept decision, tmux hooks, popup) ·
`daemon.rs` (socket server + poll loop) · `proto.rs` (JSON-lines protocol) · `client.rs`
(sync TUI client, daemon auto-spawn) · `theme.rs` (Aiven tokens + 256 fallback) · `tui/`
(board, suspend, resume, discover, archive, bullet editor, vim grammar).

## License

[MIT](LICENSE)
