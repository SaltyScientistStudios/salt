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
  version: string
}

/** Whether this session reaches the player. */
export type Link = {
  status: 'off' | 'starting' | 'on' | 'error'
  message: string
}

declare module 'claude-code' {
  interface PluginState {
    'salt-music': {
      player: Shaped<PlayerState | null>
      link: Shaped<Link>
      /** What Claude is doing, in a few words, for the band. */
      doing: Shaped<string>
    }
  }
}
