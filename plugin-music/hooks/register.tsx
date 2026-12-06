import { atom, read, update } from 'claude-code'
import type { Hook, Register } from 'claude-code'

import type { Link, PlayerState, Recording, Stats } from '../types'

// Background music by salt that follows what Claude is doing.
//
// The music comes from `salt-lang mood`, salt's mood player: a small program on this machine
// that writes songs, plays them through salt's game music player and takes requests on
// http://127.0.0.1:7879. Each song has three moods (focus, work, tension) with `layer N` parts
// that come in as the intensity rises, and a `done` stinger. This mod starts the player when
// asked, moves the mood as Claude reads, edits and runs tests, winds it down when Claude
// stops, and now and then asks a small model for a song brief that fits the work.
//
// It is a fun extra, off until `/music`; "Turn off" in the pane switches it off again.

type Api = Parameters<Hook<'session.start'>>[0]

const PANE = 'salt-music'
const TITLE = 'salt music'
const BASE = 'http://127.0.0.1:7879'
const TOOL = 'mcp__salt-music__salt_music'
// The player quits when nobody has asked it anything for this long, so a closed session
// leaves no music playing; the poll below keeps it alive meanwhile.
const KEEPALIVE_SECONDS = 90
const POLL_MS = 3000
// A song brief from the model at most this often (a new song also comes every few minutes
// without one: the player varies the last brief).
const BRIEF_EVERY_MS = 5 * 60_000
// salt's genres (src/compose/genres.rs), family by family; a test checks the list is whole.
const GENRES = [
  // rock
  'classic rock', 'hard rock', 'garage rock', 'punk', 'post-punk', 'indie rock', 'alternative rock',
  'grunge', 'shoegaze', 'psychedelic rock', 'progressive rock',
  // metal
  'heavy metal', 'power metal', 'thrash metal', 'death metal', 'black metal', 'doom metal', 'nu metal',
  'metalcore',
  // pop
  'pop', 'bubblegum pop', 'j-pop', 'k-pop', 'electropop', 'synth-pop', 'dream pop', 'hyperpop',
  // hiphop
  'lo-fi hip-hop', 'boom bap', 'g-funk', 'trap', 'drill', 'grime', 'r&b', 'neo-soul',
  // electronic
  'house', 'deep house', 'uk garage', 'techno', 'trance', 'hardstyle', 'drum and bass', 'dubstep',
  'breakbeat', 'electro', 'synthwave', 'chiptune', 'idm', 'downtempo', 'ambient',
  // jazz
  'cool jazz', 'swing', 'bebop', 'free jazz', 'fusion', 'smooth jazz', 'blues', 'delta blues',
  // soul
  'soul', 'motown', 'doo-wop', 'gospel', 'funk', 'disco',
  // country
  'country', 'outlaw country', 'bluegrass', 'americana', 'folk', 'indie folk', 'singer-songwriter',
  'celtic',
  // classical
  'baroque', 'classical', 'romantic', 'opera', 'film score', 'minimalism', 'contemporary classical',
  // latin
  'salsa', 'bossa nova', 'samba', 'tango', 'bachata', 'merengue', 'cumbia', 'reggaeton',
  // caribbean
  'reggae', 'dub', 'ska', 'dancehall', 'afrobeats', 'highlife', 'amapiano',
  // world
  'flamenco', 'fado', 'filmi', 'qawwali',
]
// How long after Claude stops before the music winds down: a slash command or a queued message
// ends a turn too, and work that carries on within this time keeps the music going.
const SETTLE_MS = 4000
// How long the tense moment after an API error lasts before the music winds down.
const ERROR_MS = 8000
// Several sessions share the one player. Each marks itself busy in the shared store while its
// turn runs (`busy:<session id>`), and the one that started work last leads (`lead`): only the
// leader moves the music, and a session that finishes winds it down only when no other works.
// A mark not renewed for this long is from a session that went away without saying so.
const BUSY = 'busy:'
const STALE_MS = 10 * 60_000
const RENEW_MS = 60_000

const player = atom({ plugin: 'salt-music', key: 'player' } as const, null as PlayerState | null, { shape: 'player-3' })
const link = atom({ plugin: 'salt-music', key: 'link' } as const, { status: 'off', message: '' } as Link, { shape: 'link-1' })
const doing = atom({ plugin: 'salt-music', key: 'doing' } as const, '', { shape: 'doing-1' })
const stats = atom({ plugin: 'salt-music', key: 'stats' } as const, {
  edits: 0, failures: 0, trouble: '', picked: '', leading: true, others: 0,
} as Stats, { shape: 'stats-1' })

// What this session last asked for, so a burst of tool calls sends one request.
let sent = { mood: '', intensity: -1 }
// This turn: edits, files touched, test runs failed in a row.
let edits = 0
let failures = 0
// What is wrong right now (tests failing, a broken build, a merge conflict, red CI): the music
// stays tense through reading and editing until it is fixed.
let trouble = ''
// Ordinary commands that failed in a row: one is often harmless (a grep that found nothing).
let errorsInRow = 0
let files: string[] = []
let commands: string[] = []
let prompt = ''
// Briefs: when the last was asked for, one in flight, songs heard and skipped.
let lastBrief = 0
// Bumped by every sign of work, so a wind-down that waited sees work carried on.
let epoch = 0
let briefing = false
const heard: string[] = []
const skipped: string[] = []
// This session, whether its turn is running, when it last renewed its busy mark, and whether it
// leads the music (see BUSY).
let me = ''
let busy = false
let renewed = 0
let leading = true
/** This session started the recording being made: it says when it is done. */
let recordingHere = false
/** The longest recording, in seconds: the player's limit. */
const MAX_RECORD = 600

const READING = new Set(['Read', 'Grep', 'Glob', 'LS', 'ToolSearch', 'NotebookRead'])
const RESEARCHING = new Set(['WebFetch', 'WebSearch'])
const EDITING = new Set(['Edit', 'Write', 'MultiEdit', 'NotebookEdit'])
const PLANNING = new Set(['TodoWrite', 'EnterPlanMode', 'ExitPlanMode'])
const DELEGATING = new Set(['Agent', 'Task'])
const ASKING = new Set(['AskUserQuestion'])
// What a command is doing, first match wins (`git commit && git push` is a push).
type Kind = 'deploy' | 'merge' | 'rebase' | 'release' | 'ci' | 'pr' | 'push' | 'commit' | 'pull' | 'test' | 'format' | 'build' | 'install' | 'other'
const KINDS: [Kind, RegExp][] = [
  ['deploy', /\b(kubectl\s+(apply|rollout)|terraform\s+apply|wrangler\s+(deploy|publish)|vercel(\s+deploy|\s+--prod)|netlify\s+deploy|fly\s+deploy|flyctl\s+deploy|firebase\s+deploy|helm\s+(install|upgrade)|serverless\s+deploy|sam\s+deploy|cdk\s+deploy)\b/],
  ['merge', /\b(git\s+merge|gh\s+pr\s+merge)\b/],
  ['rebase', /\bgit\s+(rebase|cherry-pick)\b/],
  ['release', /\b(cargo\s+publish|(npm|pnpm|yarn)\s+publish|gh\s+release\s+create|twine\s+upload|gem\s+push|git\s+push\s+\S+\s+v\d|git\s+push\s+--tags)\b/],
  ['ci', /\bgh\s+(run\s+(watch|view|list)|pr\s+checks)\b/],
  ['pr', /\bgh\s+pr\s+create\b/],
  ['push', /\bgit\s+push\b/],
  ['commit', /\bgit\s+commit\b/],
  ['pull', /\b(git\s+(pull|fetch|clone)|gh\s+repo\s+clone)\b/],
  ['test', /\b(test|tests|pytest|jest|vitest|mocha|rspec|cargo\s+(test|clippy|nextest)|go\s+(test|vet)|(npm|pnpm|yarn)\s+(run\s+)?(test|lint|check)|bun\s+test|eslint|ruff|mypy|swift\s+test|ctest)\b/],
  ['format', /\b(prettier|cargo\s+fmt|rustfmt|gofmt|black|isort|biome\s+format|swiftformat|clang-format|ruff\s+format)\b/],
  ['build', /\b(cargo\s+(build|check|run)|go\s+build|(npm|pnpm|yarn)\s+(run\s+)?build|make|tsc|swift\s+build|xcodebuild|gradle|mvn)\b/],
  ['install', /\b((npm|pnpm|yarn|bun)\s+(install|i|add)|pip3?\s+install|uv\s+(add|sync|pip)|cargo\s+(install|add|fetch)|brew\s+install|go\s+(get|mod\s+download)|bundle\s+install)\b/],
]
function kindOf(command: string): Kind {
  return KINDS.find(([, re]) => re.test(command))?.[0] ?? 'other'
}

/**
 * How each kind of work moves the music: the mood and intensity (1 to 3) while it runs, and
 * after it, when it worked and when it failed. `sting` plays the done stinger. A failure sets
 * `trouble`, which keeps the music tense until the same kind of work succeeds.
 */
type Move = { mood: string; level: number; say: string; sting?: boolean }
const WORK: Record<Kind, { run: Move; ok?: Move; fail?: Move }> = {
  test: {
    run: { mood: 'tension', level: 1, say: 'running tests' },
    ok: { mood: 'work', level: 2, say: 'tests passed' },
    fail: { mood: 'tension', level: 2, say: 'tests failing' },
  },
  build: {
    run: { mood: 'work', level: 3, say: 'building' },
    fail: { mood: 'tension', level: 2, say: 'the build failed' },
  },
  install: { run: { mood: 'work', level: 1, say: 'installing packages' } },
  commit: { run: { mood: 'work', level: 2, say: 'committing' } },
  push: {
    run: { mood: 'work', level: 3, say: 'pushing the code' },
    fail: { mood: 'tension', level: 1, say: 'the push failed' },
  },
  pr: {
    run: { mood: 'work', level: 3, say: 'opening a pull request' },
    ok: { mood: 'work', level: 2, say: 'pull request opened' },
  },
  ci: {
    run: { mood: 'tension', level: 1, say: 'waiting for CI' },
    ok: { mood: 'work', level: 2, say: 'CI passed' },
    fail: { mood: 'tension', level: 3, say: 'CI is failing' },
  },
  merge: {
    run: { mood: 'work', level: 3, say: 'merging the code' },
    ok: { mood: 'work', level: 3, say: 'merged', sting: true },
    fail: { mood: 'tension', level: 3, say: 'merge conflict' },
  },
  release: {
    run: { mood: 'tension', level: 2, say: 'releasing' },
    ok: { mood: 'work', level: 3, say: 'released', sting: true },
    fail: { mood: 'tension', level: 3, say: 'the release failed' },
  },
  rebase: {
    run: { mood: 'work', level: 2, say: 'rebasing' },
    fail: { mood: 'tension', level: 3, say: 'merge conflict' },
  },
  pull: { run: { mood: 'work', level: 1, say: 'pulling the latest code' } },
  format: { run: { mood: 'work', level: 1, say: 'tidying the code' } },
  deploy: {
    run: { mood: 'tension', level: 2, say: 'deploying' },
    ok: { mood: 'work', level: 3, say: 'deployed', sting: true },
    fail: { mood: 'tension', level: 3, say: 'the deploy failed' },
  },
  other: { run: { mood: 'work', level: 2, say: 'running commands' } },
}
// A message about the music itself: ask for a brief right away, it may name a style.
const ABOUT_MUSIC = /\b(music|song|songs|tune|tunes|playlist|genre|lo-?fi|jazz|ambient|chiptune|orchestral|synthwave|rock|metal|pop|hip-?hop|house|techno|classical|folk|country|blues|funk|reggae)\b/i

// What salt's mood player puts in every answer, so the mod knows it reached that and not
// another program on the port.
const MARKER = 'salt-mood'
const FOREIGN = 'Something else answers on 127.0.0.1:7879, not the salt mood player. Stop it and try /music again.'
// The last answer came from something that is not the salt mood player.
let foreign = false

/**
 * The player's answer as a PlayerState, or undefined when it is not one: anything without the
 * marker is not the salt mood player. Missing or odd fields get plain defaults, so nothing that
 * draws the state can trip over them.
 */
function asState(text: string): PlayerState | undefined {
  let v: unknown
  try {
    v = JSON.parse(text)
  } catch {
    return undefined
  }
  if (!v || typeof v !== 'object' || Array.isArray(v)) return undefined
  const o = v as Record<string, unknown>
  const song = o.song as Record<string, unknown> | null | undefined
  // salt 1.4 and 1.5 answer without the marker: known by their version and moods.
  const older = o.player === undefined && typeof o.version === 'string' && /^1\.[45]\.\d+$/.test(o.version) && Array.isArray(o.moods)
  if ((o.player !== MARKER && !older) || !song || typeof song !== 'object' || typeof song.title !== 'string') return undefined
  const str = (x: unknown, d = '') => (typeof x === 'string' ? x : d)
  const num = (x: unknown, d: number) => (typeof x === 'number' && Number.isFinite(x) ? x : d)
  const bool = (x: unknown) => x === true
  return {
    playing: bool(o.playing),
    mood: str(o.mood, 'focus'),
    intensity: num(o.intensity, 1),
    volume: num(o.volume, 0.7),
    reason: str(o.reason),
    resting: bool(o.resting),
    keep: bool(o.keep),
    bar: num(o.bar, 0),
    moods: Array.isArray(o.moods) ? o.moods.filter((m): m is string => typeof m === 'string') : [],
    song: { number: num(song.number, 0), title: song.title.slice(0, 200), style: str(song.style).slice(0, 200), summary: str(song.summary).slice(0, 400) },
    saved: typeof o.saved === 'string' ? o.saved : null,
    next: typeof o.next === 'string' ? o.next : null,
    style: str(o.style),
    recording: asRecording(o.recording),
    canRecord: 'recording' in o,
    version: str(o.version, '?').slice(0, 40),
  }
}

function asRecording(v: unknown): Recording | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null
  const r = v as Record<string, unknown>
  if (typeof r.path !== 'string') return null
  const num = (x: unknown) => (typeof x === 'number' && Number.isFinite(x) ? x : 0)
  return {
    path: r.path.slice(0, 1000),
    active: r.active === true,
    seconds: num(r.seconds),
    length: num(r.length),
    error: typeof r.error === 'string' ? r.error.slice(0, 200) : null,
  }
}

/** A salt-lang to start the player with: a full path to a program called salt-lang. */
function saltPath(path: string): boolean {
  const absolute = path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path)
  const name = path.split(/[\\/]/).pop() ?? ''
  return absolute && (name === 'salt-lang' || name === 'salt-lang.exe') && !/[\0\n\r]/.test(path)
}

/** A file the pane may show in Finder: a full path to a saved .slt song or a .wav recording. */
function revealable(path: string): boolean {
  return path.startsWith('/') && (path.endsWith('.slt') || path.endsWith('.wav')) && !/[\0\n\r]/.test(path)
}

async function call(
  $: Api,
  path: string,
  query: Record<string, string | number> = {},
  body?: unknown,
): Promise<PlayerState | undefined> {
  const q = Object.entries(query)
    .map(([k, v]) => `${k}=${encodeURIComponent(String(v))}`)
    .join('&')
  const url = `${BASE}${path}${q ? `?${q}` : ''}`
  try {
    // X-Salt on every request, the polls too: only those keep the player alive.
    const res = path === '/api/state'
      ? await $.http.fetch(url, { headers: { 'X-Salt': '1' }, timeoutMs: 1500 })
      : await $.http.fetch(url, {
          method: 'POST',
          headers: body === undefined ? { 'X-Salt': '1' } : { 'X-Salt': '1', 'Content-Type': 'application/json' },
          ...(body === undefined ? {} : { body: JSON.stringify(body) }),
          timeoutMs: 1500,
        })
    if (!res.ok) {
      await update($, link, l => ({ ...l, message: String(res.text ?? '').slice(0, 200) }))
      return undefined
    }
    const state = asState(res.text)
    foreign = !state
    if (!state) {
      await update($, link, l => ({ ...l, message: FOREIGN }))
      return undefined
    }
    const before = await read($, player)
    // A recording this session started has finished: say where it is.
    if (recordingHere && before?.recording?.active && state.recording && !state.recording.active && state.recording.path === before.recording.path) {
      recordingHere = false
      $.ui.toast(recordingDone(state.recording), { timeoutMs: 10_000 })
    }
    if (state.song && before?.song?.title !== state.song.title) {
      heard.push(`${state.song.title} (${state.song.style}, ${state.song.summary})`)
      if (heard.length > 6) heard.shift()
    }
    await update($, player, () => state)
    await update($, link, () => ({ status: 'on', message: '' }))
    return state
  } catch {
    return undefined
  }
}

const enabled = ($: Api): Promise<boolean> => $.store.get('enabled').then(v => v === true).catch(() => false)

/** Reaches the player, starting it when it is not running. */
async function connect($: Api): Promise<boolean> {
  foreign = false
  if (await call($, '/api/state')) return true
  // Another program has the port: starting the player would only fail to listen.
  if (foreign) {
    await update($, link, () => ({ status: 'error', message: FOREIGN }))
    return false
  }
  const current = await read($, link)
  if (current.status === 'starting') return false
  await update($, link, () => ({ status: 'starting', message: 'Starting the salt mood player...' }))
  // Only a full path to a salt-lang (an older version of this mod stored any path).
  const stored = await $.store.get('salt')
  const own = typeof stored === 'string' && saltPath(stored) ? stored : undefined
  const style = ((await $.store.get('style')) as string | undefined) ?? ''
  const volume = Number((await $.store.get('volume')) ?? 0.7)
  // Find a salt-lang that has the mood player and start it on its own, so it outlives a reload
  // of this mod; it quits by itself once no session has asked it anything for a while.
  // $1 is the style (may be empty), the rest are salt-lang candidates.
  const script = [
    'style="$1"; shift',
    'for b in "$@" "$HOME/.cargo/bin/salt-lang" /opt/homebrew/bin/salt-lang /usr/local/bin/salt-lang; do',
    '  [ -n "$b" ] || continue',
    '  command -v "$b" >/dev/null 2>&1 || continue',
    '  "$b" mood --help >/dev/null 2>&1 || continue',
    `  if [ -n "$style" ]; then set -- --style "$style"; else set --; fi`,
    `  nohup "$b" mood --keepalive ${KEEPALIVE_SECONDS} --volume ${volume} "$@" >/dev/null 2>&1 &`,
    '  echo "$b"; exit 0',
    'done',
    'exit 3',
  ].join('\n')
  const argv = ['/bin/sh', '-c', script, 'sh', style, ...(own ? [own] : []), 'salt-lang']
  let started
  try {
    started = await $.process.run(argv, { timeoutMs: 10_000 })
  } catch (error) {
    await update($, link, () => ({ status: 'error', message: `Could not run a shell: ${String(error)}` }))
    return false
  }
  if (started.exitCode !== 0) {
    await update($, link, () => ({
      status: 'error',
      message:
        'No salt-lang with the mood player was found. Install salt 1.4 or later (cargo install salt-lang), ' +
        'or point this at a build: /music salt /path/to/salt-lang',
    }))
    return false
  }
  // The player renders every mood and layer before it answers: a few seconds.
  for (let i = 0; i < 60; i++) {
    await $.clock.sleep(1000)
    if (await call($, '/api/state')) return true
    if (foreign) break
  }
  if (foreign) {
    await update($, link, () => ({ status: 'error', message: FOREIGN }))
    return false
  }
  await update($, link, () => ({ status: 'error', message: 'The mood player started but does not answer on port 7879.' }))
  return false
}

/** Moves the music as Claude works; quiet when the feature is off or the music paused. */
async function steer($: Api, mood: string, intensity: number, reason: string, when = 'end') {
  await update($, doing, () => reason)
  // Another session is working and leads: this one's moves would fight it.
  if (!leading) return
  const s = await read($, player)
  if (!s || !s.playing || (await read($, link)).status !== 'on') return
  const level = Math.max(0, Math.min(3, intensity))
  if (sent.mood === mood && sent.intensity === level) return
  sent = { mood, intensity: level }
  await call($, '/api/mood', { name: mood, intensity: level, reason, play: 0, when })
}

function move($: Api, m: Move, when = 'end') {
  return steer($, m.mood, m.level, m.say, when)
}

/** Asks a small model for a song that fits the work and the listener's taste, and sends it to the player. */
async function brief($: Api, force: boolean, finished = ''): Promise<boolean> {
  const s = await read($, player)
  if (briefing || !s || !s.playing || (await read($, link)).status !== 'on') return false
  if (s.keep && !force) return false
  if (!force && Date.now() - lastBrief < BRIEF_EVERY_MS) return false
  briefing = true
  lastBrief = Date.now()
  try {
    const taste = ((await $.store.get('style')) as string | undefined) ?? ''
    const work = [
      edits ? `editing ${edits} times` : '',
      files.length ? `files: ${files.slice(-5).join(', ')}` : '',
      commands.length ? `commands: ${commands.slice(-3).join('; ')}` : '',
      trouble ? `trouble: ${trouble}` : '',
    ].filter(Boolean).join('; ')
    const ask = [
      finished
        ? 'Claude just finished a piece of work. Pick the song for the moment after: it should feel done and resolved, ' +
          'brighter and more relaxed than the work, with a title that nods to what was finished.'
        : 'Pick the next background song for someone working with Claude Code.',
      finished ? `What Claude finished, in its own words: ${JSON.stringify(finished.slice(0, 400))}.` : '',
      `Their music taste: ${taste ? JSON.stringify(taste) : 'not given'}.`,
      `Their latest message to Claude: ${JSON.stringify(prompt.slice(0, 300))}.`,
      `What Claude is doing: ${work || 'reading and thinking'}.`,
      heard.length ? `Songs just played: ${heard.join('; ')}.` : '',
      skipped.length ? `Songs they skipped (avoid that kind): ${skipped.join('; ')}.` : '',
      `Style: one of these genres, or a mix of them for the song's parts ("bossa nova verses with a classic rock chorus",`,
      `"cool jazz with a heavy metal bridge"): ${GENRES.join(', ')}.`,
      'Keep to their taste when given; if their message asks for a kind of music, follow it and put their words in "taste".',
      'Otherwise fit the work: calmer for reading and planning, more energy for busy editing, darker when tests fail or something broke,',
      'and not the same as the songs just played. Leave keys, pad, lead and bass out unless they ask for a sound:',
      'each genre has its own instruments.',
      'The title: two or three words that nod to the work. No names of real songs, artists or games.',
    ].filter(Boolean).join('\n')
    const r = await $.model.complete({
      model: 'haiku',
      prompt: ask,
      maxTokens: 200,
      timeoutMs: 20_000,
      schema: {
        type: 'object',
        properties: {
          title: { type: 'string' },
          style: { type: 'string', description: 'a genre from the list, or a mix of them by part' },
          energy: { type: 'number', description: '0 calm .. 1 busy' },
          brightness: { type: 'number', description: '0 dark .. 1 bright' },
          tempo: { type: 'integer', description: 'bpm, 60..140' },
          keys: {
            type: 'string',
            enum: ['rhodes', 'piano', 'harp', 'guitar', 'vibes', 'marimba', 'square', 'supersaw', 'synthpluck', 'dgtr', 'rockgtr', 'organ'],
            description: 'dgtr: distortion guitar; synth sounds: supersaw, synthpluck',
          },
          pad: { type: 'string', enum: ['warmpad', 'strings', 'choir', 'analogpad', 'glasspad', 'supersaw', 'organ'] },
          lead: {
            type: 'string',
            enum: ['kalimba', 'celesta', 'musicbox', 'glock', 'flute', 'clarinet', 'oboe', 'ocarina', 'vibes', 'square', 'glassbell', 'leadsaw', 'synthpluck', 'dgtr'],
          },
          bass: { type: 'string', enum: ['fbass', 'upright', 'synthbass', 'moogbass', 'subbass', 'pickbass', 'celli'] },
          taste: { type: 'string', description: 'the music taste their message states, else empty' },
          why: { type: 'string', description: 'a few words: why this song fits now' },
        },
        required: ['title', 'style', 'energy', 'brightness'],
        additionalProperties: false,
      },
    })
    if (!r.isAnswered) return false
    const b = JSON.parse(r.text) as Record<string, unknown>
    if (typeof b.taste === 'string' && b.taste.trim()) await $.store.set('style', b.taste.trim().slice(0, 80))
    delete b.taste
    const why = typeof b.why === 'string' ? b.why.trim().slice(0, 160) : ''
    delete b.why
    // A taste the listener named holds: variations stay in it instead of drifting to a neighbouring genre.
    if ((await $.store.get('style')) as string | undefined) b.hold = true
    const ok = (await call($, '/api/song', force ? { force: 1 } : {}, b)) !== undefined
    if (ok) {
      const because = finished ? 'Claude just finished: a song for the moment after' : taste ? `it fits your taste, ${taste}` : `it fits the work: ${work || 'reading and thinking'}`
      await setStats($, { picked: why ? `${why} (${because})` : because })
    }
    return ok
  } catch {
    // No brief this time: the player keeps varying the last one.
    return false
  } finally {
    briefing = false
  }
}

/** Turns the feature on (if it was off) and plays. */
async function play($: Api) {
  await $.store.set('enabled', true)
  if (await connect($)) {
    sent = { mood: '', intensity: -1 }
    await call($, '/api/play')
  }
}

async function pause($: Api) {
  await call($, '/api/stop')
}

/** Skips to a different kind of song; in the same style when the listener chose one. */
async function nextSong($: Api) {
  const s = await read($, player)
  if (s?.song) {
    skipped.push(`${s.song.title} (${s.song.style}, ${s.song.summary})`)
    if (skipped.length > 4) skipped.shift()
  }
  const taste = (await $.store.get('style')) as string | undefined
  await call($, '/api/next', taste ? { style: 'same' } : {})
  await setStats($, { picked: taste ? `you skipped the last one, so another in your taste, ${taste}` : 'you skipped the last one, so a different kind' })
}

/** Saves the playing song as a .slt file and says where, and what that is. */
async function save($: Api): Promise<string> {
  const s = await call($, '/api/save')
  const text = s?.saved
    ? `Saved "${s.song?.title ?? 'the song'}" as a salt song (a text file you can read, edit and play) at ${s.saved}. ` +
      `Play it again with: salt-lang mood "${s.saved}"`
    : (await read($, link)).message || 'Could not save the song.'
  $.ui.toast(text, { timeoutMs: 10_000 })
  return text
}

/** How long a recording is, from what the person typed: `90`, `90s`, `2m`, `2 min`. Undefined when it is not a length. */
function recordLength(words: string): number | undefined {
  const m = /^(\d+(?:\.\d+)?)\s*(s|sec|secs|seconds?|m|min|mins|minutes?)?$/i.exec(words.trim())
  if (!m) return undefined
  const n = Number(m[1]) * (m[2] && /^m/i.test(m[2]) ? 60 : 1)
  return Number.isFinite(n) ? n : undefined
}

function recordingDone(r: Recording): string {
  return r.error
    ? `salt music: the recording stopped: ${r.error}`
    : `salt music: recorded ${Math.round(r.seconds)} s of music to ${r.path}`
}

/**
 * Records what plays to a WAV file in the save folder, for `seconds` (60 unless said), or ends
 * the recording being made. Says what happened.
 */
async function record($: Api, seconds?: number, stop = false): Promise<string> {
  if (!stop && seconds !== undefined && !(seconds >= 1 && seconds <= MAX_RECORD)) {
    return `A recording is 1 to ${MAX_RECORD} seconds (${MAX_RECORD / 60} minutes) long.`
  }
  if ((await read($, link)).status !== 'on' && !(await connect($))) return (await read($, link)).message || 'The music is not playing.'
  const s = await call($, '/api/record', stop ? { stop: 1 } : seconds === undefined ? {} : { seconds })
  if (!s?.recording) {
    // A player from before salt 1.5.4 does not know the request.
    const old = (await read($, player))?.canRecord === false
    return old
      ? `Recording needs salt-lang 1.5.4 or later; the player is ${(await read($, player))?.version ?? 'older'}. Update it with: cargo install salt-lang`
      : (await read($, link)).message || 'Could not record.'
  }
  if (stop) {
    const text = s.recording.active ? 'Stopping the recording.' : recordingDone(s.recording)
    return text
  }
  recordingHere = true
  const text = `Recording ${Math.round(s.recording.length)} s of what plays to ${s.recording.path}. /music record stop ends it sooner.`
  $.ui.toast(text, { timeoutMs: 8_000 })
  return text
}

/** Shows a saved song or recording in Finder (or opens its folder elsewhere): only a full path to a .slt or .wav file. */
async function reveal($: Api, path: string) {
  if (!revealable(path)) {
    $.ui.toast(`salt music shows only a saved song or recording (a full path to a .slt or .wav file), not ${JSON.stringify(path.slice(0, 200))}.`, { timeoutMs: 10_000 })
    return
  }
  // xdg-open takes no `--`; the path starts with / so it cannot pass for an option.
  const argv = ['/bin/sh', '-c', 'if command -v open >/dev/null; then open -R -- "$1"; else xdg-open "$(dirname -- "$1")"; fi', 'sh', path]
  await $.process.run(argv, { timeoutMs: 5000 }).catch(() => undefined)
}

async function keep($: Api, on: boolean) {
  await call($, '/api/keep', { on: on ? 1 : 0 })
}

/** Sets the listener's taste ("lofi and chill", "jazz") and asks for a song in it now. */
async function setTaste($: Api, words: string) {
  await $.store.set('style', words.slice(0, 80))
  await play($)
  const s = await read($, player)
  if (s?.keep) await keep($, false)
  // Without a model answer the player still reads the genres in the words.
  if (!(await brief($, true))) {
    await call($, '/api/song', { force: 1 }, { style: words, hold: true })
    await setStats($, { picked: `it fits your taste, ${words.slice(0, 80)}` })
  }
}

/** Switches the feature off: the music stops, the band goes, the hooks go quiet. */
async function turnOff($: Api) {
  await $.store.set('enabled', false)
  await call($, '/api/quit')
  await update($, link, () => ({ status: 'off', message: '' }))
  await update($, player, () => null)
  await $.ui.close({ id: PANE }).catch(() => undefined)
}

async function volume($: Api, value: number) {
  const v = Math.max(0, Math.min(1.5, Math.round(value * 20) / 20))
  await $.store.set('volume', v)
  await call($, '/api/volume', { value: v })
}

/** Updates the stats the band and pane draw; drawing them is never worth failing a hook over. */
async function setStats($: Api, change: Partial<Stats>) {
  await update($, stats, st => ({ ...st, edits, failures, trouble, leading, ...change })).catch(() => undefined)
}

/** The other sessions whose busy marks are fresh: they are working now. */
async function othersBusy($: Api): Promise<string[]> {
  const now = Date.now()
  const keys = (await $.store.keys().catch(() => [] as string[])).filter(k => k.startsWith(BUSY) && k !== BUSY + me)
  const out: string[] = []
  for (const key of keys) {
    const at = Number(await $.store.get(key).catch(() => 0))
    if (now - at < STALE_MS) out.push(key.slice(BUSY.length))
    // A session that went away long ago without saying so: tidy its mark.
    else void $.store.delete(key).catch(() => undefined)
  }
  return out
}

/** Marks this session busy (its turn runs) or not, in the store the sessions share. */
async function markBusy($: Api, on: boolean) {
  busy = on
  renewed = Date.now()
  if (on) await $.store.set(BUSY + me, renewed).catch(() => undefined)
  else await $.store.delete(BUSY + me).catch(() => undefined)
}

/** Takes the lead: this session started work last, so the music follows it. */
async function lead($: Api) {
  if (!leading) sent = { mood: '', intensity: -1 }
  leading = true
  await $.store.set('lead', me).catch(() => undefined)
}

/**
 * Who leads now: this session when it leads or when the leader no longer works and this one
 * does (it takes over); another session while that one works.
 */
async function checkLead($: Api) {
  if (busy && Date.now() - renewed > RENEW_MS) await markBusy($, true)
  const others = await othersBusy($)
  const leader = await $.store.get('lead').catch(() => undefined)
  if (leader === me) leading = true
  else if (typeof leader === 'string' && others.includes(leader)) leading = false
  else if (busy) await lead($)
  else leading = true
  await setStats($, { others: others.length })
}

/** Why the music sounds as it does now, in one line. */
function why(s: PlayerState, what: string, st: Stats): string {
  if (!s.playing) return 'paused: Play or /music starts it again.'
  if (!st.leading) return 'another session is working, so the music follows it.'
  if (s.resting) return 'Claude is waiting for you, so the music winds down a layer at a time.'
  if (st.trouble) return `${st.trouble}: the music stays tense until that is fixed.`
  const said: Record<string, string> = {
    reading: 'calm while Claude reads, so it does not pull at your attention.',
    'looking things up': 'calm while Claude looks things up.',
    planning: 'calm while Claude plans.',
    'reading your message': 'calm while Claude reads your message.',
    'asking you a question': 'held back while you think about the question.',
    'waiting for your OK': 'held back while the decision is yours.',
    editing: `a groove while Claude edits; it builds as the edits add up (${st.edits} so far).`,
    'running tests': `tense while the tests run${st.failures ? `, tenser for each failed run (${st.failures} in a row)` : ''}.`,
    'tests passed': 'tests passed: back to the groove.',
    building: 'full energy while it builds.',
    releasing: 'tense while it releases.',
    deploying: 'tense while it deploys.',
    'waiting for CI': 'tense while CI runs.',
  }
  const mood: Record<string, string> = {
    focus: 'calm, for reading and thinking.',
    work: 'a groove for getting things done.',
    tension: 'tense: something is running or broken.',
  }
  return said[what] ?? mood[s.mood] ?? ''
}

/** The stats, a line each: what Claude does, the mood and intensity, why, and the song. */
function statLines(s: PlayerState, what: string, st: Stats): string[] {
  const level = Math.round(Math.max(0, Math.min(3, s.intensity)))
  return [
    `${what ? activity(what) : 'Claude is idle'}${st.edits ? ` · ${st.edits} edit${st.edits === 1 ? '' : 's'}` : ''}${st.failures ? ` · ${st.failures} failed test run${st.failures === 1 ? '' : 's'} in a row` : ''}`,
    `Mood: ${s.mood} · intensity ${level} of 3${s.resting ? ' · winding down' : ''}`,
    `Why: ${why(s, what, st)}`,
    `Song: ${s.song?.style ?? ''}, ${s.song?.summary ?? ''}`,
    st.picked ? `Why this song: ${st.picked}` : '',
    st.others ? `${st.others} other session${st.others === 1 ? '' : 's'} working; ${st.leading ? 'this one leads the music' : 'the music follows the one that started last'}` : '',
  ].filter(Boolean)
}

/** What Claude is up to, as the band and pane say it: "Claude is editing", but "tests passed". */
function activity(what: string): string {
  const said: Record<string, string> = {
    'tests passed': 'tests passed',
    'tests failing': 'tests are failing',
    'the build failed': 'the build failed',
    'the push failed': 'the push failed',
    'pull request opened': 'pull request opened',
    'CI passed': 'CI passed',
    'CI is failing': 'CI is failing',
    merged: 'merged',
    'merge conflict': 'merge conflict',
    released: 'released',
    deployed: 'deployed',
    'the deploy failed': 'the deploy failed',
    'waiting for your OK': 'waiting for your OK',
    'the release failed': 'the release failed',
    error: 'Claude hit an error',
    stopped: 'stopped',
    done: 'done',
    waiting: 'waiting for you',
    'waiting for you': 'waiting for you',
  }
  return said[what] ?? `Claude is ${what}`
}

function summary(s: PlayerState | null, l: Link): string {
  if (l.status === 'error') return `salt music: ${l.message}`
  if (!s) return 'salt music: off.'
  const r = s.recording
  return `salt music: ${s.playing ? `playing "${s.song?.title ?? ''}" (${s.song?.style ?? ''}, ${s.song?.summary ?? ''})` : 'paused'}` +
    `${s.keep ? ', keeping this song' : ''}${s.saved ? `, saved at ${s.saved}` : ''}` +
    `${r?.active ? `, recording (${Math.round(r.seconds)} of ${Math.round(r.length)} s) to ${r.path}` : ''}.`
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    me = (await $.session.id().catch(() => '')) || `s${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`
    await $.command.register({
      name: 'music',
      // Runs at once, mid-turn too: waiting for the turn to end would end it, and Claude would stop.
      immediate: true,
      description: 'Background music by salt that follows Claude: /music [lofi and chill | jazz | pause | next | save | record [2m | stop] | keep | off]',
    })
    await $.tool.register({
      name: 'salt_music',
      title: 'salt music',
      description:
        'Background music by salt that follows what Claude is doing. Use it when the person asks for music ' +
        '("start a jazz song while we work", "something chill", "skip this song", "save this song", "record the next two minutes", "stop the music"). ' +
        'action: play (style optional: their words, e.g. "lofi and chill"), pause, next (a different kind of song), ' +
        'save (writes the playing song as a .slt file), record (writes what plays to a .wav file, for `seconds`, 60 unless said), ' +
        'stop_recording, keep (hold this song), vary (new songs again), off (turn the feature off).',
      inputSchema: {
        type: 'object',
        properties: {
          action: { type: 'string', enum: ['play', 'pause', 'next', 'save', 'record', 'stop_recording', 'keep', 'vary', 'off'] },
          style: { type: 'string', description: 'the kind of music in their words, for play' },
          seconds: { type: 'number', minimum: 1, maximum: 600, description: 'how long to record, for record' },
        },
        required: ['action'],
      },
      searchHint: 'background music song play jazz lofi chill pause skip record',
      whenToUse: 'The person asks to play, change, skip, save, record or stop background music.',
    })
    // Keep the pane current and the player alive while this session runs.
    $.clock.every(POLL_MS, () => {
      void (async () => {
        if ((await read($, link)).status !== 'on') return
        await checkLead($).catch(() => undefined)
        if (!(await call($, '/api/state'))) {
          await update($, link, () => ({ status: 'off', message: 'The mood player stopped.' }))
          await update($, player, () => null)
        }
      })()
    })
    const wanted = await $.store.get('enabled')
    if (wanted === true) {
      $.ui.open({ id: PANE, title: TITLE }).catch(() => undefined)
      void connect($)
    }
    else if (wanted === undefined) {
      // Not set up here, but music already playing (another session, or `salt-lang mood` by hand).
      void call($, '/api/state')
    }
    return started
  })

  // Gone: this session no longer works or leads.
  on('session.end', async ($, e, next) => {
    if (me) {
      await $.store.delete(BUSY + me).catch(() => undefined)
      if ((await $.store.get('lead').catch(() => undefined)) === me) await $.store.delete('lead').catch(() => undefined)
    }
    return next(e)
  })

  on('command.run', { command: 'music' }, async ($, e) => {
    const words = e.args.trim()
    const [first, ...rest] = words.split(/\s+/)
    const word = (first ?? '').toLowerCase()
    const arg = rest.join(' ')
    switch (word) {
      case '':
      case 'open':
        await $.ui.open({ id: PANE, title: TITLE })
        if ((await read($, link)).status !== 'on' || !(await read($, player))?.playing) await play($)
        return { text: summary(await read($, player), await read($, link)) }
      case 'play':
      case 'on':
        if (arg) await setTaste($, arg)
        else await play($)
        break
      case 'pause':
      case 'stop':
        await pause($)
        break
      case 'next':
      case 'skip':
        await nextSong($)
        return { text: 'salt music: writing a different kind of song; it comes in at the next bar.' }
      case 'save':
        return { text: `salt music: ${await save($)}` }
      case 'record': {
        if (/^(stop|end|off)$/i.test(arg.trim())) return { text: `salt music: ${await record($, undefined, true)}` }
        const seconds = arg.trim() ? recordLength(arg) : undefined
        if (arg.trim() && seconds === undefined) {
          return { text: 'salt music: /music record takes a length (90, 90s, 2m) or stop; with nothing after it, it records a minute.' }
        }
        return { text: `salt music: ${await record($, seconds)}` }
      }
      case 'keep':
        await keep($, true)
        break
      case 'vary':
        await keep($, false)
        break
      case 'off':
        await turnOff($)
        return { text: 'salt music is off. /music turns it on again.' }
      case 'louder':
      case 'softer': {
        const s = await read($, player)
        await volume($, (s?.volume ?? 0.7) + (word === 'louder' ? 0.1 : -0.1))
        break
      }
      case 'volume': {
        // A number: 0 to 1.5, or a percent (70). Nothing, or a word, changes nothing.
        const value = Number(arg)
        if (!arg.trim() || !Number.isFinite(value) || value < 0) {
          return { text: 'salt music: /music volume takes a number from 0 to 1.5, or a percent like 70.' }
        }
        await volume($, value / (value > 2 ? 100 : 1))
        break
      }
      case 'salt':
        if (arg && !saltPath(arg)) {
          return {
            text: 'salt music: give the full path to a salt-lang program, like /Users/you/.cargo/bin/salt-lang ' +
              '(or /music salt with nothing after it for the salt-lang on the PATH).',
          }
        }
        await $.store.set('salt', arg)
        return { text: `salt music will start the player with ${arg || 'salt-lang from the PATH'}.` }
      default:
        // Anything else is the kind of music: "/music lofi and chill", "/music start a jazz song".
        await setTaste($, words)
        return { text: `salt music: "${words}" it is; the next song follows it.` }
    }
    return { text: summary(await read($, player), await read($, link)) }
  })

  // The model's own way in: "start a jazz song while we work".
  on('tool.call', { tool: TOOL }, async ($, e) => {
    const input = e as unknown as { action?: string; style?: string; seconds?: number }
    let message = ''
    try {
      switch (input.action) {
        case 'play':
          $.ui.open({ id: PANE, title: TITLE }).catch(() => undefined)
          if (input.style) await setTaste($, input.style)
          else await play($)
          break
        case 'pause':
          await pause($)
          break
        case 'next':
          await nextSong($)
          message = 'Writing a different kind of song; it comes in at the next bar.'
          break
        case 'save':
          message = await save($)
          break
        case 'record':
          message = await record($, typeof input.seconds === 'number' ? input.seconds : undefined)
          break
        case 'stop_recording':
          message = await record($, undefined, true)
          break
        case 'keep':
          await keep($, true)
          break
        case 'vary':
          await keep($, false)
          break
        case 'off':
          await turnOff($)
          message = 'salt music is off.'
          break
      }
    } catch (error) {
      message = `salt music could not do that: ${String(error)}`
    }
    const text = message || summary(await read($, player), await read($, link))
    return { result: text, content: [{ type: 'text', text }] }
  })

  // ---- following Claude ----

  on('turn.start', async ($, e, next) => {
    epoch++
    if (!e.agentId) {
      edits = 0
      failures = 0
      trouble = ''
      errorsInRow = 0
      files = []
      commands = []
      if (e.text) prompt = e.text
      if (await enabled($)) {
        void (async () => {
          await markBusy($, true)
          await lead($)
          await setStats($, {})
          await steer($, 'focus', 1, 'reading your message')
          await brief($, ABOUT_MUSIC.test(e.text))
        })()
      }
    }
    return next(e)
  })

  // A permission prompt: the music holds back while the decision is yours.
  on('tool.check', async ($, e, next) => {
    const verdict = await next(e)
    if (verdict.decision === 'ask' && e.approver === 'person' && e.tool !== TOOL && (await enabled($).catch(() => false))) {
      void move($, { mood: 'focus', level: 1, say: 'waiting for your OK' })
    }
    return verdict
  })

  on('session.compact', async ($, e, next) => {
    if (!e.agentId && e.trigger !== 'precompute' && (await enabled($).catch(() => false))) void move($, { mood: 'focus', level: 1, say: 'tidying up the conversation' })
    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    if (e.tool === TOOL || !(await enabled($).catch(() => false))) return next(e)
    epoch++
    // Work again after the turn ended (a queued message ends one too): busy again, and leading.
    if (!busy && !e.agentId) {
      await markBusy($, true)
      await lead($)
    }
    // Work again after a wind-down: move the music back.
    if ((await read($, player))?.resting) sent = { mood: '', intensity: -1 }
    const tense = (fallback: Move): Move => (trouble ? { mood: 'tension', level: 1, say: fallback.say } : fallback)
    let kind: Kind | null = null
    if (READING.has(e.tool)) void move($, tense({ mood: 'focus', level: 2, say: 'reading' }))
    else if (RESEARCHING.has(e.tool)) void move($, tense({ mood: 'focus', level: 2, say: 'looking things up' }))
    else if (PLANNING.has(e.tool)) void move($, { mood: 'focus', level: 2, say: 'planning' })
    else if (DELEGATING.has(e.tool)) void move($, tense({ mood: 'work', level: 2, say: 'handing work to helpers' }))
    // A question for you: the music holds back while you think.
    else if (ASKING.has(e.tool)) void move($, { mood: 'focus', level: 1, say: 'asking you a question' })
    else if (EDITING.has(e.tool)) {
      edits++
      void setStats($, {})
      const path = String((e as { file_path?: unknown }).file_path ?? '')
      const name = path.split('/').pop()
      if (name && !files.includes(name)) files.push(name)
      void move($, tense({ mood: 'work', level: 1 + Math.min(2, Math.floor(edits / 3)), say: 'editing' }))
    } else if (e.tool === 'Bash') {
      const command = e.command
      commands.push(command.split('\n')[0]!.slice(0, 60))
      if (commands.length > 5) commands.shift()
      kind = kindOf(command)
      const run = WORK[kind].run
      // Tests that keep failing get tenser each run.
      void move($, kind === 'test' ? { ...run, level: run.level + Math.min(2, failures) } : kind === 'other' ? tense(run) : run)
    }
    const ran = await next(e)
    if (kind && ran.deny === undefined) {
      const work = WORK[kind]
      if (ran.isError === true) {
        if (kind === 'test') failures++
        if (work.fail) {
          trouble = work.fail.say
          void move($, kind === 'test' ? { ...work.fail, level: Math.min(3, 1 + failures) } : work.fail)
        } else if (kind === 'other' && ++errorsInRow >= 2) {
          void move($, { mood: 'tension', level: 1, say: 'running into errors' })
        }
      } else {
        errorsInRow = 0
        if (kind === 'test') failures = 0
        // Fixed: the same kind of work that broke now works (or tests pass, which settles everything).
        if (trouble && (kind === 'test' || trouble === work.fail?.say)) trouble = ''
        if (work.ok) {
          if (work.ok.sting && leading) void call($, '/api/sting', { name: 'done' })
          void move($, work.ok)
        }
      }
    }
    void setStats($, {})
    return ran
  })

  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    if (!e.agentId && (await enabled($))) {
      const mine = ++epoch
      void (async () => {
        await markBusy($, false)
        await $.clock.sleep(SETTLE_MS)
        // Work carried on (another turn, a tool call): not waiting after all.
        if (epoch !== mine) return
        // Another session still works: the music goes on for it, and it takes the lead.
        const others = await othersBusy($)
        if (others.length) {
          leading = false
          await $.store.set('lead', others[0]).catch(() => undefined)
          await setStats($, { others: others.length })
          await update($, doing, () => (e.reason === 'aborted' ? 'stopped' : 'waiting for you'))
          return
        }
        const s = await read($, player)
        if (!s || !s.playing) return
        sent = { mood: '', intensity: -1 }
        if (e.reason === 'error') {
          // An API error ended the turn: a short dark moment, then wind down as usual.
          await steer($, 'tension', 1, 'error', 'bar')
          await $.clock.sleep(ERROR_MS)
          if (epoch !== mine) return
          await call($, '/api/rest', { reason: 'Claude hit an error' })
          return
        }
        const finished = e.reason === 'answer' && (edits > 0 || e.durationMs > 120_000) && !trouble
        if (finished) await call($, '/api/sting', { name: 'done' })
        // A song for the moment after, that reflects what was done; it comes in at the next section.
        if (finished && !s.keep) await brief($, true, e.answer)
        // Done with something still broken: it waits on a tense note; stopped by you: it just rests.
        const end = e.reason === 'aborted' ? 'stopped' : finished || (e.reason === 'answer' && !trouble) ? 'done' : 'waiting'
        await steer($, trouble && e.reason === 'answer' ? 'tension' : 'focus', 1, end, 'bar')
        if (epoch !== mine) return
        // Then quieter and quieter until the next message.
        await call($, '/api/rest', { reason: 'waiting for you' })
        await update($, doing, () => (end === 'stopped' ? 'stopped' : 'waiting for you'))
      })()
    }
    return done
  })

  // ---- the band: one row above the prompt with the song, Pause, Next and Save ----

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const s = await read($, player)
    const l = await read($, link)
    if (e.props.hasSurvey || l.status === 'off') return next(e)
    const { Box, Button, Text } = $.ui.resolve(e)
    if (!s || l.status !== 'on') {
      // Starting, or something went wrong: say so, with a way out.
      if (l.status === 'on') return next(e)
      return (
        <Box flexDirection="row" gap={1} alignItems="center">
          <Text dimColor>{l.status === 'starting' ? '♪ starting the music...' : `♪ ${l.message || 'salt music stopped'}`}</Text>
          {l.status === 'error' ? <Button key="band-retry" label="Retry" dimColor onPress={() => play($)} /> : null}
          <Button key="band-off" label="✕" dimColor onPress={() => turnOff($)} />
        </Box>
      )
    }
    const what = await read($, doing)
    const title = s.song?.title ?? ''
    const line = s.playing
      ? `♪ ${title} · ${s.resting ? (what === 'error' || what === 'stopped' ? activity(what) : 'winding down') : what ? activity(what) : s.song?.style ?? ''}`
      : `♪ ${title} · paused`

    // The stats show while the pointer is over the row.
    const lines = statLines(s, what, await read($, stats))
    return (
      <Box key="band" flexDirection="column">
        <Box flexDirection="column" display="none" hover={{ display: 'flex' }}>
          {lines.map((text, i) => (
            <Text key={`band-stat-${i}`} dimColor>
              {text}
            </Text>
          ))}
        </Box>
        <Box flexDirection="row" gap={1} alignItems="center">
          <Text dimColor>{line}</Text>
          <Button key="band-toggle" label={s.playing ? 'Pause' : 'Play'} onPress={() => (s.playing ? pause($) : play($))} />
          <Button key="band-next" label="Next" dimColor onPress={() => nextSong($)} />
          <Button key="band-save" label={s.saved ? 'Saved ↗' : 'Save'} dimColor onPress={() => (s.saved ? reveal($, s.saved) : save($))} />
          {s.canRecord ? (
            <Button
              key="band-record"
              label={s.recording?.active ? `● ${Math.round(s.recording.seconds)} s` : 'Rec'}
              dimColor={!s.recording?.active}
              onPress={() => record($, undefined, !!s.recording?.active)}
            />
          ) : null}
          <Button key="band-off" label="✕" dimColor onPress={() => turnOff($)} />
        </Box>
      </Box>
    )
  })

  // ---- the pane ----

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text, Button } = $.ui.resolve(e)
    const s = await read($, player)
    const l = await read($, link)
    const what = await read($, doing)
    const taste = ((await $.store.get('style')) as string | undefined) ?? ''
    const playing = !!s && s.playing

    if (!s) {
      return (
        <Box flexDirection="column" gap={1} padding={1}>
          <Text bold>{l.status === 'starting' ? 'Starting the music...' : 'salt music'}</Text>
          <Text dimColor>{l.message || 'Background music written by salt as you work, following what Claude is doing.'}</Text>
          <Box flexDirection="row" gap={1}>
            <Button key="toggle" variant="primary" onPress={() => play($)}>
              Play
            </Button>
          </Box>
        </Box>
      )
    }

    return (
      <Box flexDirection="column" gap={1} padding={1}>
        <Box flexDirection="column">
          <Text bold>{`♪ ${s.song?.title ?? ''}`}</Text>
          <Text dimColor>{`${s.song?.style ?? ''} · ${s.song?.summary ?? ''}`}</Text>
          {s.next ? <Text dimColor>{`Writing the next song: ${s.next}`}</Text> : null}
        </Box>

        <Box flexDirection="column">
          <Text bold>Now</Text>
          {statLines(s, what, await read($, stats)).map((text, i) => (
            <Text key={`stat-${i}`} dimColor>
              {text}
            </Text>
          ))}
        </Box>

        <Box flexDirection="row" gap={1} flexWrap="wrap">
          <Button key="toggle" variant="primary" onPress={() => (playing ? pause($) : play($))}>
            {playing ? 'Pause' : 'Play'}
          </Button>
          <Button key="next" onPress={() => nextSong($)}>
            Next song
          </Button>
          <Button key="save" onPress={() => save($)}>
            {s.saved ? 'Saved' : 'Save song'}
          </Button>
          <Button key="keep" onPress={() => keep($, !s.keep)}>
            {s.keep ? 'Keep changing' : 'Keep this song'}
          </Button>
          {s.canRecord ? (
            <Button key="record" onPress={() => record($, undefined, !!s.recording?.active)}>
              {s.recording?.active ? 'Stop recording' : 'Record a minute'}
            </Button>
          ) : null}
        </Box>

        {s.recording ? (
          <Box flexDirection="column">
            <Text dimColor>
              {s.recording.active
                ? `Recording to ${s.recording.path}: ${Math.round(s.recording.seconds)} of ${Math.round(s.recording.length)} s`
                : s.recording.error
                  ? `The recording stopped: ${s.recording.error}`
                  : `Recorded ${Math.round(s.recording.seconds)} s to ${s.recording.path}`}
            </Text>
            {!s.recording.active && !s.recording.error && revealable(s.recording.path) ? (
              <Box flexDirection="row" gap={1}>
                <Button key="reveal-recording" dimColor onPress={() => reveal($, s.recording!.path)}>
                  Show the recording
                </Button>
              </Box>
            ) : null}
          </Box>
        ) : null}

        {s.saved ? (
          <Box flexDirection="column">
            <Text dimColor>{`Saved at ${s.saved}`}</Text>
            <Text dimColor>{`A salt song: a text file you can read, edit and play again with salt-lang mood "${s.saved}".`}</Text>
            {revealable(s.saved) ? (
              <Box flexDirection="row" gap={1}>
                <Button key="reveal" dimColor onPress={() => reveal($, s.saved!)}>
                  Show in Finder
                </Button>
              </Box>
            ) : null}
          </Box>
        ) : null}
        <Text dimColor>
          {taste ? `Your taste: ${taste}. /music <words> changes it.` : 'Say what you like: /music lofi and chill, /music bossa nova verses with a rock chorus.'}
        </Text>

        <Box flexDirection="row" gap={1}>
          <Button key="off" dimColor onPress={() => turnOff($)}>
            Turn off salt music
          </Button>
        </Box>
        <Text dimColor>{`salt ${s.version}`}</Text>
      </Box>
    )
  })
}
