// The color math of the chart (ADR 0099 § 4): the derived edge of a mark, and how far two colors are apart, also for
// people with a color vision deficiency. Pure functions on `#RRGGBB` colors.
//
// Distances are Euclidean in OKLab (Björn Ottosson, 2020), where 0 is the same color and black to white is 1. About
// 0.02 is the smallest difference that people see between two patches side by side.
import { formatHexColor, parseHexColor, type Rgba } from '../theme/color.ts'
import { contrastRatio } from '../theme/contrast.ts'

/** The only form of a palette color: `#` and six hex digits. No short form, and no alpha. */
const PALETTE_COLOR = /^#[0-9a-fA-F]{6}$/

export function isPaletteColor(value: unknown): value is string {
  return typeof value === 'string' && PALETTE_COLOR.test(value)
}

/** WCAG 1.4.11 asks this of a graphic: an edge, a line, a marker. */
export const MARK_CONTRAST = 3

/** Normal vision, and the three kinds of dichromacy. */
export const VISIONS = ['normal', 'protanopia', 'deuteranopia', 'tritanopia'] as const
export type Vision = (typeof VISIONS)[number]

type Triple = readonly [number, number, number]

function need(color: string): Rgba {
  const rgba = parseHexColor(color)
  if (rgba === null) throw new RangeError('Not a color')
  return rgba
}

const toLinear = (channel: number): number => {
  const c = channel / 255
  return c <= 0.040_45 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4
}

const toChannel = (light: number): number => {
  const c = light <= 0.003_130_8 ? light * 12.92 : 1.055 * light ** (1 / 2.4) - 0.055
  return Math.round(Math.min(1, Math.max(0, c)) * 255)
}

const linearOf = ({ r, g, b }: Rgba): Triple => [toLinear(r), toLinear(g), toLinear(b)]

function oklabOf([r, g, b]: Triple): Triple {
  const l = Math.cbrt(0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b)
  const m = Math.cbrt(0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b)
  const s = Math.cbrt(0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b)
  return [
    0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
    1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
    0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
  ]
}

function linearOfOklab([lightness, a, b]: Triple): Triple {
  const l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b) ** 3
  const m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b) ** 3
  const s = (lightness - 0.089_484_177_5 * a - 1.291_485_548 * b) ** 3
  return [
    4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
    -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
    -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
  ]
}

/**
 * How a color looks to a dichromat, in linear light: the matrices of Machado, Oliveira and Fernandes (2009) at full
 * severity. The one for tritanopia is an approximation, as the authors say.
 */
const SIMULATION: Record<Exclude<Vision, 'normal'>, readonly [Triple, Triple, Triple]> = {
  protanopia: [
    [0.152_286, 1.052_583, -0.204_868],
    [0.114_503, 0.786_281, 0.099_216],
    [-0.003_882, -0.048_116, 1.051_998],
  ],
  deuteranopia: [
    [0.367_322, 0.860_646, -0.227_968],
    [0.280_085, 0.672_501, 0.047_413],
    [-0.011_82, 0.042_94, 0.968_881],
  ],
  tritanopia: [
    [1.255_528, -0.076_749, -0.178_779],
    [-0.078_411, 0.930_809, 0.147_602],
    [0.004_733, 0.691_367, 0.303_9],
  ],
}

function seen(color: Triple, vision: Vision): Triple {
  if (vision === 'normal') return color
  const row = ([x, y, z]: Triple): number =>
    Math.min(1, Math.max(0, x * color[0] + y * color[1] + z * color[2]))
  const [r, g, b] = SIMULATION[vision]
  return [row(r), row(g), row(b)]
}

/** How far two colors are apart in OKLab, as a person with the given vision sees them. */
export function colorDistance(a: string, b: string, vision: Vision = 'normal'): number {
  const [l1, a1, b1] = oklabOf(seen(linearOf(need(a)), vision))
  const [l2, a2, b2] = oklabOf(seen(linearOf(need(b)), vision))
  return Math.hypot(l1 - l2, a1 - a2, b1 - b2)
}

/** The WCAG contrast of two opaque colors. */
export const contrastOfColors = (a: string, b: string): number => contrastRatio(need(a), need(b))

/** A color of the given lightness and hue, with as much of the chroma as sRGB can show. */
function atLightness(lightness: number, a: number, b: number): Rgba {
  const inGamut = (scale: number): boolean =>
    linearOfOklab([lightness, a * scale, b * scale]).every((c) => c >= -1e-4 && c <= 1 + 1e-4)
  let scale = 1
  if (!inGamut(1)) {
    let [low, high] = [0, 1]
    for (let i = 0; i < 20; i += 1) {
      const middle = (low + high) / 2
      if (inGamut(middle)) low = middle
      else high = middle
    }
    scale = low
  }
  const [r, g, blue] = linearOfOklab([lightness, a * scale, b * scale])
  return { r: toChannel(r), g: toChannel(g), b: toChannel(blue), a: 255 }
}

/**
 * The edge of a mark: the fill's own color when it has 3:1 to the surface, or else the nearest color of the same hue
 * that has, lighter or darker. Every surface has 3:1 to black or to white, so there is always one.
 */
export function edgeColor(color: string, surface: string): string {
  const fill = { ...need(color), a: 255 }
  const behind = need(surface)
  if (contrastRatio(fill, behind) >= MARK_CONTRAST) return formatHexColor(fill)
  const [lightness, a, b] = oklabOf(linearOf(fill))

  /** The nearest edge on the way from the fill to black (0) or white (1), or `null` when that end has no 3:1. */
  const towards = (end: 0 | 1): { move: number; edge: Rgba } | null => {
    let edge = atLightness(end, a, b)
    // Measured on the rounded color, which is the one that the page draws.
    if (contrastRatio(edge, behind) < MARK_CONTRAST) return null
    let [near, far] = [lightness, end as number]
    for (let i = 0; i < 12; i += 1) {
      const middle = (near + far) / 2
      const found = atLightness(middle, a, b)
      if (contrastRatio(found, behind) >= MARK_CONTRAST) {
        far = middle
        edge = found
      } else near = middle
    }
    return { move: Math.abs(far - lightness), edge }
  }
  const [darker, lighter] = [towards(0), towards(1)]
  if (darker === null || lighter === null) return formatHexColor((darker ?? lighter)!.edge)
  return formatHexColor(darker.move <= lighter.move ? darker.edge : lighter.edge)
}
