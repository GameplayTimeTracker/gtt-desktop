// A fake Tauri core for the screenshot tests (ADR 0092). Playwright injects `installFakeCore` into the page before
// the app loads (`addInitScript`), so the app runs unchanged: every command goes through
// `window.__TAURI_INTERNALS__.invoke`, which answers from the fixture table. The function must be self-contained,
// because Playwright sends its source text to the page.

export interface FakeCore {
  /** Answers by command name. */
  static: Record<string, unknown>
  /** Answers by the value of one argument, such as `gameId`, or of several, joined with `:`. */
  byArg: Record<
    string,
    { arg: string | string[]; map: Record<string, unknown>; fallback?: unknown }
  >
  /** The clock of the fixtures, for the generated playtime. */
  now: number
  /** Whether there is any generated playtime: a new install has none. */
  played: boolean
}

type Callback = (data: unknown) => unknown

export function installFakeCore(fx: FakeCore): void {
  const callbacks = new Map<number, Callback>()
  const listeners = new Map<string, number[]>()
  let next = 1

  // Playtime up to the fixtures' today: a stable amount for each day from the date, more at weekends, none on some
  // days. Its games are those of the library, each with a smaller share than the one before.
  function playtime(args: {
    from: string
    to: string
    unit: 'day' | 'week' | 'month'
    weekStart: 'monday' | 'saturday' | 'sunday'
    gameId: string | null
  }) {
    const top = 10
    const today = new Date(fx.now).toISOString().slice(0, 10)
    const firstWeekday = { sunday: 0, monday: 1, saturday: 6 }[args.weekStart]
    const library = (fx.static.games_list as { id: string }[]).map((g) => g.id)
    const ids = args.gameId ? [args.gameId] : library
    const buckets: { from: string; to: string; ms: number[] }[] = []
    for (
      let d = new Date(`${args.from}T00:00:00Z`);
      d.toISOString().slice(0, 10) <= args.to;
      d.setUTCDate(d.getUTCDate() + 1)
    ) {
      const date = d.toISOString().slice(0, 10)
      const starts =
        args.unit === 'day' ||
        (args.unit === 'week' ? d.getUTCDay() === firstWeekday : d.getUTCDate() === 1)
      let bucket = buckets.at(-1)
      if (bucket === undefined || starts) {
        bucket = { from: date, to: date, ms: ids.map(() => 0) }
        buckets.push(bucket)
      }
      bucket.to = date
      const roll = (Number(date.replaceAll('-', '')) * 2654435761) % 1000
      const weekend = d.getUTCDay() === 0 || d.getUTCDay() === 6
      if (!fx.played || date > today || roll < 220) continue
      let left = (20 + (roll % (weekend ? 260 : 150))) * 60_000
      if (args.gameId) left = Math.round(left * 0.35)
      // Not every game on every day: which one leads depends on the date.
      for (let i = 0; i < ids.length && left > 0; i++) {
        const place = (i * (1 + (roll % 2)) + (roll % 3)) % ids.length
        const share = i === ids.length - 1 ? left : Math.round(left * 0.4)
        bucket.ms[place]! += share
        left = share < 60_000 ? 0 : left - share
      }
    }
    const total = (i: number) => buckets.reduce((sum, b) => sum + b.ms[i]!, 0)
    const ranked = ids
      .map((id, i) => ({ id, i, ms: total(i) }))
      .filter((g) => g.ms > 0 || g.id === args.gameId)
      .toSorted((a, b) => b.ms - a.ms || (a.id < b.id ? -1 : 1))
    const named = ranked.slice(0, top)
    const others = ranked.slice(top)
    return {
      as_of: fx.now,
      unit: args.unit,
      games: named.map(({ id, ms }) => ({ game_id: id, ms })),
      other_games: others.length,
      buckets: buckets.map((b) => ({
        from: b.from,
        to: b.to,
        values: named.map((g) => b.ms[g.i]!),
        other: others.reduce((sum, g) => sum + b.ms[g.i]!, 0),
      })),
    }
  }

  function answer(cmd: string, args: Record<string, unknown> | undefined): Promise<unknown> {
    if (cmd === 'stats_playtime') return Promise.resolve(playtime(args as never))
    const byArg = fx.byArg[cmd]
    if (byArg !== undefined) {
      const key = [byArg.arg]
        .flat()
        .map((name) => String(args?.[name]))
        .join(':')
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
