import { expect, test } from 'claude-code/testing'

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

function stubAnchor(on, state, seen = {}) {
  on('process.hookEnv', () => ({ value: {} }))
  on('process.run', (_$, e) => {
    const cmd = e.argv?.[2] ?? e[0]?.[2]
    if (cmd === 'state') return { value: { exitCode: 0, stdout: JSON.stringify(state), stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    seen.instructionsInput = e.init?.stdin ?? e[1]?.stdin
    return { value: { exitCode: 0, stdout: 'TAITH SUMMARY RULES', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('fs.read', (_$, e) => ({ value: `contents of ${e.path ?? e[0]}` }))
}

test('a threshold compaction gets taith instructions and the anchors appended', async ($, on) => {
  const seen = {}
  stubAnchor(on, STATE, seen)
  on('session.compact', (_$, e) => {
    seen.instructions = e.instructions
    return { messages: [{ role: 'user', text: 'SUMMARY', toolUses: [] }] }
  })

  const out = await $.session.compact({ trigger: 'auto', messages: [] })

  expect(seen.instructions).toBe('TAITH SUMMARY RULES')
  const texts = out.messages.map((m) => m.text)
  expect(texts[0]).toBe('SUMMARY')
  expect(texts[1]).toContain('phase: build (slice 2 of 3)')
  expect(texts[1]).toContain('design.md') // listed as on-demand, not inlined
  expect(texts[2]).toContain('contents of /t/skills/lead/playbooks/feature.md')
  expect(texts[3]).toContain('contents of /p/.planning/export-csv/outline.md')
  expect(out.messages.length).toBe(4)
})

test('a manual /compact keeps the person\'s own focus text', async ($, on) => {
  const seen = {}
  stubAnchor(on, STATE, seen)
  on('session.compact', () => ({ messages: [] }))
  await $.session.compact({ trigger: 'manual', instructions: 'keep the quoting debate', messages: [] })
  expect(seen.instructionsInput).toContain('keep the quoting debate')
})

test('outside a taith feature the mod does nothing', async ($, on) => {
  const seen = {}
  stubAnchor(on, null, seen)
  on('session.compact', (_$, e) => {
    seen.instructions = e.instructions
    return { messages: [{ role: 'user', text: 'SUMMARY', toolUses: [] }] }
  })
  const out = await $.session.compact({ trigger: 'auto', messages: [] })
  expect(out.messages.length).toBe(1)
  expect(seen.instructions).toBeUndefined()
})

test('a subagent compaction is left alone', async ($, on) => {
  stubAnchor(on, STATE)
  on('session.compact', () => ({ messages: [{ role: 'user', text: 'SUB', toolUses: [] }] }))
  const out = await $.session.compact({ trigger: 'auto', agentId: 'a1', messages: [] })
  expect(out.messages.length).toBe(1)
})

test('a precomputed summary gets instructions but no anchors yet', async ($, on) => {
  stubAnchor(on, STATE)
  on('session.compact', () => ({ messages: [{ role: 'user', text: 'PRE', toolUses: [] }] }))
  const out = await $.session.compact({ trigger: 'precompute', messages: [] })
  expect(out.messages.length).toBe(1)
})

test('moving from outline to build compacts once the session is idle', async ($, on) => {
  let state = { ...STATE, phase: 'outline' }
  stubAnchor(on, null)
  on('process.run', (_$, e) => ({ value: { exitCode: 0, stdout: JSON.stringify(state), stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }))
  on('session.usage', () => ({ value: { startedAt: 0, context: { tokens: 300_000, window: 1_000_000, percent: 30 }, rateLimits: [] } }))
  const compactions = []
  on('session.compact', (_$, e) => {
    compactions.push(e)
    return { messages: [] }
  })

  await $.turn.complete({ reason: 'answer', answer: 'outline written' }) // phase seen: outline
  state = { ...STATE, phase: 'build (slice 1 of 3)' }
  await $.turn.complete({ reason: 'answer', answer: 'go' }) // outline -> build
  await $.session.state({ status: 'waiting', waitingFor: 'input needed' })

  expect(compactions.length).toBe(1)
  expect(compactions[0].instructions).toContain('Phase boundary')

  await $.session.state({ status: 'idle' })
  expect(compactions.length).toBe(1) // once only
})

test('no boundary compaction when the context is still small', async ($, on) => {
  let state = { ...STATE, phase: 'design' }
  stubAnchor(on, null)
  on('process.run', () => ({ value: { exitCode: 0, stdout: JSON.stringify(state), stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }))
  on('session.usage', () => ({ value: { startedAt: 0, context: { tokens: 40_000, window: 1_000_000, percent: 4 }, rateLimits: [] } }))
  const compactions = []
  on('session.compact', (_$, e) => (compactions.push(e), { messages: [] }))
  await $.turn.complete({ reason: 'answer', answer: '' })
  state = { ...STATE, phase: 'build (slice 1 of 2)' }
  await $.turn.complete({ reason: 'answer', answer: '' })
  await $.session.state({ status: 'idle' })
  expect(compactions.length).toBe(0)
})
