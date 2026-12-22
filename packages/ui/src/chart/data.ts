// What the chart draws (ADR 0098, ADR 0099): the answer of the stats query, in one shape for both apps. The web UI
// turns its whole seconds into milliseconds first.
import {
  countDays,
  endOfMonth,
  formatDay,
  formatRange,
  isCivilDate,
  startOfMonth,
  type CivilDate,
  type DateRange,
  type WeekStart,
} from './dates.ts'
import { PALETTE_SIZE, SERIES_NAMES, type SeriesName } from './palettes.ts'

export type ChartUnit = 'day' | 'week' | 'month'
export type ChartType = 'bar' | 'line'

export interface ChartGame {
  id: string
  name: string
}

/** A run of whole days, with both ends inside the range. The first and the last one can be short. */
export interface ChartBucket {
  from: CivilDate
  to: CivilDate
  /** Milliseconds played, one number for each entry of `games`, in the same order. */
  values: readonly number[]
  /** Milliseconds of all other games together. */
  other: number
}

export interface ChartData {
  unit: ChartUnit
  /** Every bucket of the range in order, the empty ones too. */
  buckets: readonly ChartBucket[]
  /** The most played games of the range, the longest first: at most ten. */
  games: readonly ChartGame[]
  /** How many games `other` holds. */
  otherGames: number
  /** Today's date in the user's zone, for its label. */
  today: CivilDate | null
  /** The day that the week labels of a day chart fall on. Monday when it is missing. */
  weekStart?: WeekStart
}

/** The longest range of a stats query, both ends included: 20 years (ADR 0098). */
export const MAX_RANGE_DAYS = 7320
/** The longest range with a bucket for each day, and with one for each week. */
export const DAY_UNIT_MAX_DAYS = 92
export const WEEK_UNIT_MAX_DAYS = 731

/** The unit of a range, so that a chart has at most about 240 buckets (ADR 0098 § 1). */
export function unitForRange(from: CivilDate, to: CivilDate): ChartUnit {
  const days = countDays(from, to)
  if (days <= DAY_UNIT_MAX_DAYS) return 'day'
  return days <= WEEK_UNIT_MAX_DAYS ? 'week' : 'month'
}

/** Why the core and the server would refuse a range, or `null` for a good one. */
export function rangeProblem(from: string, to: string): 'no-date' | 'order' | 'too-long' | null {
  if (!isCivilDate(from) || !isCivilDate(to)) return 'no-date'
  if (from > to) return 'order'
  return countDays(from, to) > MAX_RANGE_DAYS ? 'too-long' : null
}

/** A time that can be drawn: a value that is negative or no number counts as zero. */
export const cleanTime = (ms: number | undefined): number =>
  ms !== undefined && Number.isFinite(ms) && ms > 0 ? ms : 0

/** One color of the chart: a game, or all other games together. */
export interface ChartSeries {
  /** `1` to `10` by the rank of the game, or `other`: the color and the marker. */
  name: SeriesName
  /** The game's name, or "Other games". */
  label: string
  /** Milliseconds in each bucket. */
  values: number[]
  total: number
}

const sum = (values: readonly number[]): number => values.reduce((a, b) => a + b, 0)

/**
 * The series in the order of the stack and the legend: the games as they come (the query ranks them), then "Other
 * games" when there are any. A game past the tenth would have no color, so it counts as another game.
 * A game with no time in the range draws nothing, so it is no series.
 */
export function seriesOf(data: ChartData): ChartSeries[] {
  const { buckets, games } = data
  const series = games.slice(0, PALETTE_SIZE).map((game, i): ChartSeries => {
    const values = buckets.map((bucket) => cleanTime(bucket.values[i]))
    return { name: SERIES_NAMES[i]!, label: game.name, values, total: sum(values) }
  })
  const values = buckets.map(
    (bucket) =>
      cleanTime(bucket.other) + sum(bucket.values.slice(PALETTE_SIZE, games.length).map(cleanTime)),
  )
  const total = sum(values)
  series.push({ name: 'other', label: 'Other games', values, total })
  return series.filter((s) => s.total > 0)
}

// Text

const MINUTE_MS = 60_000
const HOUR_MIN = 60

/** Playtime for people, with the words that both apps use: `12 h 5 m`, `5 m`, `< 1 m` or `0 m`. */
export function formatPlaytime(ms: number): string {
  const time = cleanTime(ms)
  if (time < 1000) return '0 m'
  if (time < MINUTE_MS) return '< 1 m'
  const minutes = Math.floor(time / MINUTE_MS)
  const hours = Math.floor(minutes / HOUR_MIN)
  return hours > 0 ? `${hours} h ${minutes % HOUR_MIN} m` : `${minutes} m`
}

/**
 * The dates of a bucket: `Mon 14 Dec 2026`, `14 to 20 December 2026` or `December 2026`. A month that the range cuts
 * says its days, as `10 to 31 December 2026`.
 */
export function formatBucket(bucket: DateRange, unit: ChartUnit, locale?: string): string {
  const { from, to } = bucket
  if (unit === 'day' || from === to) return formatDay(from, locale)
  const text = formatRange({ from, to }, locale)
  const whole = unit === 'month' && from === startOfMonth(from) && to === endOfMonth(from)
  // The words after "1 to 31 ".
  return whole ? text.split(' ').slice(3).join(' ') : text
}

export const rangeText = (data: ChartData, locale?: string): string => {
  const first = data.buckets[0]
  const last = data.buckets.at(-1)
  return first && last ? formatRange({ from: first.from, to: last.to }, locale) : 'no days'
}

/** The sentence over the chart: what it shows, its range and the total. */
export function captionOf(
  data: ChartData,
  series: readonly ChartSeries[],
  locale?: string,
): string {
  const total = formatPlaytime(sum(series.map((s) => s.total)))
  return `Playtime per ${data.unit}, ${rangeText(data, locale)}: ${total}`
}
