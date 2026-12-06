/** What the salt mood player (`salt-lang mood`) answers at /api/state and after every request. */
export type PlayerState = {
  playing: boolean
  /** The mood playing: focus, work or tension. */
  mood: string
  intensity: number
  volume: number
  reason: string
  /** Winding down after Claude finished: a layer at a time, then softer. */
  resting: boolean
  /** Holding this song: no new songs until it is let go. */
  keep: boolean
  bar: number
  moods: string[]
  song: { number: number; title: string; style: string; summary: string }
  /** Where the playing song was saved as a .slt file, once it was. */
  saved: string | null
  /** The title of a song being written, which plays from the next section or bar. */
  next: string | null
  /** The style new songs keep to. */
  style: string
  /** A recording of what plays to a WAV file: being made, or the last one made. */
  recording: Recording | null
  /** The player can record (salt 1.5.4 and later). */
  canRecord: boolean
  version: string
}

export type Recording = {
  path: string
  active: boolean
  /** Seconds recorded so far. */
  seconds: number
  /** Seconds asked for. */
  length: number
  error: string | null
}

/** Whether this session reaches the player. */
export type Link = {
  status: 'off' | 'starting' | 'on' | 'error'
  message: string
}

/** What the band and pane show about why the music sounds as it does. */
export type Stats = {
  /** Edits this turn, and test runs failed in a row. */
  edits: number
  failures: number
  /** What is broken right now (tests failing, a merge conflict), or empty. */
  trouble: string
  /** Why the playing song was picked, in a few words. */
  picked: string
  /** Whether this session leads the music; others: how many other sessions are working now. */
  leading: boolean
  others: number
}

declare module 'claude-code' {
  interface PluginState {
    'salt-music': {
      player: Shaped<PlayerState | null>
      link: Shaped<Link>
      /** What Claude is doing, in a few words, for the band. */
      doing: Shaped<string>
      stats: Shaped<Stats>
    }
  }
}
