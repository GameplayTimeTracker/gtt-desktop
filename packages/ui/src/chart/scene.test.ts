// @vitest-environment node
import { describe, expect, it } from 'vitest'
import type { ChartData } from './data.ts'
import { SERIES_NAMES } from './palettes.ts'
import {
  chartScene,
  columnTitle,
  LEGEND,
  legendCells,
  legendKey,
  markTitle,
  shareHeight,
  type ChartScene,
  type SceneMark,
} from './scene.ts'
import { markerOutline, pathData } from './shapes.ts'
import { chartData, HOUR, manyRows } from './testData.ts'

type Mark<K extends SceneMark['kind']> = Extract<SceneMark, { kind: K }>
const marksOf = <K extends SceneMark['kind']>(scene: ChartScene, kind: K) =>
  scene.marks.filter((m): m is Mark<K> => m.kind === kind)
const sum = (values: readonly number[]) => values.reduce((a, b) => a + b, 0)

const bar = (data: ChartData, width = 720) =>
  chartScene(data, { type: 'bar', width, locale: 'en-US' })
const line = (data: ChartData, width = 720) =>
  chartScene(data, { type: 'line', width, locale: 'en-US' })

describe('shareHeight', () => {
  it('shares whole pixels in proportion, with the gaps inside the height', () => {
    expect(shareHeight([3, 1], 82, 2)).toEqual({ heights: [60, 20], gap: 2 })
    expect(shareHeight([1], 50, 2)).toEqual({ heights: [50], gap: 2 })
    expect(shareHeight([0, 0], 50, 2).heights).toEqual([0, 0])
  })

  it('gives a tiny part one pixel and keeps the whole exact', () => {
    const { heights, gap } = shareHeight([1_000_000, 1, 0, 2], 100, 2)
    expect(heights).toEqual([94, 1, 0, 1])
    expect(sum(heights) + 2 * gap).toBe(100)
  })

  it('drops the gaps, then the smallest parts, when there is no room', () => {
    expect(shareHeight([5, 4, 3], 3, 2)).toEqual({ heights: [1, 1, 1], gap: 0 })
    expect(shareHeight([1, 9, 5], 2, 2)).toEqual({ heights: [0, 1, 1], gap: 0 })
  })

  it('always fills the height exactly', () => {
    for (const row of manyRows(200, 10)) {
      for (const height of [1, 2, 7, 13, 40, 242]) {
        const { heights, gap } = shareHeight(row, height, 2)
        const parts = heights.filter((h) => h > 0)
        if (sum(row) === 0) continue
        expect(sum(parts) + gap * (parts.length - 1)).toBe(height)
        expect(parts.every((h) => Number.isInteger(h))).toBe(true)
      }
    }
  })
})

describe('the bars', () => {
  it('stacks the most played game at the bottom and the other games on top', () => {
    const scene = bar(chartData([[3, 2, 1]]))
    const bars = marksOf(scene, 'bar')
    expect(bars.map((b) => b.series)).toEqual(['1', '2', 'other'])
    expect(bars[0]!.y + bars[0]!.height).toBe(scene.plot.bottom)
    expect(bars[1]!.y + bars[1]!.height).toBe(bars[0]!.y - 2)
    expect(bars[2]!.y + bars[2]!.height).toBe(bars[1]!.y - 2)
  })

  it('has a top at the sum of the stack', () => {
    const data = chartData(manyRows(30, 10))
    const scene = bar(data)
    const { plot, axis } = scene
    data.buckets.forEach((bucket, i) => {
      const total = sum(bucket.values) + bucket.other
      const bars = marksOf(scene, 'bar').filter((b) => b.bucket === i)
      const top = Math.min(...bars.map((b) => b.y))
      const wanted = plot.bottom - (total / axis.max) * (plot.bottom - plot.top)
      expect(Math.abs(top - wanted)).toBeLessThanOrEqual(0.5)
    })
  })

  it('shows a minute among a hundred hours', () => {
    const bars = marksOf(
      bar(
        chartData([
          [100, 0],
          [1 / 60, 0],
        ]),
      ),
      'bar',
    )
    expect(bars[1]).toMatchObject({ bucket: 1, height: 1, solid: true })
  })

  it('draws nothing for an empty bucket, which still has its column', () => {
    const scene = bar(
      chartData([
        [1, 0],
        [0, 0],
        [2, 0],
      ]),
    )
    expect(marksOf(scene, 'bar').map((b) => b.bucket)).toEqual([0, 2])
    expect(scene.columns).toHaveLength(3)
  })

  it('keeps one bucket in the middle, and not wide', () => {
    const scene = bar(chartData([[2, 1]]))
    const { x, width } = marksOf(scene, 'bar')[0]!
    expect(width).toBe(44)
    expect(x + width / 2).toBeCloseTo((scene.plot.left + scene.plot.right) / 2, -0.5)
  })
})

describe('the lines', () => {
  const data = chartData([
    [5, 3, 0],
    [0, 3, 1],
    [0, 0, 0],
    [0, 0, 0],
    [2, 0, 1],
  ])

  it('has one line for each series, the most played on top, on an axis of single times', () => {
    const scene = line(data)
    expect(marksOf(scene, 'line').map((l) => l.series)).toEqual(['other', '2', '1'])
    expect(scene.axis.max).toBe(6 * HOUR)
    expect(bar(data).axis.max).toBe(8 * HOUR)
  })

  it('leaves out the pieces that would lie on the zero line', () => {
    const first = marksOf(line(data), 'line').find((l) => l.series === '1')!
    expect(first.outline.map(([kind]) => kind)).toEqual(['M', 'L', 'M', 'L'])
  })

  it('has a marker on each played point where there is room, and none at zero', () => {
    const markers = marksOf(line(data), 'marker')
    expect(markers.filter((m) => m.series === '1').map((m) => m.bucket)).toEqual([4, 0])
  })

  it('shows markers and no line for one bucket', () => {
    const scene = line(chartData([[5, 3, 1]]))
    expect(marksOf(scene, 'line')).toEqual([])
    expect(marksOf(scene, 'marker').map((m) => m.series)).toEqual(['other', '2', '1'])
  })

  it('gives every series at least one marker, however many buckets there are', () => {
    for (const count of [2, 31, 92, 400]) {
      for (const width of [280, 1400]) {
        const scene = line(chartData(manyRows(count, 10)), width)
        const marked = new Set(marksOf(scene, 'marker').map((m) => m.series))
        expect(marked.size).toBe(scene.series.length)
      }
    }
  })
})

describe('every size', () => {
  // One list of problems, because a call of `expect` for each of the marks would be slow.
  it.each(['bar', 'line'] as const)('keeps every mark inside the chart (%s)', (type) => {
    const problems: string[] = []
    for (const width of [280, 361, 720, 1400]) {
      for (const count of [1, 2, 7, 31, 92, 240, 400]) {
        for (const games of [1, 10]) {
          const data = chartData(manyRows(count, games), { unit: count > 92 ? 'month' : 'day' })
          const scene = chartScene(data, { type, width })
          const { left, right, top, bottom } = scene.plot
          expect(scene.width).toBe(width)
          for (const mark of scene.marks) {
            const box =
              mark.kind === 'bar'
                ? [mark.x, mark.y, mark.x + mark.width, mark.y + mark.height]
                : mark.kind === 'marker'
                  ? [mark.x, mark.y, mark.x, mark.y]
                  : [left, top, right, bottom]
            const [x1, y1, x2, y2] = box as [number, number, number, number]
            // Touching bars of one pixel can end in the pixel after the plot.
            const inside = x1 >= left && x2 <= right + 1 && y1 >= top && y2 <= bottom
            const drawn = 'outline' in mark ? mark.outline.flatMap(([, ...n]) => n) : []
            const thin = mark.kind === 'bar' && (mark.width < 1 || mark.height < 1)
            if (!inside || thin || !drawn.every(Number.isFinite)) {
              problems.push(`${width} px, ${count} buckets, ${JSON.stringify(mark)}`)
            }
          }
        }
      }
    }
    expect(problems).toEqual([])
  })

  it('draws the axes of a range with no playtime and of no range', () => {
    for (const type of ['bar', 'line'] as const) {
      for (const data of [
        chartData([
          [0, 0],
          [0, 0],
        ]),
        chartData([]),
      ]) {
        const scene = chartScene(data, { type, width: 300 })
        expect(scene.series).toEqual([])
        expect(scene.axis.ticks).toHaveLength(5)
        expect(marksOf(scene, 'bar')).toEqual([])
      }
    }
  })

  it('has a taller chart on a wide page', () => {
    expect([300, 700, 1200].map((width) => bar(chartData([[1, 0]]), width).height)).toEqual([
      240, 280, 320,
    ])
  })
})

describe('the legend', () => {
  it('has as many columns as fit', () => {
    expect(legendCells(3, 300).map((c) => c.x)).toEqual([0, 0, 0])
    expect(legendCells(3, 300).map((c) => c.y)).toEqual([0, 24, 48])
    const wide = legendCells(5, 900)
    expect(new Set(wide.map((c) => c.y)).size).toBe(2)
    expect(wide[3]!.x + wide[3]!.width).toBeCloseTo(900)
    expect(wide[0]!.width).toBeGreaterThanOrEqual(LEGEND.minCell)
    expect(legendCells(0, 900)).toEqual([])
  })

  it('shows a piece of a bar, or the line with its marker', () => {
    expect(legendKey('bar', '3').map((m) => m.kind)).toEqual(['bar'])
    expect(legendKey('line', '3').map((m) => m.kind)).toEqual(['line', 'marker'])
  })

  it('has a shape of its own for every line', () => {
    const shapes = SERIES_NAMES.map((name) => pathData(markerOutline(name, 0, 0, 10)))
    expect(new Set(shapes).size).toBe(11)
  })
})

describe('the tooltips', () => {
  const { series } = bar(chartData([[2, 0, 0.5]], { names: ['Hades', 'Doom'] }))
  it('names the game, the time and the dates of a mark', () => {
    expect(markTitle(series[0]!, 0, 'Mon 14 Dec 2026')).toBe('Hades: 2 h 0 m\nMon 14 Dec 2026')
  })
  it('lists the games of a column', () => {
    expect(columnTitle(series, 0, 'Mon 14 Dec 2026')).toBe(
      'Mon 14 Dec 2026: 2 h 30 m\nHades: 2 h 0 m\nOther games: 30 m',
    )
  })
})
