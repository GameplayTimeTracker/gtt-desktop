// Data for the tests of the chart. Not exported from the package.
import type { ChartBucket, ChartData, ChartUnit } from './data.ts'
import { addDays, endOfMonth, startOfMonth } from './dates.ts'

export const HOUR = 3_600_000
export const MINUTE = 60_000

/** Data with one bucket for each row: the times of the games in hours, then the time of the other games. */
export function chartData(
  rows: readonly (readonly number[])[],
  options: { unit?: ChartUnit; from?: string; names?: string[]; today?: string | null } = {},
): ChartData {
  const { unit = 'day', from = '2026-12-14', today = null } = options
  const count = Math.max(0, (rows[0]?.length ?? 1) - 1)
  const names = options.names ?? Array.from({ length: count }, (_, i) => `Game ${i + 1}`)
  let at = from
  const buckets = rows.map((row): ChartBucket => {
    const to = unit === 'day' ? at : unit === 'week' ? addDays(at, 6) : endOfMonth(startOfMonth(at))
    const bucket = {
      from: at,
      to,
      values: row.slice(0, count).map((h) => h * HOUR),
      other: row[count]! * HOUR,
    }
    at = addDays(to, 1)
    return bucket
  })
  return {
    unit,
    buckets,
    today,
    games: names.map((name, i) => ({ id: `g${i}`, name })),
    otherGames: rows.some((row) => row[count]! > 0) ? 3 : 0,
  }
}

/** Times that look random and are always the same: `count` buckets with `games` games and the others. */
export const manyRows = (count: number, games: number): number[][] =>
  Array.from({ length: count }, (_, b) =>
    Array.from({ length: games + 1 }, (_ignored, g) => {
      const x = Math.sin(b * 12.9898 + g * 78.233) * 43_758.5453
      const part = x - Math.floor(x)
      return part < 0.3 ? 0 : (part * 5) / (g + 1)
    }),
  )
