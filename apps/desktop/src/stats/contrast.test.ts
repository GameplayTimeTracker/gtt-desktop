// The stats page and the palette UI draw only colors that the contrast table covers. This test keeps it that
// way, as `library/cards/contrast.test.ts` does for the cards. Every color the stats page draws is listed here with its
// background, every pair is a row of the table, and both built-in themes meet it. A stats component that starts to
// draw another color fails the source check until the new pair is listed (and added to the table).
import {
  checkContrast,
  CONTRAST_PAIRS,
  DARK_THEME,
  LIGHT_THEME,
  TOKENS,
  type TokenPath,
} from '@gtt/ui/theme'
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const HERE = import.meta.dirname
const read = (relative: string): string => readFileSync(join(HERE, relative), 'utf8')

/** The `<style>` blocks of a component, which is where its colors are, without their comments. */
const styleOf = (source: string): string =>
  [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)]
    .map((m) => m[1]!.replace(/\/\*[\s\S]*?\*\//g, ''))
    .join('\n')
/** Everything but the style blocks: the script and the template. */
const markupOf = (source: string): string => source.replace(/<style[^>]*>[\s\S]*?<\/style>/g, '')

const vueFiles = (folder: string): string[] =>
  readdirSync(join(HERE, folder))
    .filter((name) => name.endsWith('.vue'))
    .map((name) => `${folder}/${name}`)
const STATS_FILES = vueFiles('.')
// The settings sections that belong to the page, and the shared parts of the palette editor. The chart itself has its
// own test in `@gtt/ui` (PlaytimeChart.test.ts).
const UI_CHART = '../../../../packages/ui/src/chart'
const OTHER_FILES = [
  '../settings/StatsSection.vue',
  '../settings/PalettesSection.vue',
  ...vueFiles('../settings/palette'),
  `${UI_CHART}/PaletteColorField.vue`,
  `${UI_CHART}/PaletteEditor.vue`,
  `${UI_CHART}/PaletteStrip.vue`,
]

type Pair = readonly [foreground: TokenPath, background: TokenPath, drawn: string]

/**
 * What the stats page draws, with the token behind each color. The page sits on `background`, and its panels, which
 * hold the totals and the chart, on `surface`. The chart is never on a card gradient (ADR 0023).
 */
const DRAWN: readonly Pair[] = [
  // The tables and the sentences.
  ['colors.text', 'colors.surface', 'the table text, the total, the caption'],
  ['colors.textMuted', 'colors.surface', 'the table captions, the rules, the imported note'],
  // The controls, from the shared styles: the pressed range button, the quiet buttons and the select.
  ['colors.buttonText', 'colors.button', 'the pressed range button'],
  ['colors.text', 'colors.surface', 'the quiet buttons, on the panel'],
  ['colors.textMuted', 'colors.surface', 'the border of a quiet button'],
  ['colors.text', 'colors.input', 'the text of the selects and the fields'],
  ['colors.textMuted', 'colors.input', 'the border of the selects and the fields'],
  ['colors.text', 'colors.background', 'the text of a message and of the palette editor'],
  ['colors.textMuted', 'colors.background', 'the edge of a color swatch, the muted text there'],
  ['colors.buttonNegative', 'colors.surface', 'the edge of an alert'],
  ['colors.buttonNegative', 'colors.background', 'the mark beside a field error'],
  ['colors.link', 'colors.background', 'the link back to the library'],
  ['colors.focusRing', 'colors.surface', 'the focus ring of a button, on the panel'],
  ['colors.focusRing', 'colors.background', 'the focus ring of a link, on the page'],
]

/** Theme tokens by the CSS custom property that carries them. */
const TOKEN_OF_VAR = new Map<string, readonly TokenPath[]>(
  TOKENS.flatMap((t) => (t.cssVar === null ? [] : [[t.cssVar, [t.path]] as const])),
)
const drawnTokens = new Set<TokenPath>(DRAWN.flatMap(([fg, bg]) => [fg, bg]))

/** The declarations of a style block that use a color token: `[selector, property, custom property]`. */
function colorRules(style: string): [string, string, string][] {
  const rules: [string, string, string][] = []
  for (const [, selector, body] of style.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
    for (const [, property, value] of body!.matchAll(/([\w-]+)\s*:\s*([^;]+);?/g)) {
      for (const [, cssVar] of value!.matchAll(/var\((--color[\w-]*)\)/g)) {
        rules.push([selector!.trim(), property!, cssVar!])
      }
    }
  }
  return rules
}

describe('the colors the stats page draws', () => {
  it.each([...STATS_FILES, ...OTHER_FILES])(
    '%s uses only colors that a listed pair covers',
    (file) => {
      const style = styleOf(read(file))
      for (const [, property, cssVar] of colorRules(style)) {
        // A border in `border` is decoration, like the edge of a panel: it needs no pair.
        if (cssVar === '--color-border' && property.startsWith('border')) continue
        const tokens = TOKEN_OF_VAR.get(cssVar)
        expect(tokens, `${file} uses ${cssVar}, which is no theme token`).toBeDefined()
        for (const token of tokens ?? []) {
          expect(drawnTokens.has(token), `${file} draws ${token}, which no pair covers`).toBe(true)
        }
      }
      // No literal colors, and no color that no pair could check.
      expect(style).not.toMatch(/#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|oklab|color-mix)\(/)
      expect(style).not.toMatch(/\b(?:opacity|filter|mix-blend-mode)\s*:/)
    },
  )

  it('finds the components', () => {
    expect(STATS_FILES).toEqual(expect.arrayContaining(['./StatsView.vue', './TotalsSection.vue']))
    expect(OTHER_FILES).toContain('../settings/palette/PaletteRow.vue')
  })

  it.each(DRAWN)('%s on %s (%s) is in the contrast table', (foreground, background) => {
    const found = CONTRAST_PAIRS.find(
      (p) => p.foreground === foreground && p.background === background,
    )
    expect(found).toBeDefined()
    expect(found?.minimum).toBeGreaterThanOrEqual(
      foreground === 'colors.focusRing' || foreground === 'colors.buttonNegative' ? 3 : 4.5,
    )
  })

  it.each([
    ['Dark', DARK_THEME],
    ['Light', LIGHT_THEME],
  ])('every pair of the stats page passes in %s, at any text size', (_, theme) => {
    const results = checkContrast(theme)
    for (const [foreground, background] of DRAWN) {
      const result = results.find((r) => r.foreground === foreground && r.background === background)
      expect(result?.passes, `${foreground} on ${background}: ${result?.ratio}`).toBe(true)
    }
  })
})

describe('the sources of the stats page', () => {
  it.each([...STATS_FILES, ...OTHER_FILES])(
    '%s sets no style attribute, no raw html and no inline event handler',
    (file) => {
      const markup = markupOf(read(file))
      expect(markup).not.toMatch(/\bstyle\s*=|:style\b|v-bind:style|v-html|innerHTML|outerHTML/)
      expect(markup).not.toMatch(/\bon[a-z]+\s*=/)
    },
  )
})
