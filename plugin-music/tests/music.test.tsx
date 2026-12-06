import { expect, test } from 'claude-code/testing'

const tick = () => new Promise(resolve => setTimeout(resolve, 50))

const PANE = {
  plugin: 'salt-music',
  component: 'Pane',
  requestId: 'salt-music',
  props: {
    title: 'salt music',
    isFocused: false,
    bodyColumns: 40,
    placement: 'dock',
    scroll: { offset: 0, bodyRows: 30 },
    view: {},
  },
} as const

/** A mood player that answers like `salt-lang mood`, and the requests it heard. */
function fakePlayer() {
  const heard: string[] = []
  const bodies: string[] = []
  // Requests that came without the X-Salt header (they do not keep the player alive).
  const bare: string[] = []
  const state = {
    playing: true, mood: 'focus', intensity: 1, volume: 0.7, reason: 'started', resting: false, keep: false, bar: 1,
    moods: ['focus', 'work', 'tension'],
    song: { number: 1, title: 'Paper Compiler', style: 'lofi', summary: 'D major, 80 bpm, rhodes and kalimba' },
    saved: null as string | null, next: null as string | null, style: 'lofi', version: '1.4.0', player: 'salt-mood',
    // Left out, like a player from before 1.5.4; null once a test makes it a newer one.
    recording: undefined as undefined | null | { path: string; active: boolean; seconds: number; length: number; error: string | null },
  }
  const answer = (url: string, method: string, body?: unknown, headers?: Record<string, string>) => {
    const u = new URL(url)
    if (method === 'POST') heard.push(`${u.pathname}${u.search}`)
    if (headers?.['X-Salt'] !== '1') bare.push(`${method} ${u.pathname}`)
    if (body !== undefined) bodies.push(String(body))
    const q = u.searchParams
    if (u.pathname === '/api/mood') {
      state.mood = q.get('name') ?? state.mood
      if (q.get('intensity')) state.intensity = Number(q.get('intensity'))
      state.reason = q.get('reason') ?? 'you'
      state.resting = false
    }
    if (u.pathname === '/api/rest') state.resting = true
    if (u.pathname === '/api/stop') state.playing = false
    if (u.pathname === '/api/play') state.playing = true
    if (u.pathname === '/api/save') state.saved = '/Users/me/Music/salt/paper_compiler.slt'
    if (u.pathname === '/api/next') state.next = 'Glass Harbour'
    if (u.pathname === '/api/record') {
      if (state.recording === undefined) return { status: 404, ok: false, headers: {}, text: 'not found' }
      const length = Number(q.get('seconds') ?? 60)
      if (q.get('stop') === '1') {
        if (state.recording) state.recording = { ...state.recording, active: false, length: state.recording.length }
      }
      else if (state.recording?.active) return { status: 400, ok: false, headers: {}, text: 'Already recording' }
      else state.recording = { path: '/Users/me/Music/salt/paper_compiler_recording.wav', active: true, seconds: 0, length, error: null }
    }
    return { status: 200, ok: true, headers: {}, text: JSON.stringify(state) }
  }
  return { heard, bodies, bare, state, answer }
}

type Answer = ReturnType<ReturnType<typeof fakePlayer>['answer']>

// The commands the mod registered, as it registered them.
const commands: Record<string, unknown>[] = []
// What the mod's toasts said.
const toasts: string[] = []

/** The hooks around the mod; `fetch` stands in for the player when a test needs another answer. */
function engine(
  on: Parameters<Parameters<typeof test>[1]>[1],
  player: ReturnType<typeof fakePlayer>,
  store: Map<string, unknown>,
  fetch?: () => Answer,
) {
  on('http.fetch', (_, e) => ({
    value: fetch?.() ?? player.answer(e.url, e.init?.method ?? 'GET', e.init?.body, e.init?.headers as Record<string, string> | undefined),
  }))
  on('store.get', (_, e) => ({ value: store.get(e.key) }))
  on('store.set', (_, e) => { store.set(e.key, e.value); return { value: { isSet: true, version: 1 } } })
  on('store.delete', (_, e) => { store.delete(e.key); return { value: undefined } })
  on('store.keys', () => ({ value: [...store.keys()] }))
  on('session.id', () => ({ value: 'me' }))
  on('command.register', (_, e) => {
    commands.push(e as unknown as Record<string, unknown>)
    return { value: { command: 'music' } }
  })
  on('tool.register', () => ({ value: { tool: 'mcp__salt-music__salt_music' } }))
  on('clock.every', () => ({ value: undefined }))
  on('clock.sleep', async () => { await new Promise(r => setTimeout(r, 20)); return { value: undefined } })
  on('ui.toast', (_, e) => { toasts.push(JSON.stringify(e)); return { value: undefined } })
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.close', () => ({ value: undefined }))
  on('model.complete', () => ({
    value: { isAnswered: true, text: JSON.stringify({ title: 'Failing Tests Blues', style: 'jazz', energy: 0.7, brightness: 0.3, taste: '' }) },
  }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
}

test('the music follows Claude, asks for a song brief, and winds down when Claude stops', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  // The first test run fails, the next one passes.
  let runs = 0
  on('tool.call', (_, e) => (e.tool === 'Bash' ? { result: {}, isError: ++runs === 1 } : { result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()

  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await tick()
  expect(player.state.mood).toBe('focus')
  expect(player.heard.some(r => r.startsWith('/api/song'))).toBe(true)
  expect(player.bodies.some(b => b.includes('Failing Tests Blues'))).toBe(true)

  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await tick()
  expect(player.state.mood).toBe('work')

  await $.tool.call({ tool: 'Bash', command: 'cargo test' })
  await tick()
  expect(player.state.mood).toBe('tension')
  expect(player.state.reason).toBe('tests failing')

  await $.tool.call({ tool: 'Bash', command: 'cargo test' })
  await tick()
  expect(player.state.mood).toBe('work')
  expect(player.state.reason).toBe('tests passed')

  await $.turn.complete({ turnId: 't1', reason: 'answer', answer: 'Fixed.', durationMs: 1000, isAborted: false })
  await tick()
  await tick()
  expect(player.heard.some(r => r.startsWith('/api/sting?name=done'))).toBe(true)
  expect(player.state.mood).toBe('focus')
  expect(player.state.resting).toBe(true)
  // A song for the moment after: one more brief, about what was finished.
  expect(player.heard.filter(r => r.startsWith('/api/song')).length).toBe(2)
})

test('a turn that ends while work carries on does not wind the music down', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await tick()
  // A slash command mid-turn ends a turn; the work goes on at once.
  await $.turn.complete({ turnId: 't2', reason: 'answer', answer: '', durationMs: 10, isAborted: false })
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await tick()
  await tick()
  expect(player.heard.some(r => r.startsWith('/api/rest'))).toBe(false)
  expect(player.state.mood).toBe('work')
})

test('it stays quiet until it is turned on', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', false]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await tick()
  expect(player.heard).toEqual([])
})

test('/music with words sets the taste and asks for a song in it', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>()
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.command.run({ command: 'music', args: 'lofi and chill' } as never)
  await tick()
  expect(store.get('style')).toBe('lofi and chill')
  expect(store.get('enabled')).toBe(true)
  expect(player.heard.some(r => r.startsWith('/api/song?force=1'))).toBe(true)
  // A taste the listener named holds: the player does not drift away from it.
  expect(player.bodies.some(b => JSON.parse(b).hold === true)).toBe(true)
})

test('the pane skips, saves, keeps and turns the feature off', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()

  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /♪ Paper Compiler/ }))?.text).toBe('♪ Paper Compiler')

  await ui.press({ key: 'next' })
  await tick()
  expect(player.heard).toContain('/api/next')

  await ui.press({ key: 'save' })
  await tick()
  expect(player.heard).toContain('/api/save')
  expect((await ui.find({ type: 'Text', text: /Saved at/ }))?.text).toBe('Saved at /Users/me/Music/salt/paper_compiler.slt')

  await ui.press({ key: 'keep' })
  await tick()
  expect(player.heard).toContain('/api/keep?on=1')

  await ui.press({ key: 'off' })
  await tick()
  expect(player.heard).toContain('/api/quit')
  expect(store.get('enabled')).toBe(false)
  await ui.unmount()
})

test('the row above the prompt shows the song and pauses it', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()

  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  expect((await band.find({ type: 'Text', text: /♪/ }))?.text).toBe('♪ Paper Compiler · lofi')
  await band.press({ key: 'band-toggle' })
  await tick()
  expect(player.heard).toContain('/api/stop')
  expect(player.state.playing).toBe(false)
  await band.unmount()
})

test('the row says what happened to the tests in words that read right', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  let fail = true
  on('tool.call', () => ({ result: {}, isError: fail }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  const line = async () => (await band.find({ type: 'Text', text: /♪/ }))?.text

  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await tick()
  expect(await line()).toBe('♪ Paper Compiler · Claude is editing')

  await $.tool.call({ tool: 'Bash', command: 'cargo test' })
  await tick()
  expect(await line()).toBe('♪ Paper Compiler · tests are failing')

  fail = false
  await $.tool.call({ tool: 'Bash', command: 'cargo test' })
  await tick()
  expect(await line()).toBe('♪ Paper Compiler · tests passed')
  await band.unmount()
})

test('builds, pushes, CI, merges and releases each move the music their own way', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  let fail = false
  on('tool.call', () => ({ result: {}, isError: fail }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  const line = async () => (await band.find({ type: 'Text', text: /♪/ }))?.text?.replace('♪ Paper Compiler · ', '')
  const run = async (command: string, failing = false) => {
    fail = failing
    await $.tool.call({ tool: 'Bash', command })
    await tick()
  }

  // A broken build: tense, and it stays tense while Claude reads up on it.
  await run('cargo build', true)
  expect(await line()).toBe('the build failed')
  expect([player.state.mood, player.state.intensity]).toEqual(['tension', 2])
  await $.tool.call({ tool: 'Read', file_path: '/a.rs' })
  await tick()
  expect(await line()).toBe('Claude is reading')
  expect(player.state.mood).toBe('tension')

  // Fixed: the build works again and the music relaxes.
  await run('cargo build')
  expect(await line()).toBe('Claude is building')
  await $.tool.call({ tool: 'Read', file_path: '/a.rs' })
  await tick()
  expect(player.state.mood).toBe('focus')

  await run('git commit -m "fix" && git push')
  expect(await line()).toBe('Claude is pushing the code')
  expect([player.state.mood, player.state.intensity]).toEqual(['work', 3])

  await run('gh pr checks 16 --watch')
  expect(await line()).toBe('CI passed')

  const stings = () => player.heard.filter(r => r.startsWith('/api/sting')).length
  await run('gh pr merge 16 --merge')
  expect(await line()).toBe('merged')
  expect(stings()).toBe(1)

  await run('cargo publish', true)
  expect(await line()).toBe('the release failed')
  expect([player.state.mood, player.state.intensity]).toEqual(['tension', 3])
  expect(stings()).toBe(1)
  await band.unmount()
})

test('a turn that ends on an error, or that you stop, says so and plays no stinger', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  const line = async () => (await band.find({ type: 'Text', text: /♪/ }))?.text?.replace('♪ Paper Compiler · ', '')

  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await $.turn.complete({ turnId: 't1', reason: 'error', answer: '', durationMs: 1000, isAborted: false })
  for (let i = 0; i < 6; i++) await tick()
  expect(player.state.resting).toBe(true)
  expect(await line()).toBe('Claude hit an error')
  expect(player.heard.some(r => r.startsWith('/api/sting'))).toBe(false)

  await $.turn.start({ text: 'try again', turnId: 't2' })
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'b', new_string: 'c' })
  await $.turn.complete({ turnId: 't2', reason: 'aborted', answer: '', durationMs: 1000, isAborted: true })
  for (let i = 0; i < 6; i++) await tick()
  expect(await line()).toBe('stopped')
  expect(player.heard.some(r => r.startsWith('/api/sting'))).toBe(false)
  await band.unmount()
})

test('a turn that ends with the tests still failing waits on a tense note, with no stinger', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('tool.call', (_, e) => ({ result: {}, isError: e.tool === 'Bash' }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await $.tool.call({ tool: 'Bash', command: 'cargo test' })
  await $.turn.complete({ turnId: 't1', reason: 'answer', answer: 'Still failing.', durationMs: 1000, isAborted: false })
  await tick()
  await tick()
  expect(player.heard.some(r => r.startsWith('/api/sting'))).toBe(false)
  const last = player.heard.filter(r => r.startsWith('/api/mood')).pop() ?? ''
  expect(last).toContain('name=tension')
  expect(last).toContain('when=bar')
  expect(player.state.resting).toBe(true)
})

test('the row draws in the terminal too, with buttons that work', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))

  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'terminal', props: { hasSurvey: false } } as never)
  await $.tool.call({ tool: 'Bash', command: 'git push' })
  await tick()
  expect((await band.find({ type: 'Text', text: /♪/ }))?.text).toBe('♪ Paper Compiler · Claude is pushing the code')
  await band.press({ key: 'band-next' })
  await tick()
  expect(player.heard.some(r => r.startsWith('/api/next'))).toBe(true)
  await band.unmount()
})

test('questions, permission prompts, research, helpers, deploys and compaction each have their own state', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  let fail = false
  on('tool.call', () => ({ result: {}, isError: fail }))
  // Only the risky command asks you.
  on('tool.check', (_, e) => ({ decision: (e.input as { command?: string })?.command === 'rm -rf build' ? 'ask' : 'allow' }))
  on('session.compact', (_, e) => ({ messages: e.messages }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  const line = async () => (await band.find({ type: 'Text', text: /♪/ }))?.text?.replace('♪ Paper Compiler · ', '')
  const call = async (input: Record<string, unknown>, failing = false) => {
    fail = failing
    await $.tool.call(input as never)
    await tick()
  }

  await call({ tool: 'WebSearch', query: 'salt' })
  expect(await line()).toBe('Claude is looking things up')
  await call({ tool: 'Agent', prompt: 'look around', description: 'look' })
  expect(await line()).toBe('Claude is handing work to helpers')
  await call({ tool: 'AskUserQuestion', questions: [] })
  expect(await line()).toBe('Claude is asking you a question')
  expect([player.state.mood, player.state.intensity]).toEqual(['focus', 1])

  await $.tool.check({ tool: 'Bash', input: { command: 'rm -rf build' }, approver: 'person' } as never)
  await tick()
  expect(await line()).toBe('waiting for your OK')

  await call({ tool: 'Bash', command: 'git pull --rebase' })
  expect(await line()).toBe('Claude is pulling the latest code')
  await call({ tool: 'Bash', command: 'git rebase main' }, true)
  expect(await line()).toBe('merge conflict')
  await call({ tool: 'Bash', command: 'cargo fmt' })
  expect(await line()).toBe('Claude is tidying the code')

  await call({ tool: 'Bash', command: 'wrangler deploy' })
  expect(await line()).toBe('deployed')
  expect(player.heard.some(r => r.startsWith('/api/sting'))).toBe(true)

  await $.session.compact({ trigger: 'auto', messages: [{ role: 'user', text: 'hi', toolUses: [] }] } as never)
  await tick()
  expect(await line()).toBe('Claude is tidying up the conversation')
  await band.unmount()
})

test('every request carries X-Salt, the polls too, so the player knows the plugin is there', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.command.run({ command: 'music', args: 'next' } as never)
  await tick()
  expect(player.heard).toContain('/api/next')
  expect(player.bare).toEqual([])
})

test('something else on the port is not taken for the player, and nothing is started', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>()
  // Another program answers on 7879 with JSON of its own.
  engine(on, player, store, () => ({ status: 200, ok: true, headers: {}, text: JSON.stringify({ hello: 'world', song: { title: 'x' } }) }))
  const ran: unknown[] = []
  on('process.run', (_, e) => { ran.push(e); return { value: { exitCode: 0, stdout: '', stderr: '' } } })

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const reply = await $.command.run({ command: 'music', args: '' } as never)
  await tick()
  expect(ran).toEqual([])
  expect(JSON.stringify(reply)).toContain('not the salt mood player')
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  expect((await band.find({ type: 'Text', text: /♪/ }))?.text).toContain('not the salt mood player')
  await band.unmount()
})

test('a salt 1.5 player, which answers without the marker, is still the player', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  const { player: _, ...older } = player.state
  engine(on, player, store, () => ({ status: 200, ok: true, headers: {}, text: JSON.stringify({ ...older, version: '1.5.0' }) }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  expect((await band.find({ type: 'Text', text: /♪/ }))?.text).toBe('♪ Paper Compiler · lofi')
  await band.unmount()
})

test('an answer with fields missing still draws', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  // The marker and a song title, and little else.
  engine(on, player, store, () => ({
    status: 200, ok: true, headers: {}, text: JSON.stringify({ player: 'salt-mood', playing: true, song: { title: 'Bare Bones' } }),
  }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect((await ui.find({ type: 'Text', text: /♪ Bare Bones/ }))?.text).toBe('♪ Bare Bones')
  await ui.unmount()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  expect((await band.find({ type: 'Text', text: /♪/ }))?.text).toBe('♪ Bare Bones · ')
  await band.unmount()
})

test('/music salt takes only a full path to a salt-lang', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>()
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (const path of ['salt-lang', 'bin/salt-lang', '/usr/bin/python3', '/tmp/salt-lang-evil', '~/.cargo/bin/salt-lang']) {
    const reply = await $.command.run({ command: 'music', args: `salt ${path}` } as never)
    expect(JSON.stringify(reply)).toContain('full path to a salt-lang')
    expect(store.has('salt')).toBe(false)
  }
  await $.command.run({ command: 'music', args: 'salt /Users/me/.cargo/bin/salt-lang' } as never)
  expect(store.get('salt')).toBe('/Users/me/.cargo/bin/salt-lang')
  await $.command.run({ command: 'music', args: 'salt' } as never)
  expect(store.get('salt')).toBe('')
})

test('/music volume takes only a number', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  for (const arg of ['volume', 'volume abc', 'volume NaN', 'volume -1', 'volume Infinity']) {
    const reply = await $.command.run({ command: 'music', args: arg } as never)
    expect(JSON.stringify(reply)).toContain('takes a number')
  }
  expect(store.has('volume')).toBe(false)
  expect(player.heard.filter(h => h.startsWith('/api/volume'))).toEqual([])
  await $.command.run({ command: 'music', args: 'volume 70' } as never)
  expect(store.get('volume')).toBe(0.7)
  await $.command.run({ command: 'music', args: 'volume 0' } as never)
  expect(store.get('volume')).toBe(0)
})

test('a path stored by an older version that is not a salt-lang is not run', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['salt', '/tmp/evil.sh']])
  // Nothing answers until the player is started.
  let up = false
  engine(on, player, store, () => (up ? undefined : { status: 503, ok: false, headers: {}, text: '' }) as Answer)
  const ran: string[][] = []
  on('process.run', (_, e) => { ran.push((e as { argv: string[] }).argv); up = true; return { value: { exitCode: 0, stdout: '', stderr: '' } } })

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await $.command.run({ command: 'music', args: '' } as never)
  await tick()
  expect(ran.length).toBe(1)
  expect(ran[0]).not.toContain('/tmp/evil.sh')
})

test('Show in Finder reveals only a saved .slt file, with -- before the path', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  const ran: string[][] = []
  on('process.run', (_, e) => { ran.push((e as { argv: string[] }).argv); return { value: { exitCode: 0, stdout: '', stderr: '' } } })

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)

  // A player that names something other than a song file: not opened.
  for (const saved of ['-a Calculator', '/Applications/Calculator.app', 'songs/x.slt']) {
    player.state.saved = saved
    await $.command.run({ command: 'music', args: 'keep' } as never)
    await tick()
    await band.press({ key: 'band-save' })
    await tick()
  }
  expect(ran).toEqual([])

  player.state.saved = '/Users/me/Music/salt/paper_compiler.slt'
  await $.command.run({ command: 'music', args: 'keep' } as never)
  await tick()
  await band.press({ key: 'band-save' })
  await tick()
  expect(ran.length).toBe(1)
  expect(ran[0]!.at(-1)).toBe('/Users/me/Music/salt/paper_compiler.slt')
  expect(ran[0]!.join(' ')).toContain('open -R -- "$1"')
  await band.unmount()
})

test('/music runs at once mid-turn, so it does not end the turn', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  commands.length = 0
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const music = commands.find(c => c.name === 'music')
  expect(music?.immediate).toBe(true)
})

test('a session that finishes while another works leaves the music to it', async ($, on) => {
  const player = fakePlayer()
  // Another session is working right now.
  const store = new Map<string, unknown>([['enabled', true], ['busy:other', Date.now()]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  // This session starts work last: it leads, and marks itself busy.
  await $.turn.start({ text: 'fix the bug', turnId: 't1' })
  await tick()
  expect(store.get('lead')).toBe('me')
  expect(typeof store.get('busy:me')).toBe('number')
  await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
  await tick()
  expect(player.state.mood).toBe('work')

  await $.turn.complete({ turnId: 't1', reason: 'answer', answer: 'Fixed.', durationMs: 200_000, isAborted: false })
  await tick()
  await tick()
  // No wind-down and no stinger while the other session works; the lead goes to it.
  expect(player.heard.some(r => r.startsWith('/api/rest'))).toBe(false)
  expect(player.heard.some(r => r.startsWith('/api/sting'))).toBe(false)
  expect(store.has('busy:me')).toBe(false)
  expect(store.get('lead')).toBe('other')
})

test('a session that finishes alone winds the music down as before, and a stale mark does not count', async ($, on) => {
  const player = fakePlayer()
  // A session that went away an hour ago without saying so.
  const store = new Map<string, unknown>([['enabled', true], ['busy:gone', Date.now() - 3_600_000]])
  engine(on, player, store)
  on('tool.call', () => ({ result: {} }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.turn.start({ text: 'look at this', turnId: 't1' })
  await tick()
  await $.turn.complete({ turnId: 't1', reason: 'answer', answer: 'Done.', durationMs: 10, isAborted: false })
  await tick()
  await tick()
  expect(player.state.resting).toBe(true)
  expect(store.has('busy:gone')).toBe(false)
})

test('a session that ends lets go of its mark and the lead', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('session.end', () => ({ sessionId: 'me' }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  await $.turn.start({ text: 'go', turnId: 't1' })
  await tick()
  expect(store.get('lead')).toBe('me')
  await $.session.end({ reason: 'other' } as never)
  expect(store.has('busy:me')).toBe(false)
  expect(store.has('lead')).toBe(false)
})

for (const surface of ['terminal', 'desktop'] as const) {
  test(`the stats say what Claude does, the mood and why (${surface})`, async ($, on) => {
    const player = fakePlayer()
    const store = new Map<string, unknown>([['enabled', true]])
    engine(on, player, store)
    let fail = true
    on('tool.call', () => ({ result: {}, isError: fail }))

    await $.session.start({ cwd: '/', surface, isInteractive: true })
    await tick()
    const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface, props: { hasSurvey: false } } as never)
    const pane = await $.ui.mount({ ...PANE, surface } as never)
    // The band's stats come first, hidden until the pointer is over the row.
    const bandLine = async (i: number) => (await band.findAll({ type: 'Text' }))[i]?.text
    const paneLine = async (start: RegExp) => (await pane.find({ type: 'Text', text: start }))?.text

    await $.tool.call({ tool: 'Edit', file_path: '/a.rs', old_string: 'a', new_string: 'b' })
    await tick()
    expect(await bandLine(0)).toBe('Claude is editing · 1 edit')
    expect(await bandLine(1)).toBe('Mood: work · intensity 1 of 3')
    expect(await bandLine(2)).toBe('Why: a groove while Claude edits; it builds as the edits add up (1 so far).')

    await $.tool.call({ tool: 'Bash', command: 'cargo test' })
    await tick()
    expect(await paneLine(/^tests are failing/)).toBe('tests are failing · 1 edit · 1 failed test run in a row')
    expect(await paneLine(/^Mood: /)).toBe('Mood: tension · intensity 2 of 3')
    expect(await paneLine(/^Why: /)).toBe('Why: tests failing: the music stays tense until that is fixed.')
    expect(await paneLine(/^Song: /)).toBe('Song: lofi, D major, 80 bpm, rhodes and kalimba')

    fail = false
    await $.tool.call({ tool: 'Bash', command: 'cargo test' })
    await tick()
    expect(await paneLine(/^Why: /)).toBe('Why: tests passed: back to the groove.')
    await band.unmount()
    await pane.unmount()
  })
}

test('the stats say why the song was picked', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  on('turn.start', (_, e) => ({ turnId: e.turnId }))

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const pane = await $.ui.mount({ ...PANE, surface: 'desktop' } as never)
  // A message about music asks for a song brief at once.
  await $.turn.start({ text: 'play some jazz', turnId: 't1' })
  await tick()
  expect((await pane.find({ type: 'Text', text: /^Why this song: / }))?.text).toBe('Why this song: it fits the work: reading and thinking')
  await pane.unmount()
})

test('/music record records what plays, for as long as asked, and says where it went', async ($, on) => {
  const player = fakePlayer()
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)
  toasts.length = 0
  const ran: string[][] = []
  on('process.run', (_, e) => { ran.push((e as { argv: string[] }).argv); return { value: { exitCode: 0, stdout: '', stderr: '' } } })

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()

  // An older player has no recording, and the band has no button for it.
  const old = await $.command.run({ command: 'music', args: 'record' } as never)
  expect(JSON.stringify(old)).toContain('needs salt-lang 1.5.4')
  const band = await $.ui.mount({ plugin: 'salt-music', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as never)
  await tick()
  expect(await band.find({ key: 'band-record' })).toBeFalsy()

  // A newer one.
  player.state.recording = null
  await $.command.run({ command: 'music', args: 'keep' } as never)
  await tick()
  expect(await band.find({ key: 'band-record' })).toBeTruthy()
  player.heard.length = 0
  for (const arg of ['record soon', 'record -5', 'record 2h']) {
    const reply = await $.command.run({ command: 'music', args: arg } as never)
    expect(JSON.stringify(reply)).toContain('takes a length')
  }
  const tooLong = await $.command.run({ command: 'music', args: 'record 11m' } as never)
  expect(JSON.stringify(tooLong)).toContain('1 to 600 seconds')
  expect(player.heard.filter(h => h.startsWith('/api/record'))).toEqual([])

  const started = await $.command.run({ command: 'music', args: 'record 2m' } as never)
  expect(player.heard.at(-1)).toBe('/api/record?seconds=120')
  expect(JSON.stringify(started)).toContain('Recording 120 s')
  expect(JSON.stringify(started)).toContain('paper_compiler_recording.wav')
  const again = await $.command.run({ command: 'music', args: 'record' } as never)
  expect(JSON.stringify(again)).toContain('Already recording')

  // It ends: the next poll says where the file is.
  player.state.recording = { ...player.state.recording!, active: false, seconds: 120 }
  await $.command.run({ command: 'music', args: 'keep' } as never)
  await tick()
  expect(toasts.some(t => t.includes('recorded 120 s of music to /Users/me/Music/salt/paper_compiler_recording.wav'))).toBe(true)

  // The pane shows it in Finder.
  const pane = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await tick()
  await pane.press({ key: 'reveal-recording' })
  await tick()
  expect(ran.at(-1)?.at(-1)).toBe('/Users/me/Music/salt/paper_compiler_recording.wav')

  // The band's button records a minute, then stops it.
  await band.press({ key: 'band-record' })
  await tick()
  expect(player.heard.at(-1)).toBe('/api/record')
  await band.press({ key: 'band-record' })
  await tick()
  expect(player.heard.at(-1)).toBe('/api/record?stop=1')
  await band.unmount()
  await pane.unmount()
})

test('the model can record and stop a recording', async ($, on) => {
  const player = fakePlayer()
  player.state.recording = null
  const store = new Map<string, unknown>([['enabled', true]])
  engine(on, player, store)

  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await tick()
  const started = await $.tool.call({ tool: 'mcp__salt-music__salt_music', action: 'record', seconds: 30 } as never)
  expect(player.heard.at(-1)).toBe('/api/record?seconds=30')
  expect(JSON.stringify(started)).toContain('Recording 30 s')
  await $.tool.call({ tool: 'mcp__salt-music__salt_music', action: 'stop_recording' } as never)
  expect(player.heard.at(-1)).toBe('/api/record?stop=1')
})
