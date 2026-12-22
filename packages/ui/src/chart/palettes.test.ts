// The checks of ADR 0099 § 4. The numbers here are the ones of frontend.md § Chart palettes. They were chosen from what
// a search over ten pastels could reach on both built-in themes, and are not a standard: only 3:1 is one (WCAG 1.4.11).
import { afterEach, describe, expect, it, vi } from 'vitest'
import { applyTheme, DARK_THEME, LIGHT_THEME, parseTheme } from '../theme/index.ts'
import {
  colorDistance,
  contrastOfColors,
  edgeColor,
  isPaletteColor,
  MARK_CONTRAST,
  VISIONS,
} from './color.ts'
import {
  applyChartPalette,
  BUILTIN_PALETTES,
  chartCssVars,
  DEFAULT_PALETTE,
  isPaletteColors,
  OTHER_COLOR,
  panelColor,
  paletteWarnings,
} from './palettes.ts'

const THEMES = [
  ['Dark', DARK_THEME],
  ['Light', LIGHT_THEME],
] as const
const CASES = BUILTIN_PALETTES.flatMap((palette) =>
  THEMES.map(([name, theme]) => ({ palette, name, theme, title: `${palette.name} on ${name}` })),
)

/** Every pair of indexes of a list. */
const pairs = (count: number): [number, number][] =>
  Array.from({ length: count }, (_, i) => i).flatMap((i) =>
    Array.from({ length: i }, (_, j): [number, number] => [j, i]),
  )

describe('the color math', () => {
  it('has known distances and contrasts', () => {
    expect(colorDistance('#000000', '#ffffff')).toBeCloseTo(1, 3)
    expect(colorDistance('#336699', '#336699')).toBe(0)
    expect(contrastOfColors('#000000', '#ffffff')).toBeCloseTo(21, 5)
    // Red and green of the same lightness: far apart, but not without red cones or green cones.
    const [red, green] = ['#C8553D', '#7A8B2A']
    expect(colorDistance(red, green)).toBeGreaterThan(0.15)
    expect(colorDistance(red, green, 'deuteranopia')).toBeLessThan(0.08)
  })

  it('takes only #RRGGBB', () => {
    expect(['#66BDFD', '#66bdfd'].every(isPaletteColor)).toBe(true)
    for (const bad of [
      '#fff',
      '#66BDFD80',
      '66BDFD',
      'red',
      '#66BDFG',
      '#66BDFD\n',
      ' #66BDFD',
      null,
      7,
    ]) {
      expect(isPaletteColor(bad)).toBe(false)
    }
  })
})

describe('edgeColor', () => {
  it('is the fill where the fill has 3:1 itself', () => {
    expect(edgeColor('#66BDFD', '#1C1F2B')).toBe('#66bdfd')
    expect(edgeColor('#205080', '#FFFFFF')).toBe('#205080')
  })

  it('has 3:1 for every color on every surface, and is not further away than it must be', () => {
    const steps = ['00', '80', 'ff']
    const colors = steps.flatMap((r) => steps.flatMap((g) => steps.map((b) => `#${r}${g}${b}`)))
    const problems = [...colors, '#777777', '#1C1F2B', '#F2F4F8'].flatMap((surface) =>
      colors.filter((color) => {
        const edge = edgeColor(color, surface)
        const contrast = contrastOfColors(edge, surface)
        const tooFar = edge !== color && contrast > MARK_CONTRAST + 0.1
        return contrast < MARK_CONTRAST || tooFar
      }),
    )
    expect(problems).toEqual([])
  })

  it('keeps the hue: a dark pink for a pink, not a grey', () => {
    const edge = edgeColor('#FDC9D1', '#FFFFFF')
    const [r, g, b] = [1, 3, 5].map((i) => Number.parseInt(edge.slice(i, i + 2), 16))
    expect(r! - g!).toBeGreaterThan(40)
    expect(b!).toBeGreaterThan(g!)
  })
})

describe('the built-in palettes', () => {
  it('are Pastel, the default, and Vivid, with fixed IDs and ten colors each', () => {
    expect(BUILTIN_PALETTES.map(({ id, name }) => [id, name])).toEqual([
      ['0199c1f0-6b1e-7c3a-9d52-3f5a8e21b701', 'Pastel'],
      ['0199c1f0-6b1e-7c3a-9d52-3f5a8e21b702', 'Vivid'],
    ])
    expect(DEFAULT_PALETTE.name).toBe('Pastel')
    expect(BUILTIN_PALETTES.every(({ colors }) => isPaletteColors(colors))).toBe(true)
  })

  it.each(CASES)(
    '$title: every edge has 3:1 to the panel and to the page',
    ({ palette, theme }) => {
      for (const surface of [theme.colors.surface, theme.colors.background]) {
        for (const color of [...palette.colors, OTHER_COLOR]) {
          const edge = edgeColor(color, surface)
          expect(contrastOfColors(edge, surface)).toBeGreaterThanOrEqual(MARK_CONTRAST)
        }
      }
    },
  )

  it.each(CASES)('$title: every fill can be told from the panel', ({ palette, theme }) => {
    for (const color of [...palette.colors, OTHER_COLOR]) {
      expect(colorDistance(color, theme.colors.surface)).toBeGreaterThanOrEqual(0.11)
    }
  })

  it.each(BUILTIN_PALETTES)(
    '$name: every two fills are apart, in every kind of vision',
    ({ colors }) => {
      const fills = [...colors, OTHER_COLOR]
      for (const vision of VISIONS) {
        for (const [a, b] of pairs(fills.length)) {
          const distance = colorDistance(fills[a]!, fills[b]!, vision)
          expect(distance).toBeGreaterThanOrEqual(vision === 'normal' ? 0.085 : 0.05)
        }
      }
    },
  )

  it.each(BUILTIN_PALETTES)('$name: neighbors in the stack are further apart', ({ colors }) => {
    for (const vision of VISIONS) {
      for (let i = 1; i < colors.length; i += 1) {
        const distance = colorDistance(colors[i - 1]!, colors[i]!, vision)
        expect(distance).toBeGreaterThanOrEqual(vision === 'normal' ? 0.12 : 0.1)
      }
    }
  })

  // All edges on Light have nearly the same lightness, so only the hue is left: enough for normal vision, and not for
  // color blindness. That is why each line has a marker of its own shape (ADR 0099 § 2).
  it.each(CASES)('$title: every two edges are apart in normal vision', ({ palette, theme }) => {
    const edges = [...palette.colors, OTHER_COLOR].map((c) => edgeColor(c, theme.colors.surface))
    for (const [a, b] of pairs(edges.length)) {
      expect(colorDistance(edges[a]!, edges[b]!)).toBeGreaterThanOrEqual(0.045)
    }
  })

  it.each(CASES)('$title: no warning', ({ palette, theme }) => {
    expect(paletteWarnings(palette.colors, theme)).toEqual([])
  })
})

const withColors = (changes: Record<number, string>) =>
  DEFAULT_PALETTE.colors.map((color, i) => changes[i] ?? color)

describe('paletteWarnings', () => {
  it('names a color that is close to the panel, only on the theme where it is', () => {
    const colors = withColors({ 2: '#FAFAFF' })
    expect(paletteWarnings(colors, LIGHT_THEME)).toEqual([{ kind: 'panel', index: 2 }])
    expect(paletteWarnings(colors, DARK_THEME)).toEqual([])
    expect(paletteWarnings(withColors({ 2: '#202433' }), DARK_THEME)).toContainEqual({
      kind: 'panel',
      index: 2,
    })
  })

  it('names two colors that are close for everyone, or only without red or green cones', () => {
    expect(paletteWarnings(withColors({ 5: '#6ABEFB' }), DARK_THEME)).toContainEqual({
      kind: 'pair',
      index: 0,
      other: 5,
      visions: [...VISIONS],
    })
    const some = paletteWarnings(['#C8553D', '#7F7F1E'], DARK_THEME)
    expect(some).toHaveLength(1)
    expect(some[0]).toMatchObject({ kind: 'pair', index: 0, other: 1 })
    expect((some[0] as { visions: string[] }).visions).not.toContain('normal')
  })

  it('skips a text that is no color yet', () => {
    expect(paletteWarnings(withColors({ 1: '#12' }), DARK_THEME)).toEqual([])
  })
})

describe('chartCssVars', () => {
  it('has a fill and an edge for each series and the other games', () => {
    const vars = new Map(chartCssVars(DEFAULT_PALETTE.colors, '#FFFFFF'))
    expect(vars.size).toBe(22)
    expect(vars.get('--chart-1')).toBe('#66bdfd')
    expect(vars.get('--chart-other')).toBe(OTHER_COLOR.toLowerCase())
    expect(vars.get('--chart-edge-1')).toBe(edgeColor('#66BDFD', '#FFFFFF'))
  })

  it('takes the default palette for a list that is none', () => {
    const wanted = chartCssVars(DEFAULT_PALETTE.colors, '#FFFFFF')
    const bad = DEFAULT_PALETTE.colors.with(3, 'url(https://example.com)')
    expect(chartCssVars(bad, '#FFFFFF')).toEqual(wanted)
    expect(chartCssVars(DEFAULT_PALETTE.colors.slice(1), '#FFFFFF')).toEqual(wanted)
  })

  it('reads a translucent panel over the page', () => {
    expect(panelColor('#FFFFFF80', '#000000')).toBe('#808080')
    expect(panelColor('#1C1F2B', '#000000')).toBe('#1c1f2b')
    expect(panelColor('nonsense', '#14161F')).toBe('#14161f')
  })
})

const edgeOn = (color: string, theme: typeof DARK_THEME) => edgeColor(color, theme.colors.surface)

describe('applyChartPalette', () => {
  const root = document.createElement('div')
  document.body.append(root)
  const stops: (() => void)[] = []
  const read = (name: string) => root.style.getPropertyValue(name)
  afterEach(() => {
    for (const stop of stops.splice(0)) stop()
    root.removeAttribute('style')
  })

  it('follows the theme and the palette', async () => {
    const [pastel, vivid] = BUILTIN_PALETTES.map((p) => p.colors)
    stops.push(applyTheme(DARK_THEME, {}, root))
    stops.push(applyChartPalette(pastel!, root))
    expect(read('--chart-1')).toBe('#66bdfd')
    expect(read('--chart-edge-1')).toBe('#66bdfd')

    stops.push(applyTheme(LIGHT_THEME, {}, root))
    await vi.waitFor(() => expect(read('--chart-edge-1')).toBe(edgeOn(pastel![0]!, LIGHT_THEME)))
    expect(read('--chart-1')).toBe('#66bdfd')

    stops.push(applyChartPalette(vivid!, root))
    expect(read('--chart-1')).toBe(vivid![0]!.toLowerCase())

    // The palette that was replaced does not come back with the next theme.
    const own = parseTheme(DARK_THEME).theme
    own.colors.surface = '#663399'
    stops.push(applyTheme(own, {}, root))
    await vi.waitFor(() => expect(read('--chart-edge-1')).toBe(edgeOn(vivid![0]!, own)))
    expect(read('--chart-1')).toBe(vivid![0]!.toLowerCase())
  })

  it('stops with its function', async () => {
    stops.push(applyTheme(DARK_THEME, {}, root))
    const stop = applyChartPalette(DEFAULT_PALETTE.colors, root)
    const before = read('--chart-edge-1')
    stop()
    stops.push(applyTheme(LIGHT_THEME, {}, root))
    await new Promise((resolve) => setTimeout(resolve))
    expect(read('--chart-edge-1')).toBe(before)
  })
})
