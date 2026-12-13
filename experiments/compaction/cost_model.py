#!/usr/bin/env python3
"""Rough cost model of the MAIN session of a single-session taith feature run.

Every number below is an assumption, not a measurement. Change them and rerun.
Prices: Claude Opus 5.5 API list prices (platform.claude.com pricing, 2026-12-13):
input $4/MTok, 5m cache write $5, 1h cache write $8, cache read $0.20, output $20.
Subagent (worker, explorer, reviewer) costs are left out: they are the same
whatever the main session's compaction policy is.
"""
from dataclasses import dataclass

READ, WRITE_5M, WRITE_1H, OUT = 0.20e-6, 5e-6, 8e-6, 20e-6
BASE = 30_000            # system prompt, tools, CLAUDE.md, skill descriptions
SUMMARY = 12_000         # compaction summary tokens (output of the summarizer)
ANCHORS = 15_000         # lead SKILL.md + playbook + outline.md + one brief, re-attached
OUT_PER_REQ = 700        # average output tokens per main-loop request


@dataclass
class Phase:
    name: str
    requests: int
    growth: int  # tokens the phase adds to the main context


def run(phases, window, boundary=False, ttl_write=WRITE_1H, idle_gaps=0, label=""):
    ctx, cost, compactions, peak = BASE, 0.0, 0, BASE
    for ph in phases:
        if boundary and ph.name == "build" and ctx > 120_000:
            cost += ctx * READ + SUMMARY * OUT          # summarizer request
            ctx = BASE + SUMMARY + ANCHORS
            cost += ctx * ttl_write                      # rebuild the cache once
            compactions += 1
        step = ph.growth / ph.requests
        for _ in range(ph.requests):
            cost += ctx * READ + step * ttl_write + OUT_PER_REQ * OUT
            ctx += step
            peak = max(peak, ctx)
            if ctx >= window * 0.9175:                   # 400k "auto" fires near 367k
                cost += ctx * READ + SUMMARY * OUT
                ctx = BASE + SUMMARY + ANCHORS
                cost += ctx * ttl_write
                compactions += 1
    # a person away past the cache TTL: the next request rewrites the whole prefix
    cost += idle_gaps * ctx * ttl_write
    return f"{label:44s} peak {peak/1e3:5.0f}k  compactions {compactions}  main-session cost ${cost:6.2f}"


TYPICAL = [
    Phase("clarify", 10, 10_000),
    Phase("research", 25, 35_000),
    Phase("design", 80, 85_000),
    Phase("outline", 25, 20_000),
    Phase("build", 90, 90_000),     # 6 slices: brief, worker result, checker result, verify output
    Phase("review", 40, 40_000),    # review axes as subagents, one fix round
    Phase("pr", 15, 10_000),
]
HEAVY = [
    Phase("clarify", 15, 15_000),
    Phase("research", 40, 60_000),
    Phase("design", 160, 170_000),
    Phase("outline", 40, 35_000),
    Phase("build", 220, 230_000),   # 12 slices with retries
    Phase("review", 90, 100_000),   # two review rounds
    Phase("pr", 25, 15_000),
]

if __name__ == "__main__":
    for name, phases in (("typical feature", TYPICAL), ("heavy feature", HEAVY)):
        print(f"\n{name}: {sum(p.requests for p in phases)} main-loop requests")
        print(run(phases, 1_000_000, label="1M window, no compaction"))
        print(run(phases, 400_000, label="auto 400k (the default)"))
        print(run(phases, 400_000, boundary=True, label="auto 400k + boundary compaction"))
        print(run(phases, 200_000, label="200k window"))
        print(run(phases, 400_000, boundary=True, ttl_write=WRITE_5M, label="400k + boundary, API key (5m TTL)"))
