// Fixtures and a scripted `stats_playtime` for the tests of the stats page.
import type { PlaytimeStats, StatsTotals, StatsUnit } from '../models'
import { eachDay, isWeekStartDay, type WeekStart } from '../stats/dates'
import { commands, ok } from './core'

export const HOUR = 3_600_000

/** The days of a range grouped as the core does: one bucket each, weeks that start on `weekStart`, or months. */
function buckets(from: string, to: string, unit: StatsUnit, weekStart: WeekStart): string[][] {
  const all: string[][] = []
  for (const date of eachDay({ from, to })) {
    const current = all.at(-1)
    const starts =
      unit === 'day' || (unit === 'week' ? isWeekStartDay(date, weekStart) : date.endsWith('-01'))
    if (current !== undefined && !starts) {
      current.push(date)
    } else all.push([date])
  }
  return all
}

/**
 * What `stats_playtime` returns for one game: a bucket for each day, week or month from `from` to `to`, with `played` ms on
 * the dates it names.
 */
export function playtimeStats(
  from: string,
  to: string,
  played: Record<string, number> = {},
  unit: StatsUnit = 'day',
  weekStart: WeekStart = 'monday',
): PlaytimeStats {
  const rows = buckets(from, to, unit, weekStart).map((dates) => ({
    from: dates[0]!,
    to: dates.at(-1)!,
    values: [dates.reduce((sum, date) => sum + (played[date] ?? 0), 0)],
    other: 0,
  }))
  const ms = rows.reduce((sum, row) => sum + row.values[0]!, 0)
  const games = [{ game_id: 'g1', ms }]
  if (ms > 0) return { as_of: Date.now(), unit, games, other_games: 0, buckets: rows }
  // The core names only games that were played.
  const quiet = rows.map((row) => ({ ...row, values: [] }))
  return { as_of: Date.now(), unit, games: [], other_games: 0, buckets: quiet }
}

/** Scripts `stats_playtime`: it answers every question with this playtime. */
export function answerPlaytime(played: Record<string, number> = {}): void {
  commands.statsPlaytime.mockImplementation(async (...args: unknown[]) => {
    const [from, to, , unit, weekStart] = args as [string, string, string, StatsUnit, WeekStart]
    return ok(playtimeStats(from, to, played, unit, weekStart))
  })
}

/** What `stats_totals` returns, summed from the games the test names. */
export function totals(
  games: { game_id: string; session_seconds?: number; imported_seconds?: number }[] = [],
): StatsTotals {
  const rows = games.map((g) => {
    const session_seconds = g.session_seconds ?? 0
    const imported_seconds = g.imported_seconds ?? 0
    return {
      game_id: g.game_id,
      session_seconds,
      imported_seconds,
      total_seconds: session_seconds + imported_seconds,
    }
  })
  const sum = (key: 'session_seconds' | 'imported_seconds' | 'total_seconds') =>
    rows.reduce((total, row) => total + row[key], 0)
  return {
    total_seconds: sum('total_seconds'),
    session_seconds: sum('session_seconds'),
    imported_seconds: sum('imported_seconds'),
    games: rows,
  }
}

/**
 * The quiet defaults of the stats commands: `stats_playtime` answers with zero play in the whole range it is asked
 * for, and `stats_totals` with no games. `resetCore` resets the commands to nothing, so call this after it.
 */
export function quietStats(): void {
  answerPlaytime()
  commands.statsTotals.mockResolvedValue(ok(totals()))
}
