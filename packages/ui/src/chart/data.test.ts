// @vitest-environment node
import { describe, expect, it } from 'vitest'
import {
  captionOf,
  formatBucket,
  formatPlaytime,
  rangeProblem,
  seriesOf,
  unitForRange,
} from './data.ts'
import { addDays, formatDayMonth } from './dates.ts'
import { chartData, HOUR, manyRows, MINUTE } from './testData.ts'

const last = (days: number) => addDays('2020-01-01', days - 1)

describe('unitForRange', () => {
  it.each([
    [1, 'day'],
    [92, 'day'],
    [93, 'week'],
    [731, 'week'],
    [732, 'month'],
    [7320, 'month'],
  ])('%i days have one bucket per %s', (days, unit) => {
    expect(unitForRange('2020-01-01', last(days))).toBe(unit)
  })
})

describe('rangeProblem', () => {
  it('takes a day up to 20 years, and names what is wrong with other ranges', () => {
    expect(rangeProblem('2026-12-14', '2026-12-14')).toBeNull()
    expect(rangeProblem('2000-01-01', addDays('2000-01-01', 7319))).toBeNull()
    expect(rangeProblem('2000-01-01', addDays('2000-01-01', 7320))).toBe('too-long')
    expect(rangeProblem('2026-12-15', '2026-12-14')).toBe('order')
    expect(rangeProblem('2026-02-30', '2026-12-14')).toBe('no-date')
    expect(rangeProblem('', '2026-12-14')).toBe('no-date')
  })
})

describe('seriesOf', () => {
  it('keeps the ranking of the query and puts the other games last', () => {
    const data = chartData(
      [
        [1, 2, 0.5],
        [3, 0, 0],
      ],
      { names: ['Hades', 'Doom'] },
    )
    const series = seriesOf(data)
    expect(series.map((s) => [s.name, s.label, s.total])).toEqual([
      ['1', 'Hades', 4 * HOUR],
      ['2', 'Doom', 2 * HOUR],
      ['other', 'Other games', 0.5 * HOUR],
    ])
    expect(series[1]!.values).toEqual([2 * HOUR, 0])
  })

  it('leaves out a series with no time, and counts bad numbers as zero', () => {
    const data = chartData([[1, 0, 0]])
    expect(seriesOf(data).map((s) => s.name)).toEqual(['1'])
    const bad = { ...data, buckets: [{ ...data.buckets[0]!, values: [Number.NaN, -5], other: 7 }] }
    expect(seriesOf(bad).map((s) => [s.name, s.total])).toEqual([['other', 7]])
    const short = { ...data, buckets: [{ ...data.buckets[0]!, values: [] }] }
    expect(seriesOf(short)).toEqual([])
  })

  it('adds a game past the tenth to the other games, so no time is lost', () => {
    const data = chartData(manyRows(5, 12))
    const series = seriesOf(data)
    expect(series).toHaveLength(11)
    const all = data.buckets.flatMap((b) => [...b.values, b.other]).reduce((a, b) => a + b, 0)
    expect(series.reduce((sum, s) => sum + s.total, 0)).toBeCloseTo(all, 3)
  })
})

const name = (from: string, to: string, unit: 'day' | 'week' | 'month') =>
  formatBucket({ from, to }, unit, 'en-US')

describe('texts', () => {
  it('writes times as both apps do', () => {
    const texts = [0, 999, 1000, 59_999, MINUTE, 61 * MINUTE, 26 * HOUR, -1, Number.NaN]
    expect(texts.map(formatPlaytime)).toEqual([
      '0 m',
      '0 m',
      '< 1 m',
      '< 1 m',
      '1 m',
      '1 h 1 m',
      '26 h 0 m',
      '0 m',
      '0 m',
    ])
  })

  it('names a bucket by its day, its days or its month', () => {
    expect(name('2026-12-14', '2026-12-14', 'day')).toBe('Mon 14 Dec 2026')
    expect(name('2026-12-14', '2026-12-20', 'week')).toBe('14 to 20 December 2026')
    expect(name('2026-12-28', '2027-01-03', 'week')).toBe('28 December 2026 to 3 January 2027')
    expect(name('2026-12-01', '2026-12-31', 'month')).toBe('December 2026')
    expect(name('2028-02-01', '2028-02-29', 'month')).toBe('February 2028')
    // A month that the range cuts, and a week of one day.
    expect(name('2026-12-10', '2026-12-31', 'month')).toBe('10 to 31 December 2026')
    expect(name('2026-11-01', '2026-11-01', 'week')).toBe('Sun 1 Nov 2026')
  })

  it('says the range and the total in the caption', () => {
    const data = chartData([
      [1, 0.5],
      [2, 0],
    ])
    expect(captionOf(data, seriesOf(data), 'en-US')).toBe(
      'Playtime per day, 14 to 15 December 2026: 3 h 30 m',
    )
    const none = { ...data, buckets: [] }
    expect(captionOf(none, seriesOf(none))).toBe('Playtime per day, no days: 0 m')
  })

  it('has three letters for every short month in British English', () => {
    expect(formatDayMonth('2026-09-07', 'en-GB')).toBe('7 Sep')
  })
})
