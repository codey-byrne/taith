// Pure logic for the taith-run mod: no herdr imports, so bun can test it.
//
// The mod never decides anything about the run. It reads the state the taith
// CLI prints (`taith status --json`, schema 1, see ../../contract.md), joins it
// with live hc terminals by label, and turns the result into cards, alerts and,
// only when asked, "observe" calls back into the CLI.

export const SCHEMA = 1;

/** Parses `taith status --json`. Returns {status} or {error}; never throws. */
export function parseStatus(text) {
  let value;
  try {
    value = JSON.parse(text);
  } catch (e) {
    return { error: `taith status printed something that is not JSON: ${String(e).slice(0, 120)}` };
  }
  if (!value || typeof value !== "object") return { error: "taith status printed no object" };
  if (value.schema !== SCHEMA) {
    // Fail closed: a newer CLI may mean phases this view would misdraw.
    return { error: `taith status schema ${value.schema}, this mod reads ${SCHEMA}: update one of them` };
  }
  if (!Array.isArray(value.steps)) return { error: "taith status has no steps" };
  return { status: value };
}

/** Live terminals of this run, by step id. The CLI labels every worker it starts
 *  with taith.run=<run> and taith.step=<step>; anything else is ignored. */
export function workersByStep(terminals, run) {
  const out = new Map();
  for (const t of terminals ?? []) {
    const labels = t.labels ?? {};
    if (labels["taith.run"] !== run || !labels["taith.step"]) continue;
    const step = labels["taith.step"];
    const prev = out.get(step);
    // A retried step leaves older terminals behind: prefer the highest taith.epoch, then a live one.
    const epoch = Number(labels["taith.epoch"] ?? 0);
    const prevEpoch = Number(prev?.labels?.["taith.epoch"] ?? 0);
    if (!prev || epoch > prevEpoch || (epoch === prevEpoch && prev.state !== "live" && t.state === "live")) out.set(step, t);
  }
  return out;
}

/** Steps laid out in columns by dependency depth: taith's playbooks are mostly a
 *  line, so columns read as phases and no edges need drawing. */
export function columns(status, workers) {
  const byId = new Map(status.steps.map((s) => [s.id, s]));
  const depth = new Map();
  const visiting = new Set();
  const depthOf = (id) => {
    if (depth.has(id)) return depth.get(id);
    if (visiting.has(id)) return 0; // a cycle is the CLI's bug; draw it flat rather than hang
    visiting.add(id);
    const step = byId.get(id);
    const d = Math.max(-1, ...(step?.after ?? []).filter((a) => byId.has(a)).map(depthOf)) + 1;
    visiting.delete(id);
    depth.set(id, d);
    return d;
  };
  const cols = [];
  for (const step of status.steps) {
    const d = depthOf(step.id);
    (cols[d] ??= []).push(card(step, workers.get(step.id)));
  }
  return cols.filter(Boolean);
}

/** What one card shows. `tone` picks a theme colour: working, blocked, done, idle, unknown. */
export function card(step, worker) {
  const live = worker?.state === "live" ? worker.status ?? null : null;
  let tone = "idle";
  let label = step.phase;
  switch (step.phase) {
    case "running":
      tone = live === "blocked" || live === "error" ? "blocked" : "working";
      label = live === "blocked" ? "running, worker needs you" : "running";
      break;
    case "blocked":
      tone = "blocked";
      label = "question for you";
      break;
    case "awaiting_person":
      tone = "blocked";
      label = step.gate === "consent" ? "needs your consent" : "needs your sign-off";
      break;
    case "failed":
      tone = "blocked";
      label = "failed";
      break;
    case "done":
      tone = "done";
      break;
    case "skipped":
      tone = "unknown";
      break;
  }
  const rounds = step.max_rounds ? ` · round ${step.round ?? 0}/${step.max_rounds}` : "";
  // The CLI names the step's skill; older drafts of the contract said role.
  const who = step.skill ?? step.role ?? step.run ?? "";
  return {
    id: step.id,
    role: who,
    phase: step.phase,
    tone,
    title: step.id,
    subtitle: `${who} · ${label}${rounds}`,
    note: step.detail ?? step.note ?? null,
    terminal: worker?.address ?? step.terminal ?? null,
    canApprove: step.phase === "awaiting_person",
  };
}

/** Which cards newly need the person, compared with the last refresh.
 *  Keyed by step and phase, so a step that needs the person twice alerts twice. */
export function newAlerts(previousKeys, cols) {
  const keys = new Set();
  const alerts = [];
  for (const c of cols.flat()) {
    if (c.tone !== "blocked") continue;
    const key = `${c.id}:${c.phase}`;
    keys.add(key);
    if (!previousKeys.has(key)) alerts.push({ tag: c.id, title: `taith: ${c.title}`, body: c.subtitle });
  }
  return { keys, alerts };
}

/** Optional event pump. For each worker whose turn counter rose or that finished
 *  since the last look, the step to report to `taith observe`. The CLI validates the
 *  artifact and decides; the mod only says "look now". Off by default (see README). */
export function pumpSteps(previousTurns, workers) {
  const turns = new Map();
  const steps = [];
  for (const [step, t] of workers) {
    const now = `${t.state}:${t.turn ?? 0}`;
    turns.set(step, now);
    const before = previousTurns.get(step);
    if (before !== undefined && before !== now) steps.push(step);
  }
  return { turns, steps };
}
