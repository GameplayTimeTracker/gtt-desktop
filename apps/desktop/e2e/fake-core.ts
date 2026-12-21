// A fake Tauri core for the screenshot tests (ADR 0092). Playwright injects `installFakeCore` into the page before
// the app loads (`addInitScript`), so the app runs unchanged: every command goes through
// `window.__TAURI_INTERNALS__.invoke`, which answers from the fixture table. The function must be self-contained,
// because Playwright sends its source text to the page.

export interface FakeCore {
  /** Answers by command name. */
  static: Record<string, unknown>
  /** Answers by the value of one argument, such as `gameId`. */
  byArg: Record<string, { arg: string; map: Record<string, unknown>; fallback?: unknown }>
  /** The clock of the fixtures, for the generated daily stats. */
  now: number
  /** Whether the generated daily stats have playtime: a new install has none. */
  played: boolean
}

type Callback = (data: unknown) => unknown

export function installFakeCore(fx: FakeCore): void {
  const callbacks = new Map<number, Callback>()
  const listeners = new Map<string, number[]>()
  let next = 1

  // Playtime per day up to the fixtures' today: a stable amount from the date, more at weekends, none on some days.
  function daily(args: { from: string; to: string; gameId: string | null }) {
    const days: { date: string; ms: number }[] = []
    const today = new Date(fx.now).toISOString().slice(0, 10)
    for (
      let d = new Date(`${args.from}T00:00:00Z`);
      d.toISOString().slice(0, 10) <= args.to;
      d.setUTCDate(d.getUTCDate() + 1)
    ) {
      const date = d.toISOString().slice(0, 10)
      if (date > today) break
      const roll = (Number(date.replaceAll('-', '')) * 2654435761) % 1000
      const weekend = d.getUTCDay() === 0 || d.getUTCDay() === 6
      let ms = !fx.played || roll < 220 ? 0 : (20 + (roll % (weekend ? 260 : 150))) * 60_000
      if (args.gameId) ms = Math.round(ms * 0.35)
      days.push({ date, ms })
    }
    return { as_of: fx.now, days }
  }

  function answer(cmd: string, args: Record<string, unknown> | undefined): Promise<unknown> {
    if (cmd === 'stats_daily') return Promise.resolve(daily(args as never))
    const byArg = fx.byArg[cmd]
    if (byArg !== undefined) {
      const key = String(args?.[byArg.arg])
      return Promise.resolve(
        structuredClone(key in byArg.map ? byArg.map[key] : (byArg.fallback ?? null)),
      )
    }
    if (cmd in fx.static) return Promise.resolve(structuredClone(fx.static[cmd]))
    // A command with no answer is a gap in the fixtures: it shows in the console, which the tests check.
    console.error(`[fake-core] no answer for ${cmd}`)
    return Promise.resolve(null)
  }

  const internals = {
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { windowLabel: 'main', label: 'main' },
    },
    invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
      if (cmd === 'plugin:event|listen') {
        const event = String(args?.event)
        const handler = Number(args?.handler)
        listeners.set(event, [...(listeners.get(event) ?? []), handler])
        return Promise.resolve(handler)
      }
      if (cmd.startsWith('plugin:')) return Promise.resolve(null)
      return answer(cmd, args)
    },
    transformCallback(callback: Callback, once = false): number {
      const id = next++
      callbacks.set(id, (data) => {
        if (once) callbacks.delete(id)
        return callback(data)
      })
      return id
    },
    unregisterCallback(id: number): void {
      callbacks.delete(id)
    },
    runCallback(id: number, data: unknown): void {
      callbacks.get(id)?.(data)
    },
    callbacks,
    // Images go to a fixed host that the tests answer with generated pictures.
    convertFileSrc(path: string): string {
      return `http://asset.localhost/${encodeURIComponent(path.split(/[\\/]/).pop() ?? '')}`
    },
  }
  const page = window as unknown as Record<string, unknown>
  // The names that @tauri-apps/api reads.
  // oxlint-disable-next-line no-underscore-dangle
  page.__TAURI_INTERNALS__ = internals
  // oxlint-disable-next-line no-underscore-dangle
  page.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: (_event: string, id: number) => callbacks.delete(id),
  }
}
