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
3. **Work elsewhere.** The board sorts by who needs you: `⏺ awaiting your input` and
   `✕ failed` on top, suspended (oldest note first) next, running (spinner + gerund +
   elapsed) at the bottom. The daemon pushes changes; no polling terminals.
4. **Resume** — `Enter` on a suspended row. Your own note comes before raw logs: NEXT
   bullet 1 rendered large, then the delta since you left (status, command, diff movement,
   last output line), then in flight as a checklist (`x` to tick resolved — unticked items
   carry into your next suspend note automatically), done collapsed under `d`. `Enter`
   marks the workstream resumed and attaches the tmux pane; `e` amends the note; `a`
   archives the workstream.

### Keys

| View | Keys |
|---|---|
| board | `j/k` move · `Enter` open · `s` suspend · `n` new · `a` archive · `/` filter · `A` archive view · `r` refresh · `q` quit |
| suspend | `Tab`/`Shift-Tab` field · `Enter` new bullet (on empty bullet: next field) · `Ctrl-S` save · `Esc` cancel |
| resume | `Enter` attach · `x` tick in-flight · `e` amend · `a` archive · `d` toggle done · `Esc` back |
| archive | `/` search · `j/k` move · `Esc` back |

## Storage

Everything lives in `~/.handoff/` (override with `HANDOFF_DIR`):

- `handoff.db` — SQLite (WAL). Workstreams, snapshots, append-only suspend notes with
  atomic bullets (typed `done`/`in_flight`/`next`, `carried_from` lineage on carry-over),
  archive events. Notes double as a per-workstream changelog and decision trace.
- `handoffd.sock` — the JSON-lines IPC socket.
- `handoffd.log` — daemon output when auto-spawned by the TUI.

Suspend duration is stored per note, so the "median ritual < 60 s" success metric is
queryable straight from the archive.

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

This is **M1 (skeleton)** + **M2 (Claude Code native)**: usable end-to-end with Claude
Code sessions (CLI and Desktop) via transcript tailing + hooks, and with any other agent
that runs in a tmux pane via the generic collector.

- **M3** — enforcement (strict focus-switch interception), vim editing grammar,
  cross-field bullet moves, resumption-lag metric.
- **M4** — Codex adapter, archive export (markdown/JSON), packaging/Homebrew.

## Development

```sh
cargo test                              # 37 unit tests
cargo clippy --all-targets -- -D warnings
```

Module map: `model.rs` (domain types, board priority, nudge heuristics) · `store.rs`
(SQLite) · `collector.rs` (generic tmux/git collector + multi-collector dispatch) ·
`claude.rs` (Claude Code native collector: transcript tailing, Desktop metadata, hook
event mapping) · `hooks.rs` (`handoff hook` forwarder + settings.json install) ·
`daemon.rs` (socket server + poll loop) · `proto.rs` (JSON-lines protocol) · `client.rs`
(sync TUI client, daemon auto-spawn) · `theme.rs` (Aiven tokens + 256 fallback) · `tui/`
(board, suspend, resume, discover, archive, bullet editor).

## License

[MIT](LICENSE)
