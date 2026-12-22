import { afterEach, describe, expect, it, vi } from 'vitest'
import { applyTheme, DARK_THEME } from '../theme/index.ts'
import type { ChartData, ChartType } from './data.ts'
import { paintMarks, type ChartColors, type PaintContext } from './paint.ts'
import { applyChartPalette, DEFAULT_PALETTE, SERIES_NAMES, type SeriesName } from './palettes.ts'
import {
  cutText,
  layoutPicture,
  paintPicture,
  PICTURE,
  pictureScale,
  readChartColors,
  renderChartPng,
  wrapText,
} from './png.ts'
import { chartScene, type SceneMark } from './scene.ts'
import { chartData, manyRows } from './testData.ts'

const bySeries = (prefix: string) =>
  Object.fromEntries(SERIES_NAMES.map((name) => [name, `${prefix}-${name}`])) as Record<
    SeriesName,
    string
  >
/** Words instead of colors, so a test sees which role was painted. */
const COLORS: ChartColors = {
  panel: 'panel',
  text: 'text',
  muted: 'muted',
  grid: 'grid',
  fill: bySeries('fill'),
  edge: bySeries('edge'),
}

interface Painted {
  what: 'fill' | 'stroke' | 'text' | 'rect'
  color: string
  /** The path that was painted, or the text. */
  shape: string
  width: number
  font: string
}

/** A 2D context that only writes down what is painted, with the colors at that moment. */
function recorder() {
  const painted: Painted[] = []
  let path = ''
  const step =
    (kind: string) =>
    (...numbers: number[]) => {
      path += `${kind}${numbers.join(' ')} `
    }
  const ctx = {
    fillStyle: '',
    strokeStyle: '',
    lineWidth: 0,
    lineJoin: 'miter',
    lineCap: 'butt',
    font: '',
    textAlign: 'left',
    textBaseline: 'alphabetic',
    beginPath: () => (path = ''),
    moveTo: step('M'),
    lineTo: step('L'),
    bezierCurveTo: step('C'),
    closePath: step('Z'),
    save: () => {},
    restore: () => {},
    translate: () => {},
    measureText: (text: string) => ({ width: text.length * 7 }),
    fill: () => record('fill', ctx.fillStyle, path),
    stroke: () => record('stroke', ctx.strokeStyle, path),
    fillRect: (...box: number[]) => record('rect', ctx.fillStyle, box.join(' ')),
    fillText: (text: string) => record('text', ctx.fillStyle, text),
  }
  function record(what: Painted['what'], color: string, shape: string) {
    painted.push({ what, color, shape, width: ctx.lineWidth, font: ctx.font })
  }
  return { ctx: ctx as unknown as PaintContext, painted }
}

const pathOf = (outline: readonly (readonly [string, ...number[]])[]) =>
  outline.map(([kind, ...numbers]) => `${kind}${numbers.join(' ')} `).join('')

/** What the painter must do for a mark, in this order. */
function expected(mark: SceneMark): Partial<Painted>[] {
  if (mark.kind === 'text') {
    return [{ what: 'text', shape: mark.text, color: mark.role === 'today' ? 'text' : 'muted' }]
  }
  if (mark.kind === 'rule') {
    const shape = `M${mark.x1} ${mark.y1} L${mark.x2} ${mark.y2} `
    return [{ what: 'stroke', shape, width: 1, color: mark.role === 'grid' ? 'grid' : 'muted' }]
  }
  const shape = pathOf(mark.outline)
  const [fill, edge] = [`fill-${mark.series}`, `edge-${mark.series}`]
  if (mark.kind === 'line') return [{ what: 'stroke', shape, color: edge, width: mark.width }]
  if (mark.kind === 'marker') {
    return [
      { what: 'stroke', shape, color: 'panel' },
      { what: 'fill', shape, color: 'panel' },
      { what: 'fill', shape, color: fill },
      { what: 'stroke', shape, color: edge },
    ]
  }
  if (mark.solid) return [{ what: 'fill', shape, color: edge }]
  return [
    { what: 'fill', shape, color: fill },
    { what: 'stroke', shape, color: edge },
  ]
}

describe('paintMarks', () => {
  const data = chartData(manyRows(30, 10), { from: '2026-11-01', today: '2026-11-09' })

  it.each(['bar', 'line'] as const)('paints every mark in the color of its role (%s)', (type) => {
    const { marks } = chartScene(data, { type, width: 900 })
    const { ctx, painted } = recorder()
    paintMarks(ctx, marks, COLORS, 'Inter')
    expect(painted).toEqual(marks.flatMap(expected).map((paint) => expect.objectContaining(paint)))
    const fonts = painted.filter((p) => p.what === 'text').map((p) => p.font)
    expect(new Set(fonts)).toEqual(new Set(['400 12px Inter', '600 12px Inter']))
  })
})

const measure = (text: string) => text.length * 7

const layout = (data: ChartData, width = 900, type: ChartType = 'bar') =>
  layoutPicture(data, { type, width, locale: 'en-US' }, measure)

describe('the picture', () => {
  const data = chartData([[3, 2, 1]], { names: ['Hades', 'A very long name '.repeat(9).trim()] })

  it('has the scene of the page, in the same width', () => {
    const picture = layout(data)
    expect(picture.scene).toEqual(chartScene(data, { type: 'bar', width: 900, locale: 'en-US' }))
    expect(picture.width).toBe(900 + 2 * PICTURE.padding)
  })

  it('has the range and the total as its title, in lines that fit', () => {
    expect(layout(data).title.map((l) => l.text)).toEqual([
      'Playtime per day, 14 December 2026: 6 h 0 m',
    ])
    const lines = layout(data, 280).title
    expect(lines.length).toBeGreaterThan(1)
    expect(lines.every((l) => measure(l.text) <= 280)).toBe(true)
  })

  it('paints the panel, the title, the names and the times', () => {
    const { ctx, painted } = recorder()
    const picture = layout(data)
    paintPicture(ctx, picture, COLORS, 'Inter')
    expect(painted[0]).toMatchObject({
      what: 'rect',
      color: 'panel',
      shape: `0 0 ${picture.width} ${picture.height}`,
    })
    const texts = painted.filter((p) => p.what === 'text')
    expect(texts[0]).toMatchObject({ color: 'text', font: '600 16px Inter' })
    expect(texts).toContainEqual(expect.objectContaining({ shape: 'Hades', color: 'text' }))
    expect(texts).toContainEqual(expect.objectContaining({ shape: '3 h 0 m', color: 'muted' }))
    expect(texts).toContainEqual(expect.objectContaining({ shape: 'Other games' }))
  })

  it('cuts a long name and leaves the time whole, inside the box', () => {
    const picture = layout(data)
    const long = picture.legend[1]!
    expect(long.name).toMatch(/^A very long.*…$/)
    expect(long.timeX + measure(long.time)).toBeLessThanOrEqual(picture.legend[2]!.x)
  })

  it('has at most 8192 pixels a side', () => {
    expect(pictureScale(1440, 600)).toBe(2)
    expect(Math.floor(9000 * pictureScale(9000, 600))).toBeLessThanOrEqual(8192)
    expect(Math.floor(9000 * pictureScale(300, 9000))).toBeLessThanOrEqual(8192)
  })
})

const countChars = (text: string) => Array.from(text).length

describe('cutText and wrapText', () => {
  it('cuts between characters', () => {
    expect(cutText('Hades', 5, countChars)).toBe('Hades')
    expect(cutText('Hades II', 6, countChars)).toBe('Hades…')
    expect(cutText('🎮🎮🎮', 2, countChars)).toBe('🎮…')
    expect(cutText('Hades', 0, countChars)).toBe('…')
  })
  it('breaks at spaces, and keeps a word that is too long whole', () => {
    expect(wrapText('one two three', 7, countChars)).toEqual(['one two', 'three'])
    expect(wrapText('incomprehensible', 7, countChars)).toEqual(['incomprehensible'])
  })
})

const setFonts = (faces: unknown[]) =>
  Object.defineProperty(document, 'fonts', {
    configurable: true,
    value: { load: async () => faces, check: () => true },
  })

describe('renderChartPng', () => {
  const stops: (() => void)[] = []
  const root = document.documentElement
  afterEach(() => {
    for (const stop of stops.splice(0)) stop()
    root.removeAttribute('style')
    vi.restoreAllMocks()
    Reflect.deleteProperty(document, 'fonts')
  })
  const data = chartData([[3, 2, 1]])

  function page(blob: Blob | null) {
    stops.push(applyTheme(DARK_THEME), applyChartPalette(DEFAULT_PALETTE.colors))
    const { ctx, painted } = recorder()
    const scale = vi.fn<(x: number, y: number) => void>()
    const sizes: number[] = []
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(
      Object.assign(ctx, { scale }) as never,
    )
    vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation(function (
      this: HTMLCanvasElement,
      done,
    ) {
      sizes.push(this.width, this.height)
      done(blob)
    })
    return { painted, scale, sizes }
  }

  it('gives the bytes of the canvas at twice the size, in the colors of the page', async () => {
    setFonts([{}])
    const bytes = new Uint8Array([137, 80, 78, 71])
    const blob = new Blob([bytes], { type: 'image/png' })
    // jsdom's Blob has no arrayBuffer.
    blob.arrayBuffer ??= async () => bytes.buffer
    const { painted, scale, sizes } = page(blob)
    expect(await renderChartPng(data, { type: 'bar', width: 600 })).toEqual(bytes)
    expect(sizes[0]).toBe(1280)
    expect(scale).toHaveBeenCalledWith(2, 2)
    expect(painted[0]).toMatchObject({ what: 'rect', color: '#1c1f2b' })
    expect(painted.some((p) => p.what === 'fill' && p.color === '#66bdfd')).toBe(true)
  })

  it('fails when the font does not load, instead of drawing with another one', async () => {
    setFonts([])
    page(null)
    await expect(renderChartPng(data, { type: 'bar', width: 600 })).rejects.toThrow(/font/)
  })

  it('fails when the canvas gives no picture', async () => {
    setFonts([{}])
    page(null)
    await expect(renderChartPng(data, { type: 'bar', width: 600 })).rejects.toThrow(/no PNG/)
  })

  it('fails on a page with no palette', () => {
    stops.push(applyTheme(DARK_THEME))
    expect(() => readChartColors()).toThrow(/--chart-1/)
  })
})
