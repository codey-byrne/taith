import { test, expect } from "bun:test";
import { readFileSync } from "node:fs";
import { parseStatus, workersByStep, columns, newAlerts, pumpSteps } from "../mods/taith-run/model.js";

const fixture = readFileSync(new URL("../fixtures/status-design-gate.json", import.meta.url), "utf8");
const term = (address: string, step: string, extra: Record<string, unknown> = {}) =>
  ({ address, state: "live", status: "idle", turn: 1, labels: { "taith.run": "feat-login", "taith.step": step }, ...extra });

test("parses schema 1 and refuses anything else", () => {
  expect(parseStatus(fixture).status.run).toBe("feat-login");
  expect(parseStatus(JSON.stringify({ ...JSON.parse(fixture), schema: 2 })).error).toContain("schema 2");
  expect(parseStatus("warning: something\n{").error).toContain("not JSON");
});

test("a retried step shows its newest epoch's terminal", () => {
  const ws = workersByStep([
    term("t9", "build", { labels: { "taith.run": "feat-login", "taith.step": "build", "taith.epoch": "2" } }),
    term("t3", "build", { labels: { "taith.run": "feat-login", "taith.step": "build", "taith.epoch": "1" } }),
  ], "feat-login");
  expect(ws.get("build").address).toBe("t9");
});

test("workers are matched by run and step label, live terminal preferred", () => {
  const ws = workersByStep([
    term("t5", "design", { state: "finished" }),
    term("t9", "design"),
    term("t7", "design", { labels: { "taith.run": "other", "taith.step": "design" } }),
    { address: "t1", state: "live", labels: {} },
  ], "feat-login");
  expect([...ws.keys()]).toEqual(["design"]);
  expect(ws.get("design").address).toBe("t9");
});

test("a linear playbook lays out one step per column, with the gate asking for sign-off", () => {
  const { status } = parseStatus(fixture);
  const cols = columns(status, workersByStep([term("t5", "design")], "feat-login"));
  expect(cols.map((c) => c.map((x) => x.id))).toEqual([["clarify"], ["research"], ["design"], ["outline"], ["build"], ["review"], ["pr"]]);
  const design = cols[2][0];
  expect(design.canApprove).toBe(true);
  expect(design.tone).toBe("blocked");
  expect(design.subtitle).toBe("design · needs your sign-off");
  expect(cols[5][0].subtitle).toBe("review · pending · round 0/3");
});

test("parallel steps share a column and a cycle does not hang", () => {
  const status = { schema: 1, run: "r", playbook: "p", steps: [
    { id: "a", role: "x", after: [], phase: "done" },
    { id: "b", role: "x", after: ["a"], phase: "running" },
    { id: "c", role: "x", after: ["a"], phase: "running" },
    { id: "d", role: "x", after: ["e"], phase: "pending" },
    { id: "e", role: "x", after: ["d"], phase: "pending" },
  ] };
  const cols = columns(status, new Map());
  expect(cols[1].map((c) => c.id)).toContain("b");
  expect(cols[1].map((c) => c.id)).toContain("c");
  expect(cols.flat()).toHaveLength(5);
});

test("a running worker that is blocked on a permission prompt shows as needing the person", () => {
  const status = { schema: 1, run: "feat-login", playbook: "p", steps: [{ id: "build", role: "builder", after: [], phase: "running" }] };
  const [[card]] = columns(status, workersByStep([term("t8", "build", { status: "blocked" })], "feat-login"));
  expect(card.tone).toBe("blocked");
  expect(card.terminal).toBe("t8");
});

test("alerts fire once per step and phase", () => {
  const { status } = parseStatus(fixture);
  const cols = columns(status, new Map());
  const first = newAlerts(new Set(), cols);
  expect(first.alerts.map((a) => a.tag)).toEqual(["design"]);
  expect(newAlerts(first.keys, cols).alerts).toEqual([]);
});

test("the pump reports a step only when its worker's turn or state changes", () => {
  let r = pumpSteps(new Map(), workersByStep([term("t5", "design")], "feat-login"));
  expect(r.steps).toEqual([]); // first look only records
  r = pumpSteps(r.turns, workersByStep([term("t5", "design")], "feat-login"));
  expect(r.steps).toEqual([]);
  r = pumpSteps(r.turns, workersByStep([term("t5", "design", { turn: 2 })], "feat-login"));
  expect(r.steps).toEqual(["design"]);
  r = pumpSteps(r.turns, workersByStep([term("t5", "design", { turn: 2, state: "finished" })], "feat-login"));
  expect(r.steps).toEqual(["design"]);
});
