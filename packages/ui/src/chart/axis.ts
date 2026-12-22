// The axes of the chart: the steps of the hours, and which dates get a label. Pure functions, with no DOM: the width
// of a text is an estimate, on the safe side, because the labels must not touch and a guess can only be too wide.
import type { ChartData, ChartUnit } from './data.ts'
import {
  formatDayMonth,
  formatDayShort,
  formatMonthShort,
  isWeekStartDay,
  type CivilDate,
} from './dates.ts'

const HOUR_MIN = 60
const MINUTE_MS = 60_000
/** The y axis has at most this many labels, the zero included (ADR 0023). */
const MAX_LABELS = 5
/** The axis when there is nothing to draw: 0 to 4 hours, a usual evening of play. */
const EMPTY_MIN = 4 * HOUR_MIN
/**
 * The steps in minutes. Below an hour they divide the hour, from an hour up they are whole hours, so the labels are
 * never "90 m" next to "2 h". Above a day they are round numbers of hours, for the months of a long range.
 */
const STEPS_MIN = [
  1, 2, 5, 10, 15, 20, 30, 60, 120, 180, 240, 360, 480, 720, 1440, 1800, 2400, 3000, 3600, 4800,
  6000, 9000, 12_000, 15_000,
]

export interface AxisTick {
  /** Milliseconds. */
  value: number
  label: string
}

export interface Axis {
  /** The highest tick, in milliseconds. */
  max: number
  /** From zero up, evenly spaced. */
  ticks: AxisTick[]
}

/** The y axis for the highest value: the smallest step whose ticks (five at most) reach it. */
export function niceAxis(maxMs: number): Axis {
  const wanted = maxMs > 0 ? maxMs / MINUTE_MS : EMPTY_MIN
  const fits = (step: number): boolean => Math.ceil(wanted / step) <= MAX_LABELS - 1
  // Past the list (more than 1000 hours): whole hundreds of hours.
  const step =
    STEPS_MIN.find(fits) ??
    Math.ceil(wanted / (MAX_LABELS - 1) / (100 * HOUR_MIN)) * (100 * HOUR_MIN)
  const count = Math.max(1, Math.ceil(wanted / step))
  const ticks = Array.from({ length: count + 1 }, (_, i): AxisTick => {
    const minutes = i * step
    const label = i === 0 ? '0' : step >= HOUR_MIN ? `${minutes / HOUR_MIN} h` : `${minutes} m`
    return { value: minutes * MINUTE_MS, label }
  })
  return { max: count * step * MINUTE_MS, ticks }
}

/** About how wide a text is in Inter, in pixels. Never less than the real width for the labels of the chart. */
export function estimateTextWidth(text: string, size: number): number {
  let em = 0
  for (const char of text) {
    if (char === ' ' || char === '.') em += 0.32
    else if (/[mwMW]/.test(char)) em += 0.92
    else if (/[a-z]/.test(char)) em += 0.61
    else if (/[0-9]/.test(char)) em += 0.66
    // Wide scripts, such as the month names of Chinese and Japanese, fill the em.
    else em += char.codePointAt(0)! >= 0x2e80 ? 1.05 : 0.76
  }
  return em * size
}

export interface XLabel {
  /** The bucket that the label belongs to. */
  bucket: number
  text: string
  /** The middle of the text. Near an edge the text moves in, and the bucket's middle is somewhere else. */
  x: number
  /** Today is in the bucket, and the bucket is what the label names. */
  today: boolean
}

/** A label with half of its width. */
interface Placed extends XLabel {
  half: number
}

interface Candidate {
  bucket: number
  text: string
}

const DAY_STEPS = [1, 2, 3, 4, 7]
const WEEK_STEPS = [1, 2, 3, 4, 6, 8]
const MONTH_STEPS = [1, 2, 3, 6, 12, 24, 36, 60, 120, 240]
/** A chart of up to this many days labels days. A longer one labels the first day of its weeks. */
const DAY_LABELS_UP_TO = 14
/** The space between two labels. */
const LABEL_GAP = 10

/** The month that a bucket's label names. A week is named after the month that begins in it. */
const monthOf = (bucket: { from: CivilDate; to: CivilDate }, unit: ChartUnit): CivilDate =>
  unit === 'week' ? bucket.to : bucket.from

/** Every set of labels that the chart may use, from the most to the fewest. */
function* candidateSets(data: ChartData, locale?: string): Generator<Candidate[]> {
  const { buckets, unit, weekStart = 'monday' } = data
  const indexes = buckets.map((_, i) => i)
  if (unit === 'day' && buckets.length <= DAY_LABELS_UP_TO) {
    for (const step of DAY_STEPS) {
      yield indexes
        .filter((i) => i % step === 0)
        .map((i) => ({ bucket: i, text: formatDayShort(buckets[i]!.from, locale) }))
    }
    return
  }
  if (unit === 'day') {
    const starts = indexes.filter((i) => isWeekStartDay(buckets[i]!.from, weekStart))
    for (const step of WEEK_STEPS) {
      yield starts
        .filter((_, n) => n % step === 0)
        .map((i) => ({ bucket: i, text: formatDayMonth(buckets[i]!.from, locale) }))
    }
    return
  }
  const months = buckets.map((bucket) => monthOf(bucket, unit))
  const starts = indexes.filter(
    (i) => i === 0 || months[i]!.slice(0, 7) !== months[i - 1]!.slice(0, 7),
  )
  for (const step of MONTH_STEPS) {
    // Counted from January of the year 0, so the labels of a step fall on the same months of each year.
    const kept = starts.filter((i) => {
      const [year, month] = [Number(months[i]!.slice(0, 4)), Number(months[i]!.slice(5, 7))]
      return (year * 12 + month - 1) % step === 0
    })
    const name = (i: number, first: boolean): string => {
      const month = months[i]!
      if (step >= 12) return String(Number(month.slice(0, 4)))
      // The year is on the first label and on every January, so a long range has no two equal labels.
      return formatMonthShort(month, first || month.slice(5, 7) === '01', locale)
    }
    const labels = kept.map((i, n) => ({ bucket: i, text: name(i, n === 0) }))
    yield labels
    // A range that starts at the end of a month has its first two labels side by side. The second one is enough.
    if (kept.length > 2) yield kept.slice(1).map((i, n) => ({ bucket: i, text: name(i, n === 0) }))
  }
}

/**
 * The labels under the chart: as many as fit without touching. `centerOf` gives the middle of a bucket, and the texts
 * stay between 0 and `width`.
 */
export function xLabels(
  data: ChartData,
  centerOf: (bucket: number) => number,
  width: number,
  size: number,
  locale?: string,
): XLabel[] {
  const { today, buckets } = data
  const place = ({ bucket, text }: Candidate): Placed => {
    const half = Math.min(width, estimateTextWidth(text, size)) / 2
    const { from, to } = buckets[bucket]!
    return {
      bucket,
      text,
      half,
      x: Math.min(Math.max(centerOf(bucket), half), width - half),
      today: today !== null && from <= today && today <= to,
    }
  }
  let last: Placed[] = []
  for (const set of candidateSets(data, locale)) {
    if (set.length === 0) continue
    last = set.map(place)
    const fits = last.every(
      (label, i) =>
        i === 0 || label.x - label.half >= last[i - 1]!.x + last[i - 1]!.half + LABEL_GAP,
    )
    if (fits) return last
  }
  // Nothing fits: the first label alone.
  return last.slice(0, 1)
}
