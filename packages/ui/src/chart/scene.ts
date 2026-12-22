// The scene of the chart (ADR 0099 § 1): a list of marks with their places, each with a role instead of a color. The
// component draws it as SVG and paint.ts on a canvas, so the page and the saved picture are the same chart. Pure: no
// DOM, no clock and no theme.
import { estimateTextWidth, niceAxis, xLabels, type Axis } from './axis.ts'
import {
  formatPlaytime,
  seriesOf,
  type ChartData,
  type ChartSeries,
  type ChartType,
} from './data.ts'
import type { SeriesName } from './palettes.ts'
import { barOutline, markerOutline, type Step } from './shapes.ts'

/** The size of the axis labels in pixels. The component's style block has the same number. */
export const LABEL_SIZE = 12

export type SceneMark =
  /** A grid line or the zero line. */
  | { kind: 'rule'; role: 'grid' | 'axis'; x1: number; y1: number; x2: number; y2: number }
  /** An axis label. `today` is the label of the current day. */
  | {
      kind: 'text'
      role: 'label' | 'today'
      x: number
      /** The baseline. */
      y: number
      anchor: 'middle' | 'end'
      text: string
    }
  /** The part of a bar that belongs to one series. */
  | {
      kind: 'bar'
      series: SeriesName
      bucket: number
      x: number
      y: number
      width: number
      height: number
      /** Too thin for an edge and a fill: all of it has the color of the edge, which can be seen on the panel. */
      solid: boolean
      outline: Step[]
    }
  /** The line of a series, in pieces: it is not drawn where it would lie on the zero line. */
  | { kind: 'line'; series: SeriesName; outline: Step[]; width: number }
  | { kind: 'marker'; series: SeriesName; bucket: number; x: number; y: number; outline: Step[] }

/** An area that shows a tooltip and draws nothing. */
export interface SceneColumn {
  bucket: number
  x: number
  width: number
}
export interface ScenePoint {
  series: SeriesName
  bucket: number
  x: number
  y: number
  radius: number
}

export interface ChartScene {
  type: ChartType
  width: number
  height: number
  plot: { left: number; top: number; right: number; bottom: number }
  axis: Axis
  series: ChartSeries[]
  /** In the order in which they are painted. */
  marks: SceneMark[]
  /** One for each bucket, over the whole height of the plot. */
  columns: SceneColumn[]
  /** One for each point of a line chart that has a time, where there is room to point at it. */
  points: ScenePoint[]
}

const TOP = 10
const RIGHT = 8
const BOTTOM = 28
/** From the plot to the hour labels, and from the zero line to the baseline of the dates. */
const Y_LABEL_GAP = 10
const X_LABEL_DROP = 20
const TICK = 4

/** The height of the chart: a wide one is taller, so its bars keep a good shape. */
export const chartHeight = (width: number): number => (width < 480 ? 240 : width < 900 ? 280 : 320)

const BAR_MAX_WIDTH = 44
const BAR_FILL = 0.72
const BAR_RADIUS = 4
/** From this width up a bar has an edge and a fill. */
const EDGED_FROM = 4
/** From this height up a part of a bar has an edge and a fill. */
const EDGED_HEIGHT_FROM = 3

export const MARKER_RADIUS = 4.5
/** The distance of the markers of a line whose points are close together. More lines have fewer markers each. */
const markerGap = (lines: number): number => 48 + 8 * lines
/** A marker lower than this, in pixels, would lie on the zero line. */
const MARKER_FLOOR = 6
/** Markers of different lines closer than this would hide each other. */
const MARKER_CLEAR = 11
/** Where the points are closer than this, only the column has a tooltip. */
const POINT_FROM = 8

const round = (value: number): number => Math.round(value * 100) / 100

/**
 * Shares `height` whole pixels among the parts of a bar, in proportion to their times, with at least one pixel for
 * each and `gap` pixels between two. The bar as a whole is exact; only a part that would be thinner than a pixel is
 * drawn thicker. When there is no room for all, the gaps go first, then the smallest parts. Returns the heights and the gap.
 */
export function shareHeight(
  times: readonly number[],
  height: number,
  wantedGap: number,
): { heights: number[]; gap: number } {
  const heights = times.map(() => 0)
  let parts = times.map((time, i) => ({ time, i })).filter(({ time }) => time > 0)
  if (parts.length === 0 || height < 1) return { heights, gap: 0 }
  let gap = wantedGap
  // A part and its gap: a stack that is half gaps shows no colors.
  while (gap > 0 && height < parts.length * (1 + gap) + gap) gap -= 1
  if (height < parts.length) {
    const kept = new Set(
      parts
        .toSorted((a, b) => b.time - a.time || a.i - b.i)
        .slice(0, height)
        .map(({ i }) => i),
    )
    parts = parts.filter(({ i }) => kept.has(i))
  }
  const room = height - gap * (parts.length - 1)

  // The parts under one pixel get one, and the others share the rest.
  let open = parts
  let left = room
  for (;;) {
    const sum = open.reduce((total, { time }) => total + time, 0)
    const thin = open.filter(({ time }) => (time / sum) * left < 1)
    if (thin.length === 0 || thin.length === open.length) break
    for (const { i } of thin) heights[i] = 1
    left -= thin.length
    open = open.filter((part) => !thin.includes(part))
  }
  // Whole pixels that add up: each part ends at the rounded place of its end.
  const sum = open.reduce((total, { time }) => total + time, 0)
  let [before, placed] = [0, 0]
  for (const { time, i } of open) {
    before += time
    const end = Math.round((before / sum) * left)
    heights[i] = Math.max(1, end - placed)
    placed = end
  }
  // The one-pixel minimum can take a pixel too many. The tallest part gives it back.
  let extra = heights.reduce((total, h) => total + h, 0) - room
  while (extra > 0) {
    heights[heights.indexOf(Math.max(...heights))]! -= 1
    extra -= 1
  }
  return { heights, gap }
}

/** Where the bar of a bucket is inside its slot, in whole pixels, so that its edges are sharp. */
function barPlace(slotX: number, slot: number): { x: number; width: number } {
  if (slot < 3) {
    // No room for a space between two bars: they touch, and each has at least one pixel.
    const x = Math.floor(slotX)
    return { x, width: Math.max(1, Math.floor(slotX + slot) - x) }
  }
  const width =
    slot < 8 ? Math.floor(slot) - 1 : Math.min(BAR_MAX_WIDTH, Math.round(slot * BAR_FILL))
  return { x: Math.round(slotX + (slot - width) / 2), width }
}

function barMarks(
  series: readonly ChartSeries[],
  columns: readonly SceneColumn[],
  slot: number,
  max: number,
  plot: ChartScene['plot'],
): SceneMark[] {
  const plotHeight = plot.bottom - plot.top
  return columns.flatMap(({ bucket }) => {
    const times = series.map((s) => s.values[bucket]!)
    const total = times.reduce((a, b) => a + b, 0)
    if (total === 0) return []
    const { x, width } = barPlace(plot.left + bucket * slot, slot)
    // A bucket with any playtime shows, one minute in a chart of a hundred hours too.
    const height = Math.max(1, Math.round((total / max) * plotHeight))
    const { heights, gap } = shareHeight(times, height, width >= 8 ? 2 : width >= 3 ? 1 : 0)
    const last = heights.findLastIndex((h) => h > 0)
    let bottom = plot.bottom
    return series.flatMap(({ name }, i): SceneMark[] => {
      const h = heights[i]!
      if (h === 0) return []
      const y = bottom - h
      bottom = y - gap
      const solid = width < EDGED_FROM || h < EDGED_HEIGHT_FROM
      const radius = i === last && width >= 8 ? BAR_RADIUS : 0
      // The edge is one pixel wide and lies inside the bar, so its path runs through the middle of that pixel.
      const inset = solid ? 0 : 0.5
      return [
        {
          kind: 'bar',
          series: name,
          bucket,
          x,
          y,
          width,
          height: h,
          solid,
          outline: barOutline(
            x + inset,
            y + inset,
            width - 2 * inset,
            h - 2 * inset,
            Math.max(0, radius - inset),
          ),
        },
      ]
    })
  })
}

/**
 * The buckets of a series that get a marker, for a chart whose points are close together: its highest points that are
 * free and far enough from each other. Every series has at least one, or the legend's shape would be nowhere.
 */
function markedBuckets(
  values: readonly number[],
  minimumBuckets: number,
  isFree: (bucket: number) => boolean,
): number[] {
  const played = values
    .map((_, i) => i)
    .filter((i) => values[i]! > 0)
    .toSorted((a, b) => values[b]! - values[a]! || a - b)
  const marked: number[] = []
  for (const i of played) {
    if (marked.every((other) => Math.abs(other - i) >= minimumBuckets) && isFree(i)) marked.push(i)
  }
  return marked.length === 0 ? played.slice(0, 1) : marked.toSorted((a, b) => a - b)
}

function lineMarks(
  series: readonly ChartSeries[],
  slot: number,
  zeroY: number,
  placeOf: (bucket: number, value: number) => { x: number; y: number },
): SceneMark[] {
  const everyPoint = slot >= 24 + 4 * series.length
  const markers: { series: SeriesName; bucket: number; x: number; y: number }[] = []
  for (const { name, values } of series) {
    const isFree = (bucket: number): boolean => {
      const { x, y } = placeOf(bucket, values[bucket]!)
      if (zeroY - y < MARKER_FLOOR) return false
      return markers.every((m) => Math.hypot(m.x - x, m.y - y) >= MARKER_CLEAR)
    }
    const buckets = everyPoint
      ? values.map((_, i) => i).filter((i) => values[i]! > 0)
      : markedBuckets(values, markerGap(series.length) / slot, isFree)
    for (const bucket of buckets) {
      markers.push({ series: name, bucket, ...placeOf(bucket, values[bucket]!) })
    }
  }
  const lines = series.flatMap(({ name, values }): SceneMark[] => {
    const outline: Step[] = []
    values.forEach((value, i) => {
      if (i === 0 || (value === 0 && values[i - 1] === 0)) return
      const from = placeOf(i - 1, values[i - 1]!)
      const to = placeOf(i, value)
      const joined = i >= 2 && (values[i - 1]! > 0 || values[i - 2]! > 0)
      if (!joined) outline.push(['M', from.x, from.y])
      outline.push(['L', to.x, to.y])
    })
    if (outline.length === 0) return []
    return [{ kind: 'line', series: name, outline, width: slot < 4 ? 1.5 : 2 }]
  })
  // The most played game is painted last, so its line is on top.
  return [
    ...lines.toReversed(),
    ...markers.toReversed().map((m): SceneMark => {
      return { kind: 'marker', ...m, outline: markerOutline(m.series, m.x, m.y, MARKER_RADIUS) }
    }),
  ]
}

export interface SceneOptions {
  type: ChartType
  /** The width of the chart on the page, in CSS pixels. The scene is drawn in it, not scaled to it. */
  width: number
  height?: number
  /** The locale of the month and day names. The system's when it is missing; for tests. */
  locale?: string
}

/** Where everything of the chart goes. */
export function chartScene(data: ChartData, options: SceneOptions): ChartScene {
  const { type, locale } = options
  const width = Math.max(120, Math.round(options.width))
  const height = options.height ?? chartHeight(width)
  const series = seriesOf(data)
  const count = data.buckets.length

  const highest = data.buckets.reduce((max, _, i) => {
    const times = series.map((s) => s.values[i]!)
    return Math.max(max, type === 'bar' ? times.reduce((a, b) => a + b, 0) : Math.max(0, ...times))
  }, 0)
  const axis = niceAxis(highest)
  const labelWidth = Math.max(...axis.ticks.map((t) => estimateTextWidth(t.label, LABEL_SIZE)))
  const plot = {
    left: Math.ceil(labelWidth) + Y_LABEL_GAP,
    top: TOP,
    right: width - RIGHT,
    bottom: height - BOTTOM,
  }
  const slot = count === 0 ? 0 : (plot.right - plot.left) / count
  const centerOf = (bucket: number): number => plot.left + (bucket + 0.5) * slot
  const yOf = (value: number): number => plot.bottom - (value / axis.max) * (plot.bottom - plot.top)
  const placeOf = (bucket: number, value: number) => ({
    x: round(centerOf(bucket)),
    y: round(yOf(value)),
  })

  const columns = data.buckets.map((_, bucket) => ({
    bucket,
    x: round(plot.left + bucket * slot),
    width: round(slot),
  }))

  const marks: SceneMark[] = []
  // Lines of one pixel lie on the middle of a pixel, so they are sharp.
  for (const tick of axis.ticks) {
    const y = Math.round(yOf(tick.value)) + 0.5
    if (tick.value > 0) {
      marks.push({ kind: 'rule', role: 'grid', x1: plot.left, y1: y, x2: plot.right, y2: y })
    }
    marks.push({
      kind: 'text',
      role: 'label',
      x: plot.left - Y_LABEL_GAP,
      y: y + 3.5,
      anchor: 'end',
      text: tick.label,
    })
  }
  const zero = plot.bottom + 0.5
  const axisMark: SceneMark = {
    kind: 'rule',
    role: 'axis',
    x1: plot.left,
    y1: zero,
    x2: plot.right,
    y2: zero,
  }
  marks.push(axisMark)
  marks.push(
    ...(type === 'bar'
      ? barMarks(series, columns, slot, axis.max, plot)
      : lineMarks(series, slot, plot.bottom, placeOf)),
  )

  const labels = xLabels(data, centerOf, width, LABEL_SIZE, locale)
  for (const label of labels) {
    // A tick ties the label to its bar where not every bar has one.
    if (labels.length < count) {
      const x = Math.floor(centerOf(label.bucket)) + 0.5
      marks.push({ kind: 'rule', role: 'axis', x1: x, y1: zero, x2: x, y2: zero + TICK })
    }
    marks.push({
      kind: 'text',
      role: label.today && data.unit === 'day' ? 'today' : 'label',
      x: round(label.x),
      y: plot.bottom + X_LABEL_DROP,
      anchor: 'middle',
      text: label.text,
    })
  }

  const points =
    type === 'line' && slot >= POINT_FROM
      ? series.flatMap(({ name, values }) =>
          values.flatMap((value, bucket): ScenePoint[] =>
            value === 0
              ? []
              : [
                  {
                    series: name,
                    bucket,
                    ...placeOf(bucket, value),
                    radius: Math.min(9, round(slot / 2)),
                  },
                ],
          ),
        )
      : []

  return {
    type,
    width,
    height,
    plot,
    axis,
    series,
    marks,
    columns,
    points: points.toReversed(),
  }
}

// The legend. The page draws it as a list with a grid of the same measures (PlaytimeChart.vue), and the picture with
// the places from `legendCells`.

export const LEGEND = {
  /** The text size. */
  size: 13,
  rowHeight: 24,
  /** The narrowest column, and the space between two. */
  minCell: 210,
  gap: 16,
  /** The width of the mark in front of a name, with the space after it, and the space before the time. */
  key: 28,
  timeGap: 8,
}

/** The columns of the legend: what `repeat(auto-fill, minmax(minCell, 1fr))` gives in CSS. */
export function legendCells(
  count: number,
  width: number,
): { x: number; y: number; width: number }[] {
  const { minCell, gap, rowHeight } = LEGEND
  const columns = Math.max(1, Math.floor((width + gap) / (minCell + gap)))
  const cell = (width - gap * (columns - 1)) / columns
  return Array.from({ length: count }, (_, i) => ({
    x: (i % columns) * (cell + gap),
    y: Math.floor(i / columns) * rowHeight,
    width: cell,
  }))
}

/** The size of the mark in front of a legend entry. */
export const KEY_WIDTH = 20
export const KEY_HEIGHT = 14

/** The marks of a legend entry, in a box of `KEY_WIDTH` by `KEY_HEIGHT`: a piece of a bar, or of the line. */
export function legendKey(type: ChartType, series: SeriesName): SceneMark[] {
  if (type === 'bar') {
    const outline: Step[] = roundedSquare(3.5, 1.5, 12, 3)
    return [
      {
        kind: 'bar',
        series,
        bucket: 0,
        x: 3,
        y: 1,
        width: 13,
        height: 13,
        solid: false,
        outline,
      },
    ]
  }
  const [x, y] = [KEY_WIDTH / 2, KEY_HEIGHT / 2]
  return [
    {
      kind: 'line',
      series,
      width: 2,
      outline: [
        ['M', 1, y],
        ['L', KEY_WIDTH - 1, y],
      ],
    },
    {
      kind: 'marker',
      series,
      bucket: 0,
      x,
      y,
      outline: markerOutline(series, x, y, MARKER_RADIUS),
    },
  ]
}

function roundedSquare(x: number, y: number, size: number, r: number): Step[] {
  const [right, bottom] = [x + size, y + size]
  const c = r * 0.4477
  return [
    ['M', x + r, y],
    ['L', right - r, y],
    ['C', right - c, y, right, y + c, right, y + r],
    ['L', right, bottom - r],
    ['C', right, bottom - c, right - c, bottom, right - r, bottom],
    ['L', x + r, bottom],
    ['C', x + c, bottom, x, bottom - c, x, bottom - r],
    ['L', x, y + r],
    ['C', x, y + c, x + c, y, x + r, y],
    ['Z'],
  ]
}

// Tooltips

/** What a bar or a point says: its game, its time and its dates. */
export const markTitle = (series: ChartSeries, bucket: number, dates: string): string =>
  `${series.label}: ${formatPlaytime(series.values[bucket]!)}\n${dates}`

/** What a column says: its dates, their time, and the time of each game that was played. */
export function columnTitle(all: readonly ChartSeries[], bucket: number, dates: string): string {
  const played = all.filter((s) => s.values[bucket]! > 0)
  const total = played.reduce((sum, s) => sum + s.values[bucket]!, 0)
  return [
    `${dates}: ${formatPlaytime(total)}`,
    ...played.map((s) => `${s.label}: ${formatPlaytime(s.values[bucket]!)}`),
  ].join('\n')
}
