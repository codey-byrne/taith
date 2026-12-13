# taith-run: a herdr-app view over a taith run (research prototype)

Part of the option D study ("a Rust state machine that assists the lead through hc").
This is the **herdr-app form**: the state machine stays in the `taith` CLI, and herdr-app
gets a mod that draws the run and forwards a few clicks. See
`direction-study/rust-herdr-app-path.md` in the project files for the assessment.

Not part of the plugin. Nothing here has run inside a real Herdr window: herdr-app needs a
desktop session with Vulkan, and its build needs Zig and Ghostty sources this sandbox can't
fetch.

## What it does

- Runs `taith status --json` in the run folder (`contract.md`) and lays the steps out in
  columns by dependency depth. taith's playbooks are close to a line, so no edges are drawn.
- Overlays live worker status from hc terminals labelled `taith.run` / `taith.step`. Reading
  `terminals()` in `render` re-renders on every hc status change, with no polling.
- Refreshes on `watchFolder(<run folder>)` and on `herdr-app do taith-run.refresh`.
- Click a card to peek at its worker's terminal. An `Approve` button on a step awaiting the
  person runs `taith approve`, then tells the lead with `hc send`.
- Raises a Herdr notification (click focuses the worker or lead) when a step newly needs the
  person and the window is not active.
- Optional, off by default (`props.pump: true`): when a labelled worker's turn or state
  changes, runs `taith observe <step>`. It is an accelerator only; the CLI must not depend on it.

Open it from the lead's terminal:

```sh
herdr-app do pane.split --direction right --mod taith-run \
  --props '{"folder":"/abs/.planning/feat-login","lead":"'"$HC_TERMINAL_ID"'"}'
```

Install by copying `mods/taith-run/` to `~/.config/herdr-app/mods/`, then
`herdr-app check ~/.config/herdr-app/mods/taith-run`.

## What was checked here

`./check.sh /path/to/herdr-app` (herdr-app `master` at `3b155aa`):

- **Type check against both the current API and the released floor** (`api/released/`,
  0.1.21). The first draft used `systemNotify` and `nextSystemNotificationClick`, which landed
  on master on 11 December and are not in a release yet: the released check caught it, and the
  mod now uses `notify({action})`. The only errors left are the theme colour typing
  (`#${string}` against `string`), which the shipped `agents` mod trips 29 times too.
- **8 logic tests** (`bun test test/`) on `model.js`: schema refusal, label matching,
  column layout (linear, parallel, a cycle), newest epoch wins, blocked-worker tone, one alert per step and
  phase, and the pump only firing on a turn or state change.

Not checked: rendering, `herdr-app check`, the folder watch, real hc labels, and running against the real CLI.
The mod's fixture and fields follow the CLI prototype's `status --json` (branch
`claude/project-thread-i29fzy`), read from its source, but the two have not run together.

## Known shortcuts

- Alerts are raised from `render`, deduplicated by step and phase. A real version would move
  them to the refresh path.
- Local runs only. A run on an SSH machine needs `exec(..., {on: machine})` and a timer,
  because `watchFolder` is local-only.
- Program runs (several PRs, a run per PR) would need one column group per PR.
- On macOS a Dock-launched Herdr may not find `taith` on PATH; a real version takes the
  binary's absolute path from `props` or `taith setup`.
