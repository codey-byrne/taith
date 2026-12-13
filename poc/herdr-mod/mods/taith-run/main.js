// taith-run: a view of one taith run beside the lead. It draws what `taith status --json`
// says, overlays live worker status from hc labels, and sends the person's clicks back
// to the CLI. It holds no run state of its own: close it, reload it or never install it,
// and the run carries on exactly the same.
//
// Open it from the lead's terminal:
//   herdr-app do pane.split --direction right --mod taith-run --props '{"folder":"/abs/.planning/feat-x"}'
// folder is the run's .planning/<feature> folder; the CLI keeps run/journal.jsonl under it.

import { View, div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
// Only the released API floor (herdr-app 0.1.21): systemNotify and nextSystemNotificationClick
// exist on master but not in a release yet, and notify() with an action covers this use.
import { exec, terminals, theme, run, notify, nextCommand, watchFolder, checking, window } from "herdr";
import { parseStatus, workersByStep, columns, newAlerts, pumpSteps } from "./model.js";

export default class TaithRun extends View {
  init(props, cx) {
    this.folder = props?.folder ?? null;
    this.lead = props?.lead ?? null; // the lead's terminal address, for "back to the lead"
    this.pump = props?.pump === true;
    this.status = null;
    this.error = this.folder ? null : "No run folder: open with props {folder}.";
    this.alertKeys = new Set();
    this.turns = new Map();
    this.busy = false;
    if (checking() || !this.folder) return;

    this.refresh(cx);
    // 1. The run folder changed (the CLI rewrote state.json or the journal).
    //    Watch the run folder itself: on Linux, watching the repo root skips
    //    git-ignored folders such as .planning/.
    cx.spawn(async (cx) => {
      for (;;) {
        this.watch = watchFolder(this.folder);
        await this.watch;
        this.refresh(cx);
      }
    });
    // 2. The CLI pinged us: `herdr-app do taith-run.refresh` (a no-op when no copy is shown).
    cx.spawn(async (cx) => {
      for (;;) {
        if ((await nextCommand()) === "refresh") this.refresh(cx);
      }
    });
    // 3. Optional pump: tell the CLI to look when a worker's turn ends. Off by default.
    if (this.pump) cx.timer.every(2000, (cx) => this.pumpOnce(cx));
  }

  refresh(cx) {
    cx.spawn(async (cx) => {
      try {
        const r = await exec("taith", ["status", "--json", "--planning", this.folder], { timeout: 5000 });
        if (r.code !== 0) {
          this.error = (r.stderr || r.stdout).trim().split("\n").slice(-3).join("\n") || `taith status exited ${r.code}`;
        } else {
          const parsed = parseStatus(r.stdout);
          this.error = parsed.error ?? null;
          if (parsed.status) this.status = parsed.status;
        }
      } catch (e) {
        this.error = `taith is not on PATH for Herdr: ${e}`;
      }
      cx.notify();
    });
  }

  pumpOnce(cx) {
    if (!this.status || this.busy) return;
    const { turns, steps } = pumpSteps(this.turns, workersByStep(terminals(), this.status.run));
    this.turns = turns;
    if (steps.length === 0) return;
    this.busy = true;
    cx.spawn(async (cx) => {
      for (const step of steps) {
        // The CLI validates the step's artifact and appends to its journal, or does nothing.
        await exec("taith", ["observe", step, "--planning", this.folder], { timeout: 30000 }).catch(() => null);
      }
      this.busy = false;
      this.refresh(cx);
    });
  }

  approve(step, cx) {
    cx.spawn(async (cx) => {
      const r = await exec("taith", ["approve", step, "--planning", this.folder], { timeout: 10000 }).catch((e) => ({ code: 1, stdout: "", stderr: String(e) }));
      if (r.code !== 0) notify({ title: "taith approve failed", body: (r.stderr || r.stdout).trim(), level: "error" });
      // Tell the lead, so it does not wait for a word from the person that already came as a click.
      else if (this.lead) await exec("hc", ["send", this.lead, `[taith] The person approved ${step} in Herdr. Run \`taith next\`.`]).catch(() => null);
      this.refresh(cx);
    });
  }

  render(cx) {
    const t = theme();
    const root = v_flex().id("root").size_full().bg(t.surface).p(10).gap(8).text_size(13);
    if (!this.status) {
      return root.child(div().text_color(this.error ? t.blocked : t.muted).child(this.error ?? "Loading the run…"));
    }
    // terminals() is live: reading it here re-renders on every hc status or label change.
    this.cols = columns(this.status, workersByStep(terminals(), this.status.run));
    const { keys, alerts } = newAlerts(this.alertKeys, this.cols);
    this.alertKeys = keys;
    // Notify only while the person is away; the cards already show it otherwise.
    // notify() uses the delivery chosen in Settings > Alerts; a click focuses the worker or the lead.
    if (!window()?.active) {
      for (const a of alerts) {
        const terminal = this.cols.flat().find((c) => c.id === a.tag)?.terminal ?? this.lead;
        notify({ title: a.title, body: a.body, level: "warning", action: terminal ? { name: "agent.focus", args: { terminal } } : undefined });
      }
    }

    const header = h_flex().justify_between().child(
      div().font_semibold().child(`${this.status.run} · ${this.status.playbook}${this.status.finished ? " · finished" : ""}`),
    ).child(div().text_color(t.dim).child(this.error ? `stale: ${this.error}` : this.status.stale?.length ? `${this.status.stale.length} late reports` : ""));

    const board = h_flex().gap(8).flex_1().overflow_x_scrollbar().children(
      this.cols.map((col, i) => v_flex().id(`col-${i}`).gap(6).w(190).children(col.map((c) => this.cardView(c, t)))),
    );
    return root.child(header).child(board);
  }

  cardView(c, t) {
    const tone = t[c.tone] ?? t.idle;
    let box = v_flex().id(`card-${c.id}`).gap(2).p(8).rounded(6).border(1).border_color(tone).bg(t.raised)
      .child(h_flex().gap(6).child(div().w(8).h(8).rounded(4).bg(tone)).child(div().font_semibold().child(c.title)))
      .child(div().text_color(t.muted).truncate().child(c.subtitle));
    if (c.note) box = box.child(div().text_color(t.dim).truncate().child(c.note));
    if (c.terminal) {
      box = box.hover((s) => s.bg(t.hover)).on_click(() => run("terminal.peek", { terminal: c.terminal }));
    }
    if (c.canApprove) {
      box = box.child(
        div().id(`approve-${c.id}`).mt(4).px(8).py(2).rounded(4).bg(t.solid).text_color(t.solid_foreground)
          .child("Approve")
          .on_click((_e, cx) => this.approve(c.id, cx)),
      );
    }
    return box;
  }

  close() {
    this.watch?.cancel();
  }
}
