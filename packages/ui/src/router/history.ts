// History adapters. Paths here are router paths: encoded, starting with `/`, without the base.
import { scrollPosition } from './scroll.ts'

export interface RouterHistory {
  /** The current path. */
  location(): string
  /** Index of the current entry. The router uses it to undo a cancelled back/forward step. */
  position(): number
  push(path: string): void
  replace(path: string): void
  /** Moves through the entries and then calls the listener (asynchronously for the browser). */
  go(delta: number): void
  /** Called after each back/forward step. */
  listen(onPop: () => void): void
  createHref(path: string): string
  /** The scroll position of each entry that the user left, by its index. The router reads and writes it. */
  readonly scrolls: (number | null | undefined)[]
}

/** In-memory entries with back/forward, for the desktop webview, which has no visible URL. */
export function memoryHistory(initial = '/'): RouterHistory {
  const entries = [initial]
  const listeners: (() => void)[] = []
  let index = 0
  return {
    location: () => entries[index] as string,
    position: () => index,
    push: (path) => entries.splice(++index, Infinity, path),
    replace: (path) => entries.splice(index, 1, path),
    go(delta) {
      const next = Math.min(Math.max(index + delta, 0), entries.length - 1)
      if (next === index) return
      index = next
      for (const listener of listeners) listener()
    },
    listen: (listener) => listeners.push(listener),
    createHref: (path) => path,
    scrolls: [],
  }
}

const SCROLLS_KEY = 'gtt-scroll'

/** The scroll positions that this tab kept when it left the app. */
function storedScrolls(): RouterHistory['scrolls'] {
  try {
    const stored: unknown = JSON.parse(sessionStorage.getItem(SCROLLS_KEY) ?? '[]')
    // `null` is a hole of the array.
    if (Array.isArray(stored) && stored.every((y) => y === null || Number.isFinite(y)))
      return stored
  } catch {} // No storage, or no JSON: the pages start at their top.
  return []
}

/** The History API, for the cloud web UI. `base` is the path the app is served under (default `/`). */
export function browserHistory({ base = '/' }: { base?: string } = {}): RouterHistory {
  const prefix = base.replace(/\/+$/, '')
  const history = window.history
  const position = (): number => (typeof history.state?.pos === 'number' ? history.state.pos : 0)
  // A page of the app that is no entry of this tab yet has no position, whatever an earlier visit left.
  const known = typeof history.state?.pos === 'number'
  if (!known) history.replaceState({ pos: 0 }, '')
  // The router restores the positions: the browser does it before a page has loaded its data, and cannot wait.
  history.scrollRestoration = 'manual'
  const scrolls = known ? storedScrolls() : []
  // For a reload, and for the way back from another site.
  window.addEventListener('pagehide', () => {
    scrolls[position()] = scrollPosition()
    try {
      sessionStorage.setItem(SCROLLS_KEY, JSON.stringify(scrolls))
    } catch {} // No storage: the pages start at their top.
  })
  return {
    location() {
      const path = window.location.pathname
      if (path !== prefix && !path.startsWith(`${prefix}/`)) return '' // Outside the base: no match.
      return path.slice(prefix.length) || '/'
    },
    position,
    push: (path) => history.pushState({ pos: position() + 1 }, '', prefix + path),
    replace: (path) => history.replaceState({ pos: position() }, '', prefix + path),
    go: (delta) => history.go(delta),
    listen: (listener) => window.addEventListener('popstate', () => listener()),
    createHref: (path) => prefix + path,
    scrolls,
  }
}
