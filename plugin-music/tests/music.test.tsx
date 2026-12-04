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
  const state = {
    playing: true, mood: 'focus', intensity: 1, volume: 0.7, reason: 'started', resting: false, keep: false, bar: 1,
    moods: ['focus', 'work', 'tension'],
    song: { number: 1, title: 'Paper Compiler', style: 'lofi', summary: 'D major, 80 bpm, rhodes and kalimba' },
    saved: null as string | null, next: null as string | null, style: 'lofi', version: '1.4.0',
  }
  const answer = (url: string, method: string, body?: unknown) => {
    const u = new URL(url)
    if (method === 'POST') heard.push(`${u.pathname}${u.search}`)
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
    return { status: 200, ok: true, headers: {}, text: JSON.stringify(state) }
  }
  return { heard, bodies, state, answer }
}

function engine(on: Parameters<Parameters<typeof test>[1]>[1], player: ReturnType<typeof fakePlayer>, store: Map<string, unknown>) {
  on('http.fetch', (_, e) => ({ value: player.answer(e.url, e.init?.method ?? 'GET', e.init?.body) }))
  on('store.get', (_, e) => ({ value: store.get(e.key) }))
  on('store.set', (_, e) => { store.set(e.key, e.value); return { value: { isSet: true, version: 1 } } })
  on('command.register', () => ({ value: { command: 'music' } }))
  on('tool.register', () => ({ value: { tool: 'mcp__salt-music__salt_music' } }))
  on('clock.every', () => ({ value: undefined }))
  on('clock.sleep', async () => { await new Promise(r => setTimeout(r, 20)); return { value: undefined } })
  on('ui.toast', () => ({ value: undefined }))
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
  on('tool.call', (_, e) => (e.tool === 'Bash' ? { result: {}, isError: true } : { result: {} }))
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
