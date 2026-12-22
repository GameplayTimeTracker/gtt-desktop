// The warnings of `paletteWarnings` as sentences that name the colors by their numbers and values.
import type { Vision } from './color.ts'
import type { PaletteWarning } from './palettes.ts'

const VISION_NAMES: Record<Exclude<Vision, 'normal'>, string> = {
  protanopia: 'protanopia',
  deuteranopia: 'deuteranopia',
  tritanopia: 'tritanopia',
}

const list = (words: readonly string[]): string =>
  words.length < 2 ? words.join('') : `${words.slice(0, -1).join(', ')} and ${words.at(-1)}`

export function warningText(warning: PaletteWarning, colors: readonly string[]): string {
  const named = (index: number): string => `${index + 1} (${colors[index]!.toUpperCase()})`
  if (warning.kind === 'panel') {
    return `Color ${named(warning.index)} is hard to tell from the background of the chart.`
  }
  const both = `Colors ${named(warning.index)} and ${named(warning.other)}`
  if (warning.visions.includes('normal')) return `${both} look alike.`
  const kinds = warning.visions.flatMap((v) => (v === 'normal' ? [] : [VISION_NAMES[v]]))
  return `${both} look alike with ${list(kinds)} (color blindness).`
}
