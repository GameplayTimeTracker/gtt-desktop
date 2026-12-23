// @vitest-environment node
import { describe, expect, it } from 'vitest'
import { estimateTextWidth, niceAxis, xLabels } from './axis.ts'
import type { ChartData } from './data.ts'
import { chartData, HOUR, manyRows, MINUTE } from './testData.ts'

describe('niceAxis', () => {
  it.each([
    [0, ['0', '1 h', '2 h', '3 h', '4 h']],
    [1, ['0', '1 m']],
    [3 * MINUTE, ['0', '1 m', '2 m', '3 m']],
    [47 * MINUTE, ['0', '15 m', '30 m', '45 m', '60 m']],
    [5 * HOUR, ['0', '2 h', '4 h', '6 h']],
    [30.5 * HOUR, ['0', '8 h', '16 h', '24 h', '32 h']],
    [130 * HOUR, ['0', '40 h', '80 h', '120 h', '160 h']],
  ])('%d ms', (max, labels) => {
    expect(niceAxis(max).ticks.map((t) => t.label)).toEqual(labels)
  })

  it('reaches every value with at most five labels', () => {
    for (let ms = 1; ms < 20_000 * HOUR; ms = Math.ceil(ms * 1.37)) {
      const axis = niceAxis(ms)
      expect(axis.max).toBeGreaterThanOrEqual(ms)
      expect(axis.ticks.length).toBeLessThanOrEqual(5)
      expect(axis.ticks.at(-1)!.value).toBe(axis.max)
    }
  })
})

const place = (data: ChartData, width: number) => {
  const slot = (width - 40) / data.buckets.length
  return xLabels(data, (i) => 32 + (i + 0.5) * slot, width, 12, 'en-US')
}
const texts = (data: ChartData, width: number) => place(data, width).map((l) => l.text)

describe('xLabels', () => {
  it('names every day of a week, and today', () => {
    const data = chartData(manyRows(7, 1), { today: '2026-12-16' })
    expect(texts(data, 700)).toEqual([
      'Mon 14',
      'Tue 15',
      'Wed 16',
      'Thu 17',
      'Fri 18',
      'Sat 19',
      'Sun 20',
    ])
    expect(place(data, 700).map((l) => l.today)).toEqual([
      false,
      false,
      true,
      false,
      false,
      false,
      false,
    ])
    expect(texts(data, 280)).toEqual(['Mon 14', 'Wed 16', 'Fri 18', 'Sun 20'])
  })

  it('names the first day of each week in a month, by the start of the week', () => {
    const data = chartData(manyRows(30, 1), { from: '2026-11-01' })
    expect(texts(data, 700)).toEqual(['2 Nov', '9 Nov', '16 Nov', '23 Nov', '30 Nov'])
    expect(texts({ ...data, weekStart: 'sunday' }, 700)[0]).toBe('1 Nov')
    expect(texts(data, 280).length).toBeLessThan(5)
  })

  it('names the months of a year of weeks, with the year on the first and on January', () => {
    const data = chartData(manyRows(53, 1), { from: '2026-06-01', unit: 'week' })
    const labels = texts(data, 900)
    expect(labels[0]).toBe('Jun 2026')
    expect(labels).toContain('Jan 2027')
    expect(labels[1]).toBe('Jul')
  })

  it('names the years of a long range', () => {
    const data = chartData(manyRows(240, 1), { from: '2007-01-01', unit: 'month' })
    const labels = texts(data, 900)
    expect(labels[0]).toBe('2007')
    expect(labels.every((text) => /^\d{4}$/.test(text))).toBe(true)
  })

  it.each(['day', 'week', 'month'] as const)(
    'never lets two labels touch or leave the chart (%s)',
    (unit) => {
      for (const count of [1, 2, 3, 8, 14, 15, 31, 92, 240, 400]) {
        for (const from of ['2026-01-30', '2026-12-29']) {
          const data = chartData(manyRows(count, 1), { unit, from })
          for (const width of [280, 360, 720, 1400]) {
            const labels = place(data, width)
            const halves = labels.map(({ text }) => estimateTextWidth(text, 12) / 2)
            const left = labels.map(({ x }, i) => x - halves[i]!)
            const right = labels.map(({ x }, i) => x + halves[i]!)
            expect(Math.min(...left)).toBeGreaterThanOrEqual(-0.01)
            expect(Math.max(...right)).toBeLessThanOrEqual(width + 0.01)
            expect(left.slice(1).every((x, i) => x > right[i]!)).toBe(true)
            // Fifteen days hold at least one start of a week. Every other chart has a first bucket to name.
            expect(labels.length).toBeGreaterThan(0)
          }
        }
      }
    },
  )
})
