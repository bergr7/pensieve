# Using pensieve properly

A tutorial for running 3–5 parallel agent sessions without shredding your attention.
Every practice here is tied to a specific finding from the interruption-science
literature; the papers are in the [bibliography](#bibliography) at the end.

pensieve will not make you faster at any single task. What it does — if you use it the
way this tutorial describes — is cut the two hidden taxes on *switching between* tasks.

## The two taxes

**Attention residue.** When you switch away from unfinished work, part of your
cognition stays behind. Leroy (2009) showed that people perform worse on a new task
when the previous one is unfinished, because attention keeps flowing back to it.
Leroy & Glomb (2018) found the effect is *worst exactly when you expect to return
under time pressure* — the deadline week is when your switches are most contaminated.

**Resumption lag.** Coming back is not free either. In Parnin & Rugaber's analysis of
10,000 real programming sessions (86 programmers), only ~10% resumed editing within a
minute of an interruption; typical resumption took **10–30 minutes** of re-navigating
files and rebuilding context before the first real edit. Altmann & Trafton's
memory-for-goals model explains why: goal activation decays fast, and without a cue
you must reconstruct the goal from the environment.

Both taxes respond to the same treatment: **a short, structured, self-written note at
the moment of switching**. Leroy & Glomb (2018) tested exactly this — the
"ready-to-resume" plan, a brief written reflection on where you are and how you'll
pick the task back up — across four studies. It reduced attention residue and restored
performance on the interrupting task. That intervention is what pensieve's suspend view
operationalizes, and it is why the tool exists.

One more reason to bother: Mark, Gudith & Klocke (2008) found people *can* absorb
interruptions without losing output — but they do it by working faster, and pay in
stress, frustration, and perceived effort. The ritual is not just a speed
optimization; it's how you keep parallel-agent work sustainable.

## Setup (once, ~2 minutes)

```sh
cargo install --path .        # installs `pensieve` and `pensieved`
pensieve install-hooks         # Claude Code (CLI + Desktop) pushes status changes live
```

Run `pensieve` in its own tmux pane if you use tmux — resume can then jump you straight
to a workstream's pane. Desktop-only? Skip tmux; everything else works the same.

Press `n` and track your live sessions. From here on, the loop below is the whole tool.

## The loop

### 1. Suspend *before* you switch — every time, especially "quick" ones

When you're about to leave a session (agent needs a long run, someone pinged you,
another board row went red): press `s`, write the note, `Ctrl-S`. Target: under a
minute. The timer top-right is permission to stop writing, not pressure to type
faster.

Why "every time": Monk, Trafton & Boehm-Davis (2008) showed resumption lag grows with
the duration and demand of the interruption. You cannot know at switch time how long
you'll be gone — the "two-minute" Slack reply becomes an hour. Write the note while
the context is still in working memory; it costs seconds now and its value grows the
longer you stay away.

Why *before* and not after: Trafton, Altmann, Brock & Mintz (2003) found that people
given even an 8-second warning before an interruption used it to prepare — and resumed
faster than people interrupted cold. Suspending is you giving yourself that
preparation window deliberately.

If you run inside tmux, you don't have to remember any of this: **strict mode**
(the default) pops the suspend form over the switch whenever you leave a recently
active workstream without a note. The spec's premise is that an avoidable ritual
dies in the first deadline week — so the escape hatch (`Ctrl-Alt-S` on an empty
form) works, but logs a `skipped` event you will see in your own archive. Prefer a
gentler tool? Set `enforce = nag` in `~/.pensieve/config` and you get an amber
"no note" badge on the board instead.

### 2. Write NEXT as an instruction to your future self

NEXT is the one mandatory field (`Ctrl-S` is rejected without it) because it is the
single highest-leverage sentence in the ritual. Two rules:

- **Start with an imperative verb or a condition.** "Rerun the flaky test 10×", "If CI
  is green, merge and start the migration". This is an *implementation intention* —
  an if-then plan linking a cue to an action. Gollwitzer & Sheeran's (2006)
  meta-analysis of 94 studies put the effect on goal follow-through at **d ≈ 0.65**,
  one of the larger reliable effects in behavioral science. The amber nudge on bullet
  1 is checking for exactly this shape. It never blocks you — but when it lights up,
  ask whether "look into auth" actually names an action.
- **Make it executable without thinking.** The test: could you do it half-asleep,
  30 minutes from now, before rebuilding any context? "Continue with the refactor"
  fails; "Extract the retry logic from `client.rs` into `backoff.rs`" passes. Trafton
  et al. (2003) found that when people prepare to resume, 62% of their preparation is
  *prospective* ("what will I do next") versus 38% retrospective ("where was I") —
  your brain already knows the future-facing form is the useful one. Write it down
  before it decays.

### 3. Use IN FLIGHT to evict open loops from your head

Everything that exists only in your head goes here: half-made decisions, suspicions,
things you were about to check. One bullet each, atomic.

This is the field that kills attention residue. Masicampo & Baumeister (2011,
"Consider It Done!") showed that unfulfilled goals intrude on unrelated tasks and
degrade performance on them — the Zeigarnik effect — **and that writing a specific
plan for the open goal eliminates the intrusions**, even though the goal is still
unfinished. You don't have to resolve "is the retry helper worth keeping?" — you have
to *write it down* so your head stops rehearsing it while you review someone's PR.

Mechanically, pensieve makes these bullets durable: unresolved IN FLIGHT items carry
into your next suspend note automatically (with lineage), and on resume they render as
a checklist — tick them with `x` as they resolve. An open concern can survive three
suspends and still be waiting for you. Trust that, and stop keeping it in your head.

### 4. DONE is optional — and deliberately never prefilled

One or two bullets on what you finished, if it helps close the loop mentally. The
machine could prefill this from commits, but doesn't: the measurable benefit in Leroy
& Glomb's studies comes from *you* externalizing the state, not from being shown it.
An auto-generated note is a status report; a self-written one is the disengagement
mechanism. (Same reason the agent-state block above the editors is read-only capture
and the bullets are not.)

### 5. Between sessions, obey the board

The board sorts by who needs you: `⏺ awaiting your input` and `✕ failed` first, then
suspended (oldest note first), then running. When you finish somewhere, don't scan
terminals deciding where to go — take the top row. Every terminal you eyeball "just to
check" is an unlogged micro-switch that costs residue and gains nothing the daemon
hasn't already captured.

### 6. Resume through the note, not the scrollback

`Enter` on a suspended row. (In fact `Enter` on *any* row opens the same read-only
view — looking is always free and never modifies anything; only `s` (new note),
`e` (amend), or the final `Enter` write.) The view is ordered to be read top to
bottom:

1. **NEXT, rendered large** — do this first, literally. Starting a concrete action
   within seconds is what collapses the 10–30 minute wander Parnin & Rugaber measured.
   Parnin & DeLine (2010) found what interrupted programmers want most is exactly this
   kind of cue to their prior intent — not a replay of everything that happened.
2. **Since you left** — the delta (status, command, diff movement, last output), so
   you know if the world changed under your NEXT before you execute it.
3. **IN FLIGHT checklist** — re-arms the open loops, `x` what resolved itself.
4. **DONE, collapsed** — expand with `d` only if you need it.

Read your own words *before* the agent's output. The agent's scrollback tells you what
it did; only the note tells you what you were thinking. Then `Enter` again to mark
resumed and jump to the pane.

## Anti-patterns

- **"No time for the note this week."** Backwards: Leroy & Glomb (2018) found
  attention residue is strongest precisely when you anticipate returning under time
  pressure. Deadline crunch is when skipping the ritual costs the most.
- **Vague NEXT.** "Keep going on the parser" carries none of the implementation-
  intention effect — no cue, no action. If the amber nudge fires, spend ten more
  seconds.
- **Writing an essay.** The intervention in the research is *brief*. The machine
  already captured the diff, the command, the output. If you're past ~60 seconds,
  you're transcribing state the daemon has — stop.
- **Suspending only for "long" absences.** You don't know the absence length at
  switch time; the note is cheap insurance whose payout grows with the interruption
  (Monk et al. 2008).
- **Keeping open questions in your head because "I'll remember."** You will — that's
  the problem. It will keep resurfacing during the other task (Masicampo &
  Baumeister 2011). Write it into IN FLIGHT.
- **Using the board as a dashboard to watch.** It's a router, not a monitor. Glance,
  take the top row, leave.
- **Never archiving.** Dead workstreams inflate the board and dilute its priority
  signal. `a` is cheap: the row disappears, the notes stay searchable in the archive,
  and tracking the same repo again reopens it with a clean slate.

## What to expect

Honestly: the studies above are mostly lab tasks and short interruptions; the 10–30
minute resumption figure is from field data on programmers, but nobody has measured
this exact ritual on parallel *agent* workflows — you're the experiment. The
mechanisms, though, are among the better-replicated in the literature (implementation
intentions in particular), and every design decision in pensieve maps to one. The good
news: the tool measures itself. The archive view (`A`) header shows your **median note
duration** (target: under a minute), your **median resumption lag** — the time from
pressing resume to your first prompt back to the agent, captured via the Claude Code
hooks — and your strict-mode skip count. If the ritual is working, the first number
stays flat and the second trends down toward seconds instead of the 10–30 minutes
Parnin & Rugaber measured in the wild. If the skip count is climbing, that's data too.

## Bibliography

- Leroy, S. (2009). Why is it so hard to do my work? The challenge of attention
  residue when switching between work tasks. *Organizational Behavior and Human
  Decision Processes*, 109(2), 168–181.
- Leroy, S., & Glomb, T. M. (2018). Tasks interrupted: … and how a "ready-to-resume"
  plan mitigates the effects. *Organization Science*, 29(3), 380–397.
  <https://pubsonline.informs.org/doi/10.1287/orsc.2017.1184>
- Parnin, C., & Rugaber, S. (2011). Resumption strategies for interrupted programming
  tasks. *Software Quality Journal*, 19(1), 5–34.
  <https://chrisparnin.me/pdf/parnin-icpc09.pdf>
- Parnin, C., & DeLine, R. (2010). Evaluating cues for resuming interrupted
  programming tasks. *CHI '10*. <http://dmrussell.net/CHI2010/docs/p93.pdf>
- Altmann, E. M., & Trafton, J. G. (2002). Memory for goals: An activation-based
  model. *Cognitive Science*, 26(1), 39–83.
- Trafton, J. G., Altmann, E. M., Brock, D. P., & Mintz, F. E. (2003). Preparing to
  resume an interrupted task: Effects of prospective goal encoding and retrospective
  rehearsal. *International Journal of Human-Computer Studies*, 58(5), 583–603.
  <https://www.interruptions.net/literature/Trafton-IJHCS03.pdf>
- Monk, C. A., Trafton, J. G., & Boehm-Davis, D. A. (2008). The effect of interruption
  duration and demand on resuming suspended goals. *Journal of Experimental
  Psychology: Applied*, 14(4), 299–313.
- Mark, G., Gudith, D., & Klocke, U. (2008). The cost of interrupted work: More speed
  and stress. *CHI '08*. <https://ics.uci.edu/~gmark/chi08-mark.pdf>
- Masicampo, E. J., & Baumeister, R. F. (2011). Consider it done! Plan making can
  eliminate the cognitive effects of unfulfilled goals. *Journal of Personality and
  Social Psychology*, 101(4), 667–683.
  <https://users.wfu.edu/masicaej/MasicampoBaumeister2011JPSP.pdf>
- Gollwitzer, P. M., & Sheeran, P. (2006). Implementation intentions and goal
  achievement: A meta-analysis of effects and processes. *Advances in Experimental
  Social Psychology*, 38, 69–119.
