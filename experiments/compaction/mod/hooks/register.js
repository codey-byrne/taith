// taith-anchor: deterministic compaction for a single-session taith lead.
//
// 1. Every compaction of the main conversation (threshold, /compact, idle, this
//    mod) gets taith's summary instructions, and the phase's anchor files are
//    appended verbatim after the summary. No 10,000-character hook cap applies:
//    the anchors are messages, not hook output.
// 2. When the phase on disk moves from design or outline into the build, the
//    mod compacts once the session goes idle. That is the "fresh lead reads
//    outline.md" split from lead/SKILL.md, done in place and by code.
//
// The phase and the anchor list come from bin/anchor.py, the same code the
// settings-hook variant runs, so both variants agree.

const BOUNDARY_FLOOR = 120_000 // tokens; below this a boundary compaction saves too little

let lastPhase = null
let boundaryPending = false

async function anchor($, cmd, input) {
  const r = await $.process.run(['python3', `${$.plugin.root}/bin/anchor.py`, cmd], {
    env: await $.process.hookEnv(),
    stdin: input ? JSON.stringify(input) : '',
  })
  return r.exitCode === 0 ? r.stdout : ''
}

async function readState($) {
  try {
    return JSON.parse((await anchor($, 'state')) || 'null')
  } catch {
    return null
  }
}

const stage = (phase) => (phase ?? '').split(' ')[0] // "build (slice 2 of 3)" -> "build"

export function register(on) {
  on('session.compact', async ($, e, next) => {
    if (e.agentId) return next(e) // a subagent's own compaction: leave it alone
    const state = await readState($)
    if (!state) return next(e) // not a taith session

    const instructions = await anchor($, 'precompact', { custom_instructions: e.instructions ?? null })
    const out = await next({ ...e, instructions })
    // A precomputed summary is kept for later; anchors go on when it is applied.
    if (out.skip || e.trigger === 'precompute') return out

    const anchors = [
      {
        role: 'user',
        text:
          `[taith compaction anchor] Feature "${state.feature}", ${state.tier} playbook, phase: ${state.phase}. ` +
          `Artifacts: ${state.dir}/. The files below are current; continue the playbook from this phase.` +
          (state.refs.length ? ` On demand only, by section: ${state.refs.map((r) => r.path).join(', ')}.` : ''),
        toolUses: [],
      },
    ]
    for (const m of state.must) {
      const body = await $.fs.read(m.path)
      anchors.push({ role: 'user', text: `<file path="${m.path}">\n${body}\n</file>`, toolUses: [] })
    }
    lastPhase = state.phase
    return { ...out, messages: [...out.messages, ...anchors] }
  })

  on('turn.complete', async ($, e, next) => {
    const result = await next(e)
    if (e.agentId) return result
    const state = await readState($)
    if (state) {
      const from = stage(lastPhase)
      if ((from === 'design' || from === 'outline') && stage(state.phase) === 'build') boundaryPending = true
      lastPhase = state.phase
    }
    return result
  })

  // $.session.compact rejects while a turn runs, so the boundary compaction
  // waits for the session to go idle or to wait on the person.
  on('session.state', async ($, e, next) => {
    const result = await next(e)
    if (!boundaryPending || e.status === 'busy') return result
    const { context } = await $.session.usage()
    boundaryPending = false
    if ((context.tokens ?? 0) < BOUNDARY_FLOOR) return result
    try {
      await $.session.compact({
        instructions:
          'Phase boundary: the design is settled and outline.md is written. Keep only what the build needs ' +
          'that is not in outline.md: the outline-check state and anything the person said about it.',
      })
    } catch (err) {
      boundaryPending = true // a turn started first; try again at the next idle
    }
    return result
  })
}
