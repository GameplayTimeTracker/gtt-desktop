// The pictures of SteamGridDB and their choice draw only colors that the contrast table covers. A component that
// starts to draw another color fails the source check until its pair is listed here (and is in the table).
import { checkContrast, CONTRAST_PAIRS, DARK_THEME, LIGHT_THEME } from '@gtt/ui/theme'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const colors = (file: string): string[] => {
  const source = readFileSync(join(import.meta.dirname, file), 'utf8')
  return [...new Set([...source.matchAll(/var\(--color-([\w-]+)\)/g)].map((m) => m[1]!))].toSorted()
}

/** [foreground, background, what is drawn]. */
const DRAWN = [
  ['colors.textMuted', 'colors.surface', 'the placeholder in the choice and in a row'],
  ['colors.textMuted', 'colors.background', 'the placeholder on a row and on a tile'],
  ['colors.text', 'colors.background', 'the size under a tile'],
  ['colors.buttonPositive', 'colors.surface', 'the outline of the current tile'],
  ['colors.buttonText', 'colors.buttonPositive', 'the tick of the current tile'],
] as const

describe('the colors of the SteamGridDB pictures', () => {
  it('draws only the colors that are listed', () => {
    expect(colors('SgdbPicture.vue')).toEqual(['text-muted'])
    expect(colors('../game/SgdbChoiceDialog.vue')).toEqual([
      'background',
      'border',
      'button-positive',
      'text',
    ])
  })

  it.each(DRAWN)('%s on %s is in the contrast table: %s', (foreground, background) => {
    expect(
      CONTRAST_PAIRS.find((p) => p.foreground === foreground && p.background === background),
    ).toBeDefined()
  })

  it.each([
    ['Dark', DARK_THEME],
    ['Light', LIGHT_THEME],
  ])('%s meets every one of them', (_, theme) => {
    const results = checkContrast(theme)
    for (const [foreground, background] of DRAWN) {
      const result = results.find((r) => r.foreground === foreground && r.background === background)
      expect(result?.passes, `${foreground} on ${background}: ${result?.ratio}`).toBe(true)
    }
  })
})
