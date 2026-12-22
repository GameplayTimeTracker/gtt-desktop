// The mark of the server's state is not text: its two colors must be 3:1 pairs of the contrast table on the panel
// (frontend.md § Accessibility baseline, ADR 0017).
import { CONTRAST_PAIRS } from '@gtt/ui/theme'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const source = readFileSync(join(import.meta.dirname, 'ConnectionMark.vue'), 'utf8')

describe('the colors of the connection mark', () => {
  it('draws only the two mark colors', () => {
    expect([...source.matchAll(/var\(--color-([\w-]+)\)/g)].map((m) => m[1])).toEqual([
      'button-positive',
      'button-negative',
    ])
  })

  it.each(['colors.buttonPositive', 'colors.buttonNegative'])(
    '%s on the panel is in the contrast table',
    (foreground) => {
      const pair = CONTRAST_PAIRS.find(
        (p) => p.foreground === foreground && p.background === 'colors.surface',
      )
      expect(pair?.minimum).toBeGreaterThanOrEqual(3)
    },
  )
})
