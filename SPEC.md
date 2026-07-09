# pensieve — v1 specification

A local terminal application for managing context switches across parallel coding-agent sessions. It implements the "ready-to-resume" protocol (Leroy & Glomb, 2018) as an enforced, sub-60-second ritual at every session switch, and auto-captures agent state so the human only writes what the machine cannot observe.

Status: ready for implementation · Owner: Bernardo · Target stack: Rust

---

## 1. Problem and design principle

Running 3–5 parallel agent sessions (Claude Code, Codex, etc.) across repositories forces constant context switching. Research shows two separable costs: **attention residue** (part of cognition stays on the previous task, degrading performance on the new one) and **resumption lag** (time to rebuild mental context on return). Both are measurably reduced by writing a short structured note before switching — but only if the note is written by the human, is specific, and names a concrete first action.

**Design principle:** the machine captures everything mechanically observable (agent status, commands, diffs, test results). The human writes only the two things the machine cannot know — where their thinking is, and what they intend to do next. These are exactly the fields the disengagement mechanism requires the human to externalize themselves.

**Product constraint:** the ritual must cost under 60 seconds and must be unavoidable. If suspending without a note is possible, the tool dies in the first deadline week.

---

## 2. System overview

Two processes, local only, no network dependencies:

```
┌─────────────────────────┐        unix socket        ┌──────────────────┐
│  pensieved (daemon)      │ ◄───────────────────────► │  pensieve (TUI)   │
│  · collectors           │                           │  · board view    │
│  · state store (SQLite) │                           │  · suspend view  │
│  · event stream         │                           │  · resume view   │
└─────────────────────────┘                           │  · archive view  │
                                                      └──────────────────┘
```

- `pensieved` runs as a user-level background process (launchd/systemd user unit). It watches agent session artifacts, normalizes them into workstream snapshots, and persists everything to SQLite.
- `pensieve` is the TUI client. Stateless; renders daemon state and writes notes back through the socket.
- Everything is read-only toward the agents except one action: attaching to a tmux pane on resume.

---

## 3. Collectors

Each agent integration is an adapter implementing a common trait:

```rust
trait Collector {
    fn kind(&self) -> AgentKind;
    fn discover(&self) -> Vec<WorkstreamCandidate>;   // find live sessions
    fn snapshot(&self, ws: &Workstream) -> AgentSnapshot;
    fn subscribe(&self) -> impl Stream<Item = AgentEvent>;
}
```

### 3.1 Claude Code (M2, first-class)

- Session transcripts: JSONL under `~/.claude/projects/<project-slug>/`. Tail for last user message, last tool call, and turn status.
- Hooks: register `Stop` and `Notification` hooks in Claude Code settings to push state transitions (running → awaiting input → done) to the daemon with near-zero latency instead of polling.
- Per-workstream identity: project slug + git branch.

### 3.2 Codex CLI (M4)

- Adapter reads Codex CLI session logs. **Verify exact log location and format against the installed version at implementation time** — treat the adapter as version-pinned.

### 3.3 Generic fallback (M1, always on)

Covers any agent without a native adapter, and fills gaps in native ones:

- tmux: pane title, current command, last N lines of scrollback (`capture-pane`).
- git: branch, worktree, `status --porcelain`, diff stat since last suspend.
- Process table: detect known agent binaries per pane.

### 3.4 Claude Desktop / Cowork (v2, best-effort)

No guaranteed local artifact contract. Ship as an optional adapter later; do not block v1 on it.

---

## 4. Data model

SQLite via `rusqlite`. Schema sketch:

```sql
workstream(id, repo_path, branch, agent_kind, created_at,
           status)            -- running | awaiting_input | failed | suspended | archived
agent_snapshot(id, workstream_id, ts, status, last_command,
               files_changed_json, summary, exit_code)
suspend_note(id, workstream_id, ts, duration_secs)
bullet(id, note_id, field,    -- done | in_flight | next
       ord, text, resolved,   -- resolved: in_flight items ticked on resume
       carried_from)          -- lineage when promoted into a later note
archive_event(id, workstream_id, ts, kind)  -- resumed | archived | reopened
```

Notes are append-only. IN FLIGHT bullets can be ticked (resolved) or promoted into the next suspend note, giving each workstream a small state machine of open concerns rather than disconnected snapshots. DONE bullets accumulate into a per-workstream changelog for free.

The archive is deliberately structured (atomic bullets, typed fields, timestamps): it doubles as decision-trace material and, in v2, as context an agent can read back on resume.

---

## 5. Views and flows

### 5.1 Board (default view)

One row per workstream: status dot, name, agent kind, state, elapsed time. Sorted by a priority function, not chronology:

1. `awaiting_input` and `failed` (needs the human) — top
2. `suspended` with the oldest note — next
3. `running` (needs nothing) — bottom

Keys: `j/k` move · `Enter` open (suspend view if focused elsewhere, resume view if suspended) · `n` new workstream · `/` filter · `A` archive view.

The board replaces polling terminals: the daemon knows which sessions are blocked on the human.

### 5.2 Suspend view (the ritual)

Full-screen. Triggered when leaving a focused session (see §7) or manually with `s` on the board. Layout, top to bottom:

1. Header: `suspend · <repo> · <branch>` left, live elapsed timer right. The timer is permission, not pressure — it teaches "this is a cheap operation."
2. **AGENT STATE** (read-only, auto-filled): current command, ETA if inferable, files changed, last human message.
3. **DONE** — last thing completed. Optional.
4. **IN FLIGHT** — open decisions and things that exist only in the human's head. Optional. Prefilled with unresolved IN FLIGHT bullets from the previous note.
5. **NEXT** — first action on return. **Mandatory; Ctrl-S is rejected while empty.** Bullet 1 is contractually "the very first step."
6. Hint bar: keybindings left, mode + focused field right.

Field asymmetry is intentional: NEXT carries the mechanism, so it is the only forced field. Forcing all three on every switch kills compliance.

**NEXT quality nudge (non-blocking):** if bullet 1 does not start with an imperative verb or a conditional (`if`, `once`, `when`), render it amber. Signal, never block.

### 5.3 Resume view

Ordering is the design: the human's own note is the retrieval cue and must come before raw logs.

1. NEXT bullet 1, rendered large — the single call to action.
2. Delta since suspend: agent output summary, exit codes, test status, diff stat.
3. IN FLIGHT as a checklist: `x` tick resolved · `p` promote to next suspend note.
4. DONE (collapsed by default).

Keys: `Enter` continue → attach the tmux pane directly · `a` archive · `e` amend note.

### 5.4 Archive view

Searchable per-workstream history of notes and events. Filter by repo, date, text. Export as markdown/JSON.

---

## 6. Editing model

- Each of DONE / IN FLIGHT / NEXT is an independent multi-line editor (`tui-textarea`), not one shared document. `Tab` / `Shift-Tab` cycle fields — structure is enforced by navigation, not by the user remembering headings.
- Bullet discipline: `Enter` opens a new `- ` line; `Enter` on an empty bullet exits the field.
- Vim grammar: normal/insert modes, `dd` delete bullet, `o` new bullet, `ciw`, visual select + `m` to move a bullet **across fields** (writing something in DONE and realizing it belongs in IN FLIGHT is common).
- `Ctrl-S` suspends from any field, subject to NEXT validation.
- Bullets are atomic records (see §4) — never stored as a prose blob.

---

## 7. Enforcement

Configurable strictness, default `strict`:

- `strict`: switching focus away from a session that had keyboard activity in the last N minutes intercepts with the suspend view. Escape hatch: `Ctrl-S` on an empty form with a held modifier logs a `skipped` event (visible in metrics; friction preserved).
- `nag`: switch allowed; the board shows the workstream with a "no note" badge until one is written.
- Detection: tmux `client-session-changed` / pane focus hooks feed the daemon.

---

## 8. Visual design — Aiven theme

Aesthetic reference is Claude Code's TUI language (warm restraint, one accent, dots not badges, whitespace as container) re-skinned to Aiven's palette. Cool charcoal replaces warm paper tones.

### 8.1 Tokens (ratatui `Color::Rgb` constants)

| token        | hex       | use |
|--------------|-----------|-----|
| `bg`         | `#16181d` | terminal background — cool charcoal, never pure black |
| `surface`    | `#1b1e24` | popups, raised blocks |
| `border`     | `#2c2f36` | hairline borders |
| `border_dim` | `#23262c` | separators |
| `text`       | `#d6d9de` | primary text |
| `text_dim`   | `#6b7078` | labels, metadata |
| `text_faint` | `#454a52` | hints inside labels |
| `accent`     | `#ff3554` | Aiven red — brand + attention **only** |
| `accent_dim` | `#a3374a` | red-family sublabels |
| `green`      | `#5fb98a` | running / done |
| `amber`      | `#e8b64c` | pending / uncertainty |

**Verify `accent` against Aiven's official brand tokens / console design system before shipping**; if an official dark-surface color exists, substitute it for `bg` so the tool reads as native next to the console.

### 8.2 Usage rules

- The red appears in **small spans only** — mode indicator, NEXT field chrome, attention dots. Never as a background fill or on long text runs; at this saturation on dark it vibrates. (Contrast with Claude Code's coral, which is soft enough to color whole lines — this one is not.)
- **Hue-collision rule:** red is used for both attention ("awaiting your input") and failure ("build failed") — states must therefore be distinguished by glyph *and* wording, never hue alone: `⏺` attention vs `✕` failure. Agent lifecycle states stay green/amber.
- Only two elements get borders: the read-only auto-capture block and the NEXT field (accent border = "this is the one that matters"). DONE / IN FLIGHT are dim labels with indented bullets — hierarchy through dimness, not boxes.
- `BorderType::Rounded` everywhere. Sentence case everywhere. No ALL-CAPS headers, no `═══` double lines, no `[RUNNING]`-style text badges.
- Running agents get an animated spinner + gerund + elapsed time ("Compiling… 2:14") — cheap liveliness that carries most of the "modern" feel.

### 8.3 Terminal compatibility

- Detect truecolor (`COLORTERM=truecolor|24bit`); otherwise fall back to a **hand-mapped** 256-color palette. `#ff3554` degrades badly under nearest-match (drifts pink) — pin it explicitly to `196`/`203`.

---

## 9. Stack

| concern | choice |
|---|---|
| language | Rust (2021+) |
| TUI | `ratatui` + `crossterm` |
| field editors | `tui-textarea` (bullet discipline + cross-field motion built on top) |
| daemon runtime | `tokio` |
| storage | SQLite via `rusqlite` (WAL mode) |
| IPC | unix domain socket, JSON-lines protocol |
| file watching | `notify` |
| packaging | single binary each for `pensieve` / `pensieved`; Homebrew formula later |

Platforms: macOS + Linux. Windows is a non-goal for v1.

---

## 10. Non-goals (v1)

- No cloud sync, no multi-machine state, no team features.
- No agent control — collectors are read-only; the only outbound action is tmux attach.
- No LLM summarization of agent output (v2 candidate: daemon asks a local/API model for a one-line delta summary on resume; v2 candidate: agent reads the suspend note as context on resume).
- No Claude Desktop / Cowork adapter (v2, best-effort).
- No web or GUI front end.

---

## 11. Success metrics (instrumented locally)

- Median suspend ritual duration **< 60 s** (timer data is already captured per note).
- Suspend compliance **> 80%** of detected switches (strict-mode skips are logged).
- Resumption proxy: time from resume-view open to first keystroke in the attached pane, trending down.
- Qualitative: after two weeks of real use, the owner still fills IN FLIGHT voluntarily — the optional field is the honest signal of perceived value.

---

## 12. Milestones

- **M1 — skeleton.** Board + generic tmux/git collector + manual suspend/resume with the three-field form. SQLite persistence. Aiven theme. *Usable end-to-end with any agent.*
- **M2 — Claude Code native.** JSONL tailing + hooks; live status transitions on the board.
- **M3 — ritual polish.** Enforcement (strict mode), NEXT verb nudge, IN FLIGHT carry-over/promote, resume-view delta, timer metrics.
- **M4 — breadth.** Codex adapter, archive view with search/export, 256-color fallback, packaging.

---

## 13. Open questions

1. Exact Codex CLI log contract for the installed version (§3.2).
2. Official Aiven dark-surface and red token values (§8.1).
3. Strict-mode switch detection outside tmux (bare terminal tabs / IDE terminals) — acceptable to scope v1 to tmux-managed sessions?
4. Should the daemon prefill DONE from commit messages since the last note, or does prefilled DONE undermine the externalization effect? Default: prefill nothing human-owned; revisit with usage data.
