// A stand-in for `claude plugin test` where hooks modules are turned off by
// policy (as in this cloud container). It loads register.js, fires events
// through its hooks with a stubbed `$`, and stubs core's answer as `next`.
// Run: node --test tests/harness.test.mjs
import { test } from 'node:test'
import assert from 'node:assert/strict'

async function load() {
  const mod = await import(`../hooks/register.js?${Math.random()}`) // fresh module state per test
  const hooks = {}
  mod.register((name, a, b) => {
    hooks[name] = typeof a === 'function' ? a : b
  })
  return hooks
}

const STATE = {
  feature: 'export-csv',
  dir: '/p/.planning/export-csv',
  tier: 'feature',
  phase: 'build (slice 2 of 3)',
  must: [
    { path: '/t/skills/lead/playbooks/feature.md', chars: 10 },
    { path: '/p/.planning/export-csv/outline.md', chars: 10 },
  ],
  refs: [{ path: '/p/.planning/export-csv/design.md', chars: 10 }],
}

function makeApi(getState, opts = {}) {
  const calls = { compact: [], anchorStdin: [] }
  const $ = {
    plugin: { root: '/t/experiments/compaction/mod' },
    process: {
      hookEnv: async () => ({}),
      run: async (argv, init) => {
        if (argv[2] === 'state') return { exitCode: 0, stdout: JSON.stringify(getState()) }
        calls.anchorStdin.push(init.stdin)
        return { exitCode: 0, stdout: 'TAITH SUMMARY RULES' }
      },
    },
    fs: { read: async (p) => `contents of ${p}` },
    session: {
      usage: async () => ({ context: { tokens: opts.tokens ?? 300_000, window: 1_000_000 } }),
      compact: async (args) => {
        if (opts.busy && opts.busy()) throw new Error('rejects while a turn runs')
        calls.compact.push(args)
        return { messages: [] }
      },
    },
  }
  return { $, calls }
}

const core = (messages) => async (e) => ({ messages, seen: e })

test('a threshold compaction gets taith instructions and the anchors appended', async () => {
  const hooks = await load()
  const { $ } = makeApi(() => STATE)
  let seen
  const out = await hooks['session.compact']($, { trigger: 'auto', messages: [] }, async (e) => {
    seen = e
    return { messages: [{ role: 'user', text: 'SUMMARY', toolUses: [] }] }
  })
  assert.equal(seen.instructions, 'TAITH SUMMARY RULES')
  const texts = out.messages.map((m) => m.text)
  assert.equal(texts[0], 'SUMMARY')
  assert.match(texts[1], /phase: build \(slice 2 of 3\)/)
  assert.match(texts[1], /design\.md/)
  assert.match(texts[2], /contents of \/t\/skills\/lead\/playbooks\/feature\.md/)
  assert.match(texts[3], /contents of \/p\/\.planning\/export-csv\/outline\.md/)
  assert.equal(out.messages.length, 4)
})

test("a manual /compact passes the person's focus text to anchor.py", async () => {
  const hooks = await load()
  const { $, calls } = makeApi(() => STATE)
  await hooks['session.compact']($, { trigger: 'manual', instructions: 'keep the quoting debate', messages: [] }, core([]))
  assert.match(calls.anchorStdin[0], /keep the quoting debate/)
})

test('outside a taith feature the compaction passes through untouched', async () => {
  const hooks = await load()
  const { $ } = makeApi(() => null)
  let seen
  const out = await hooks['session.compact']($, { trigger: 'auto', messages: [] }, async (e) => {
    seen = e
    return { messages: [{ role: 'user', text: 'SUMMARY' }] }
  })
  assert.equal(out.messages.length, 1)
  assert.equal(seen.instructions, undefined)
})

test('subagent and precompute compactions get no anchors', async () => {
  const hooks = await load()
  const { $ } = makeApi(() => STATE)
  const sub = await hooks['session.compact']($, { trigger: 'auto', agentId: 'a1', messages: [] }, core([{ text: 'S' }]))
  assert.equal(sub.messages.length, 1)
  const pre = await hooks['session.compact']($, { trigger: 'precompute', messages: [] }, core([{ text: 'P' }]))
  assert.equal(pre.messages.length, 1)
})

test('a skipped compaction stays skipped', async () => {
  const hooks = await load()
  const { $ } = makeApi(() => STATE)
  const out = await hooks['session.compact']($, { trigger: 'auto', messages: [] }, async () => ({ skip: 'PreCompact hook blocked' }))
  assert.deepEqual(out, { skip: 'PreCompact hook blocked' })
})

async function boundaryRun({ tokens, busyOnce = false }) {
  const hooks = await load()
  let state = { ...STATE, phase: 'outline' }
  let busy = busyOnce
  const { $, calls } = makeApi(() => state, { tokens, busy: () => (busy ? ((busy = false), true) : false) })
  const pass = async (e) => e
  await hooks['turn.complete']($, { reason: 'answer' }, pass) // phase seen: outline
  state = { ...STATE, phase: 'build (slice 1 of 3)' }
  await hooks['turn.complete']($, { reason: 'answer' }, pass) // outline -> build
  await hooks['session.state']($, { status: 'busy' }, pass) // never while busy
  await hooks['session.state']($, { status: 'waiting', waitingFor: 'input needed' }, pass)
  await hooks['session.state']($, { status: 'idle' }, pass)
  return calls.compact
}

test('outline -> build compacts once, when the session is no longer busy', async () => {
  const compactions = await boundaryRun({ tokens: 300_000 })
  assert.equal(compactions.length, 1)
  assert.match(compactions[0].instructions, /Phase boundary/)
})

test('a boundary compaction refused because a turn started is retried at the next idle', async () => {
  const compactions = await boundaryRun({ tokens: 300_000, busyOnce: true })
  assert.equal(compactions.length, 1)
})

test('no boundary compaction while the context is small', async () => {
  const compactions = await boundaryRun({ tokens: 40_000 })
  assert.equal(compactions.length, 0)
})
