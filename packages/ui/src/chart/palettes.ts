// The palettes of the chart (ADR 0099 § 3, § 4): the two built-in ones, the check of a list of colors, the custom
// properties that carry the colors to the page, and the warnings for the user's own colors.
import { formatHexColor, parseHexColor, type Rgba } from '../theme/color.ts'
import type { Theme } from '../theme/parse.ts'
import { colorDistance, edgeColor, isPaletteColor, VISIONS, type Vision } from './color.ts'
import builtin from './palettes.json'

/** The games that get a color of their own. The rest are "Other games". */
export const PALETTE_SIZE = 10

export interface ChartPalette {
  /** A UUID. The built-in ones never change theirs. */
  id: string
  name: string
  /** `PALETTE_SIZE` colors as `#RRGGBB`. The first one belongs to the most played game. */
  colors: readonly string[]
}

/** The read-only palettes, from palettes.json, which the core embeds too. */
export const BUILTIN_PALETTES: readonly ChartPalette[] = builtin.palettes
/** Pastel, the owner's choice (ADR 0097). */
export const DEFAULT_PALETTE: ChartPalette = BUILTIN_PALETTES.find(
  ({ id }) => id === builtin.default,
)!

/** The grey of "Other games". It belongs to the chart, not to a palette, and is apart from both of them. */
export const OTHER_COLOR = '#8A8E9C'

/** Whether a value is the color list of a palette: exactly ten colors, each `#RRGGBB`. */
export function isPaletteColors(value: unknown): value is readonly string[] {
  return Array.isArray(value) && value.length === PALETTE_SIZE && value.every(isPaletteColor)
}

/** What a series is called in the custom properties and the classes: `1` to `10`, and `other`. */
export const SERIES_NAMES = [
  ...(['1', '2', '3', '4', '5', '6', '7', '8', '9', '10'] as const),
  'other',
] as const
export type SeriesName = (typeof SERIES_NAMES)[number]

export const fillVar = (series: SeriesName): `--${string}` => `--chart-${series}`
export const edgeVar = (series: SeriesName): `--${string}` => `--chart-edge-${series}`

/**
 * The custom properties of a palette on a panel of the color `surface`: `--chart-1` to `--chart-10` and
 * `--chart-other`, and for each the derived edge (`--chart-edge-1` …). A list that is no palette gives the default
 * one, and every value is built from parsed numbers, so no text from outside reaches CSS.
 */
export function chartCssVars(
  colors: readonly string[],
  surface: string,
): (readonly [name: `--${string}`, value: string])[] {
  const checked = isPaletteColors(colors) ? colors : DEFAULT_PALETTE.colors
  const fills = [...checked, OTHER_COLOR].map((color) => formatHexColor(parseHexColor(color)!))
  return SERIES_NAMES.flatMap((series, i) => [
    [fillVar(series), fills[i]!] as const,
    [edgeVar(series), edgeColor(fills[i]!, surface)] as const,
  ])
}

const WHITE: Rgba = { r: 255, g: 255, b: 255, a: 255 }

/** A translucent color as it shows on an opaque one. */
function over(top: Rgba, below: Rgba): Rgba {
  const mix = (t: number, b: number): number => Math.round((t * top.a + b * (255 - top.a)) / 255)
  return { r: mix(top.r, below.r), g: mix(top.g, below.g), b: mix(top.b, below.b), a: 255 }
}

/** The color that a panel shows: a theme may give `surface` an alpha, and then the page is seen through it. */
export function panelColor(surface: unknown, background: unknown): string {
  const page = over(parseHexColor(background) ?? WHITE, WHITE)
  return formatHexColor(over(parseHexColor(surface) ?? page, page))
}

/** The panel's color from the custom properties that the theme engine wrote. */
export function panelColorOf(element: Element): string {
  const style = getComputedStyle(element)
  const read = (name: string): string => style.getPropertyValue(name).trim()
  return panelColor(read('--color-surface'), read('--color-background'))
}

interface LivePalette {
  dispose: () => void
}
const live = new WeakMap<HTMLElement, LivePalette>()

/**
 * Writes the palette onto `target`, where `applyTheme` writes the theme, and writes the edges again whenever the theme
 * there changes: they depend on the panel's color. Call it again for another palette; it replaces the earlier one.
 * Returns a function that stops following the theme and leaves the properties. Another element than the root, such as
 * the box of a preview, follows the theme of the root too.
 */
export function applyChartPalette(
  colors: readonly string[],
  target: HTMLElement = document.documentElement,
): () => void {
  live.get(target)?.dispose()

  let surface: string | null = null
  const write = (): void => {
    const now = panelColorOf(target)
    // Writing changes the `style` attribute, which calls the observer again. The same panel ends it there.
    if (now === surface) return
    surface = now
    for (const [name, value] of chartCssVars(colors, now)) target.style.setProperty(name, value)
  }
  write()
  // The theme engine sets its properties on the same element. The observer runs before the next paint, so the page
  // never shows the edges of the old theme.
  const observer = new MutationObserver(write)
  const options = { attributes: true, attributeFilter: ['style'] }
  observer.observe(target, options)
  const root = target.ownerDocument.documentElement
  if (target !== root) observer.observe(root, options)

  const handle: LivePalette = {
    dispose: () => {
      observer.disconnect()
      if (live.get(target) === handle) live.delete(target)
    },
  }
  live.set(target, handle)
  return handle.dispose
}

/**
 * The distances under which a color gives a warning (OKLab, see color.ts). A color is hard to tell from the panel
 * under `PANEL`, and two colors are hard to tell apart under `PAIR`, or under `PAIR_CVD` for people with a color
 * vision deficiency. The built-in palettes stay well above all three (palettes.test.ts).
 */
export const WARN_PANEL_DISTANCE = 0.08
export const WARN_PAIR_DISTANCE = 0.06
export const WARN_PAIR_DISTANCE_CVD = 0.04

export type PaletteWarning =
  /** The fill of the color at `index` is hard to tell from the panel of the theme. */
  | { kind: 'panel'; index: number }
  /**
   * The colors at `index` and `other` (the higher index) are hard to tell apart: for everyone (`normal`), or only for
   * people with the named color vision deficiencies.
   */
  | { kind: 'pair'; index: number; other: number; visions: Vision[] }

/** The warnings for a palette on a theme. They never block a change (ADR 0096). A text that is no color is skipped. */
export function paletteWarnings(
  colors: readonly string[],
  theme: { colors: Pick<Theme['colors'], 'surface' | 'background'> },
): PaletteWarning[] {
  const panel = panelColor(theme.colors.surface, theme.colors.background)
  const warnings: PaletteWarning[] = []
  colors.forEach((color, index) => {
    if (!isPaletteColor(color)) return
    if (colorDistance(color, panel) < WARN_PANEL_DISTANCE) warnings.push({ kind: 'panel', index })
    for (let other = index + 1; other < colors.length; other += 1) {
      const second = colors[other]
      if (!isPaletteColor(second)) continue
      const visions = VISIONS.filter(
        (vision) =>
          colorDistance(color, second, vision) <
          (vision === 'normal' ? WARN_PAIR_DISTANCE : WARN_PAIR_DISTANCE_CVD),
      )
      if (visions.length > 0) warnings.push({ kind: 'pair', index, other, visions })
    }
  })
  return warnings
}
