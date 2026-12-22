// The chart as a PNG (ADR 0099 § 5): the title, the scene and the legend on a canvas, in the colors and the font that
// the page has at that moment. There is no step from SVG to an image: such an image has no styles and no fonts of the
// page, and not every engine lets a script read it back.
import { formatHexColor, parseHexColor } from '../theme/color.ts'
import { captionOf, formatPlaytime, type ChartData, type ChartType } from './data.ts'
import { fontOf, paintMarks, type ChartColors, type PaintContext } from './paint.ts'
import { edgeVar, fillVar, panelColorOf, SERIES_NAMES, type SeriesName } from './palettes.ts'
import { chartScene, KEY_HEIGHT, LEGEND, legendCells, legendKey, type ChartScene } from './scene.ts'

/** The picture has at most this many pixels a side. The desktop's core refuses more. */
export const MAX_PNG_SIDE = 8192
/** The pixels of the picture for each pixel of the page. */
export const PNG_SCALE = 2

/** The measures of the page's figure (PlaytimeChart.vue), and the space around it. */
export const PICTURE = { padding: 20, gap: 12, titleSize: 16, titleLine: 24 }

export interface ChartPicture {
  width: number
  height: number
  /** The lines of the title, with their baselines. */
  title: { text: string; x: number; y: number }[]
  scene: ChartScene
  sceneX: number
  sceneY: number
  legend: {
    series: SeriesName
    /** The box of the entry. */
    x: number
    y: number
    name: string
    time: string
    /** Where the time starts: after the name, or at the end of the box when the name was cut, as on the page. */
    timeX: number
  }[]
}

type Measure = (text: string, size: number, weight: 400 | 600) => number

/** The part of a text that fits, with an ellipsis when it was cut. Never cuts through a character. */
export function cutText(text: string, width: number, measure: (text: string) => number): string {
  if (measure(text) <= width) return text
  const chars = Array.from(text)
  let [low, high] = [0, chars.length]
  while (low < high) {
    const middle = Math.ceil((low + high) / 2)
    const cut = `${chars.slice(0, middle).join('').trimEnd()}…`
    if (measure(cut) <= width) low = middle
    else high = middle - 1
  }
  return `${chars.slice(0, low).join('').trimEnd()}…`
}

/** A text in lines that fit, broken at the spaces, as the page breaks its caption. */
export function wrapText(text: string, width: number, measure: (text: string) => number): string[] {
  const lines: string[] = []
  for (const word of text.split(' ')) {
    const longer = lines.length === 0 ? word : `${lines.at(-1)} ${word}`
    if (lines.length === 0 || measure(longer) > width) lines.push(word)
    else lines[lines.length - 1] = longer
  }
  return lines
}

/** The baseline of a line of Inter text of a size, in the middle of a line box, as a browser places it. */
const baselineIn = (lineHeight: number, size: number): number =>
  Math.round((lineHeight - 1.21 * size) / 2 + 0.969 * size)

/** Where everything of the picture goes. `width` is the width of the chart on the page. */
export function layoutPicture(
  data: ChartData,
  options: { type: ChartType; width: number; locale?: string },
  measure: Measure,
): ChartPicture {
  const { padding, gap, titleSize, titleLine } = PICTURE
  const legendWidth = (text: string): number => measure(text, LEGEND.size, 400)
  const scene = chartScene(data, options)
  const inner = scene.width
  const caption = captionOf(data, scene.series, options.locale)
  const lines = wrapText(caption, inner, (text) => measure(text, titleSize, 600))
  const sceneY = padding + lines.length * titleLine + gap
  const legendY = sceneY + scene.height + gap
  const cells = legendCells(scene.series.length, inner)
  const rows = cells.length === 0 ? 0 : cells.at(-1)!.y + LEGEND.rowHeight
  return {
    width: inner + 2 * padding,
    height: rows === 0 ? sceneY + scene.height + padding : legendY + rows + padding,
    title: lines.map((text, i) => ({
      text,
      x: padding,
      y: padding + i * titleLine + baselineIn(titleLine, titleSize),
    })),
    scene,
    sceneX: padding,
    sceneY,
    legend: scene.series.map((series, i) => {
      const cell = cells[i]!
      const time = formatPlaytime(series.total)
      const room = cell.width - LEGEND.key - LEGEND.timeGap - Math.ceil(legendWidth(time))
      const name = cutText(series.label, room, legendWidth)
      const nameWidth = name === series.label ? legendWidth(name) : room
      return {
        series: series.name,
        x: padding + cell.x,
        y: legendY + cell.y,
        name,
        time,
        timeX: padding + cell.x + LEGEND.key + nameWidth + LEGEND.timeGap,
      }
    }),
  }
}

/** Paints the picture in page pixels. The caller scales the context. */
export function paintPicture(
  ctx: PaintContext,
  picture: ChartPicture,
  colors: ChartColors,
  family: string,
): void {
  ctx.fillStyle = colors.panel
  ctx.fillRect(0, 0, picture.width, picture.height)

  ctx.textAlign = 'left'
  ctx.textBaseline = 'alphabetic'
  ctx.font = fontOf(PICTURE.titleSize, 600, family)
  ctx.fillStyle = colors.text
  for (const { text, x, y } of picture.title) ctx.fillText(text, x, y)

  ctx.save()
  ctx.translate(picture.sceneX, picture.sceneY)
  paintMarks(ctx, picture.scene.marks, colors, family)
  ctx.restore()

  for (const { series, x, y, name, time, timeX } of picture.legend) {
    ctx.save()
    ctx.translate(x, y + (LEGEND.rowHeight - KEY_HEIGHT) / 2)
    paintMarks(ctx, legendKey(picture.scene.type, series), colors, family)
    ctx.restore()
    ctx.font = fontOf(LEGEND.size, 400, family)
    ctx.textAlign = 'left'
    ctx.textBaseline = 'alphabetic'
    const baseline = y + baselineIn(LEGEND.rowHeight, LEGEND.size)
    ctx.fillStyle = colors.text
    ctx.fillText(name, x + LEGEND.key, baseline)
    ctx.fillStyle = colors.muted
    ctx.fillText(time, timeX, baseline)
  }
}

/** The colors that the page has now, from the custom properties that the theme engine and the palette wrote. */
export function readChartColors(element: Element = document.documentElement): ChartColors {
  const style = getComputedStyle(element)
  const read = (name: string): string => {
    const color = parseHexColor(style.getPropertyValue(name).trim())
    if (color === null) throw new ChartPictureError(`The page has no color ${name}`)
    return formatHexColor(color)
  }
  const each = (name: (series: SeriesName) => string): Record<SeriesName, string> =>
    Object.fromEntries(SERIES_NAMES.map((series) => [series, read(name(series))])) as Record<
      SeriesName,
      string
    >
  return {
    panel: panelColorOf(element),
    text: read('--color-text'),
    muted: read('--color-text-muted'),
    grid: read('--color-border'),
    fill: each(fillVar),
    edge: each(edgeVar),
  }
}

/** The picture could not be made. The message is for a log, not for the user. */
export class ChartPictureError extends Error {
  override name = 'ChartPictureError'
}

/** Loads the weights that the picture uses. A canvas does not wait for a font: it would draw with another one. */
async function loadFonts(page: Document, family: string): Promise<void> {
  const fonts = [fontOf(PICTURE.titleSize, 600, family), fontOf(LEGEND.size, 400, family)]
  const loaded = await Promise.all(fonts.map((font) => page.fonts.load(font))).catch(
    (cause: unknown) => {
      throw new ChartPictureError('The font did not load', { cause })
    },
  )
  // An empty answer means that the page declares no such font, so nothing was loaded.
  if (loaded.some((faces) => faces.length === 0) || !fonts.every((font) => page.fonts.check(font)))
    throw new ChartPictureError('The page has no font for the picture')
}

export interface ChartPngOptions {
  type: ChartType
  /** The width of the chart on the page, in CSS pixels. */
  width: number
  locale?: string
  /** An element of the page with the theme's and the palette's custom properties. The root when it is missing. */
  element?: Element
}

/** The bytes of a PNG of the chart, as it looks on the page now. */
export async function renderChartPng(
  data: ChartData,
  options: ChartPngOptions,
): Promise<Uint8Array<ArrayBuffer>> {
  const element = options.element ?? document.documentElement
  const page = element.ownerDocument
  const family = getComputedStyle(page.body).fontFamily || 'Inter, system-ui, sans-serif'
  await loadFonts(page, family)
  const colors = readChartColors(element)

  const canvas = page.createElement('canvas')
  const ctx = canvas.getContext('2d')
  if (ctx === null) throw new ChartPictureError('The canvas has no 2D context')
  const picture = layoutPicture(data, options, (text, size, weight) => {
    ctx.font = fontOf(size, weight, family)
    return ctx.measureText(text).width
  })
  const scale = pictureScale(picture.width, picture.height)
  // This also resets the context, so the scale comes after it.
  canvas.width = Math.floor(picture.width * scale)
  canvas.height = Math.floor(picture.height * scale)
  ctx.scale(scale, scale)
  paintPicture(ctx, picture, colors, family)

  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
  // WebKit keeps the memory of a canvas until it is collected.
  canvas.width = 0
  canvas.height = 0
  if (blob === null || blob.type !== 'image/png') {
    throw new ChartPictureError('The canvas gave no PNG')
  }
  return new Uint8Array(await blob.arrayBuffer())
}

/** Twice the size of the page, or less for a picture that would be too large. */
export const pictureScale = (width: number, height: number): number =>
  Math.min(PNG_SCALE, MAX_PNG_SIDE / Math.max(width, height))
