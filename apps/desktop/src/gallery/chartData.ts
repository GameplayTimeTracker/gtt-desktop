// Fixed data for the charts of the gallery: invented games, and times from a formula, so every picture is the same.
import { addDays, endOfMonth, startOfWeek, type ChartBucket, type ChartData } from '@gtt/ui/chart'

const NAMES = [
  'Lantern Keep',
  'Starfall Drift',
  'The Very Long Chronicle of the Forgotten Lighthouse Keepers: Definitive Edition',
  'Copper & Tide',
  'Moss Garden',
  'Hollow Circuit',
  'Paper Kingdoms',
  'Night Ferry',
  'Rustbound',
  'Glass Harbor',
]
const HOUR = 3_600_000

/** A number from 0 to 1 that depends only on its arguments. */
const noise = (a: number, b: number): number => {
  const x = Math.sin(a * 127.1 + b * 311.7) * 43_758.5453
  return x - Math.floor(x)
}

function times(bucket: number, days: number, games: number): Pick<ChartBucket, 'values' | 'other'> {
  const play = (game: number): number => {
    const season = 0.5 + 0.5 * Math.sin(bucket / (5 + game) + game * 1.7)
    const played = noise(bucket, game) < 0.35 + 0.4 * season
    return played
      ? Math.round((HOUR * days * season * noise(game, bucket) * 4) / (1 + game * 0.6))
      : 0
  }
  return {
    values: NAMES.slice(0, games).map((_, game) => play(game)),
    other: games < NAMES.length ? 0 : Math.round(play(11) + play(12)),
  }
}

function build(
  unit: ChartData['unit'],
  spans: readonly { from: string; to: string }[],
  games: number,
  today: string | null = null,
): ChartData {
  const buckets = spans.map(({ from, to }, i) => ({
    from,
    to,
    ...times(i, unit === 'day' ? 1 : unit === 'week' ? 4 : 14, games),
  }))
  const totals = NAMES.slice(0, games).map((_, g) =>
    buckets.reduce((sum, b) => sum + b.values[g]!, 0),
  )
  // The query ranks the games, the most played first.
  const order = totals.map((_, g) => g).toSorted((a, b) => totals[b]! - totals[a]!)
  return {
    unit,
    today,
    games: order.map((g) => ({ id: `game-${g}`, name: NAMES[g]! })),
    otherGames: games < NAMES.length ? 0 : 7,
    buckets: buckets.map((b) => ({ ...b, values: order.map((g) => b.values[g]!) })),
  }
}

const days = (from: string, count: number) =>
  Array.from({ length: count }, (_, i) => ({ from: addDays(from, i), to: addDays(from, i) }))

function weeks(from: string, to: string) {
  const spans: { from: string; to: string }[] = []
  for (let at = from; at <= to;) {
    const end = addDays(startOfWeek(at, 'monday'), 6)
    spans.push({ from: at, to: end < to ? end : to })
    at = addDays(end, 1)
  }
  return spans
}

function months(from: string, count: number) {
  const spans: { from: string; to: string }[] = []
  for (let at = from; spans.length < count; at = addDays(endOfMonth(at), 1)) {
    spans.push({ from: at, to: endOfMonth(at) })
  }
  return spans
}

export const chartSamples = {
  week: build('day', days('2026-12-14', 7), 3, '2026-12-19'),
  month: build('day', days('2026-11-01', 30), 10),
  year: build('week', weeks('2026-01-01', '2026-12-31'), 10),
  decade: build('month', months('2016-01-01', 132), 10),
  day: build('day', days('2026-12-19', 1), 10, '2026-12-19'),
  one: build('day', days('2026-11-01', 30), 1),
}
export type ChartSample = keyof typeof chartSamples
