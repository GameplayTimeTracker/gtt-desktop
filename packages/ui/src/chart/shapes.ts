// The outlines of the marks. The SVG and the canvas both draw these steps, so a shape cannot differ between the screen
// and the picture (ADR 0099 § 5).
import type { SeriesName } from './palettes.ts'

/** A step of an outline: move, line, cubic curve, close. */
export type Step =
  | readonly ['M' | 'L', x: number, y: number]
  | readonly ['C', x1: number, y1: number, x2: number, y2: number, x: number, y: number]
  | readonly ['Z']

const round = (value: number): number => Math.round(value * 100) / 100

/** The outline as the `d` of an SVG path. */
export const pathData = (steps: readonly Step[]): string =>
  steps.map(([kind, ...numbers]) => kind + numbers.map((n) => round(n)).join(' ')).join('')

/** How far the control points of a quarter circle are from its ends, as a part of the radius. */
const ARC = 0.5523

/** A rectangle whose upper corners are round: the end of a bar. Its foot stays square, on the part below. */
export function barOutline(
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): Step[] {
  const r = Math.max(0, Math.min(radius, width / 2, height))
  const [right, bottom] = [x + width, y + height]
  if (r === 0) return [['M', x, bottom], ['L', x, y], ['L', right, y], ['L', right, bottom], ['Z']]
  const c = r * (1 - ARC)
  return [
    ['M', x, bottom],
    ['L', x, y + r],
    ['C', x, y + c, x + c, y, x + r, y],
    ['L', right - r, y],
    ['C', right - c, y, right, y + c, right, y + r],
    ['L', right, bottom],
    ['Z'],
  ]
}

function circle(x: number, y: number, r: number): Step[] {
  const c = r * ARC
  return [
    ['M', x + r, y],
    ['C', x + r, y + c, x + c, y + r, x, y + r],
    ['C', x - c, y + r, x - r, y + c, x - r, y],
    ['C', x - r, y - c, x - c, y - r, x, y - r],
    ['C', x + c, y - r, x + r, y - c, x + r, y],
    ['Z'],
  ]
}

type Point = readonly [number, number]

const turned = (points: readonly Point[], degrees: number): Point[] => {
  const angle = (degrees * Math.PI) / 180
  return points.map(([x, y]) => [
    x * Math.cos(angle) - y * Math.sin(angle),
    x * Math.sin(angle) + y * Math.cos(angle),
  ])
}

const PLUS_ARM = 0.36
const PLUS: readonly Point[] = [
  [-PLUS_ARM, -1.1],
  [PLUS_ARM, -1.1],
  [PLUS_ARM, -PLUS_ARM],
  [1.1, -PLUS_ARM],
  [1.1, PLUS_ARM],
  [PLUS_ARM, PLUS_ARM],
  [PLUS_ARM, 1.1],
  [-PLUS_ARM, 1.1],
  [-PLUS_ARM, PLUS_ARM],
  [-1.1, PLUS_ARM],
  [-1.1, -PLUS_ARM],
  [-PLUS_ARM, -PLUS_ARM],
]
const TRIANGLE: readonly Point[] = [
  [0, -1.15],
  [1.1, 0.8],
  [-1.1, 0.8],
]
const STAR: readonly Point[] = Array.from({ length: 10 }, (_, i): Point => {
  const r = i % 2 === 0 ? 1.3 : 0.58
  const angle = ((i * 36 - 90) * Math.PI) / 180
  return [r * Math.cos(angle), r * Math.sin(angle)]
})

/** The marker of each series, in units of its radius. They are the cue that does not need color (ADR 0099 § 2). */
const MARKERS: Record<SeriesName, 'circle' | 'ring' | readonly Point[]> = {
  '1': 'circle',
  '2': [
    [-0.9, -0.9],
    [0.9, -0.9],
    [0.9, 0.9],
    [-0.9, 0.9],
  ],
  '3': TRIANGLE,
  '4': [
    [0, -1.3],
    [1.1, 0],
    [0, 1.3],
    [-1.1, 0],
  ],
  '5': PLUS,
  '6': turned(TRIANGLE, 180),
  '7': STAR,
  '8': turned(PLUS, 45),
  // An hourglass and a flat bar.
  '9': [
    [-1, -1.1],
    [1, -1.1],
    [0.25, 0],
    [1, 1.1],
    [-1, 1.1],
    [-0.25, 0],
  ],
  '10': [
    [-1.35, -0.55],
    [1.35, -0.55],
    [1.35, 0.55],
    [-1.35, 0.55],
  ],
  other: 'ring',
}

/** The outline of a series' marker around (`x`, `y`). A ring has a second circle, which is its hole. */
export function markerOutline(series: SeriesName, x: number, y: number, radius: number): Step[] {
  const shape = MARKERS[series]
  if (shape === 'circle') return circle(x, y, radius)
  if (shape === 'ring') return [...circle(x, y, radius), ...circle(x, y, radius * 0.45)]
  return [
    ...shape.map(([dx, dy], i): Step => [i === 0 ? 'M' : 'L', x + dx * radius, y + dy * radius]),
    ['Z'],
  ]
}
