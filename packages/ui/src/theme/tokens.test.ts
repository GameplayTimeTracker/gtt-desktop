import { describe, expect, it } from 'vitest'
import darkDocument from './builtin/dark.json'
import lightDocument from './builtin/light.json'
import { colorSchemeOf, DARK_THEME, LIGHT_THEME, parseTheme, validateTokenValue } from './parse.ts'
import { DERIVED_TOKENS, TOKEN_GROUPS, TOKENS, type TokenSpec } from './tokens.ts'

const tokens: readonly TokenSpec[] = TOKENS
const byPath = new Map(tokens.map((t) => [t.path, t]))

// desktop.md § Themes, the sample document (the built-in Dark theme, ADR 0093).
const DARK_SAMPLE = {
  colors: {
    background: '#14161F',
    surface: '#1C1F2B',
    border: '#2C3142',
    input: '#10121A',
    focusRing: '#8AB4FF',
    text: '#E7EAF3',
    textMuted: '#A2A9BF',
    link: '#8AB4FF',
    cardStart: '#272B3D',
    cardEnd: '#1C1F2B',
    running: '#7DDB9A',
    progressStart: '#6E9BFF',
    progressEnd: '#A78BFA',
    button: '#3B5FD9',
    buttonPositive: '#1E7F45',
    buttonNegative: '#C93636',
    buttonText: '#FFFFFF',
    shadow: '#000000',
  },
  shape: { radiusSmall: 6, radiusMedium: 8, radiusLarge: 12 },
  effects: { shadows: true, shadowStrength: 0.4, gradients: true, blur: false },
  motion: { enabled: true, durationScale: 1.0 },
}

// legacy-import.md § Theme colors: every v2 color maps onto one of these tokens.
const V2_TARGETS = [
  'background',
  'cardStart',
  'cardEnd',
  'progressStart',
  'progressEnd',
  'text',
  'running',
  'button',
  'buttonPositive',
  'buttonNegative',
  'shadow',
]

describe('token list', () => {
  it('has every value of the desktop.md sample, with the Dark values as defaults', () => {
    for (const [section, values] of Object.entries(DARK_SAMPLE)) {
      for (const [key, value] of Object.entries(values)) {
        const path = `${section}.${key}`
        expect([path, byPath.get(path)?.default]).toEqual([path, value])
      }
    }
  })

  it('has a token for every v2 color', () => {
    const missing = V2_TARGETS.filter((key) => !byPath.has(`colors.${key}`))
    expect(missing).toEqual([])
  })

  it('has the surface, radius, effects and motion tokens frontend.md names', () => {
    expect(byPath.get('colors.surface')?.cssVar).toBe('--color-surface')
    expect(byPath.get('colors.background')?.cssVar).toBe('--color-background')
    expect(byPath.get('shape.radiusSmall')?.cssVar).toBe('--radius-sm')
    expect(byPath.get('shape.radiusMedium')?.cssVar).toBe('--radius-md')
    expect(byPath.get('shape.radiusLarge')?.cssVar).toBe('--radius-lg')
    const wanted = [
      'effects.shadows',
      'effects.shadowStrength',
      'effects.gradients',
      'effects.blur',
      'motion.enabled',
      'motion.durationScale',
    ]
    expect(wanted.filter((path) => !byPath.has(path))).toEqual([])
    const derived = DERIVED_TOKENS.map((d) => d.cssVar)
    expect(derived).toContain('--shadow-card')
    expect(derived).toContain('--motion-scale')
  })

  it('has unique, well-formed paths and CSS names', () => {
    const paths = tokens.map((t) => t.path)
    expect(new Set(paths).size).toBe(paths.length)
    for (const path of paths) expect(path).toMatch(/^[a-z]+\.[a-zA-Z]+$/)

    const names = [
      ...tokens.flatMap((t) => (t.cssVar === null ? [] : [t.cssVar])),
      ...DERIVED_TOKENS.map((d) => d.cssVar),
    ]
    expect(new Set(names).size).toBe(names.length)
    for (const name of names) expect(name).toMatch(/^--[a-z]+(?:-[a-z]+)*$/)
  })

  it('maps colors to --color-<kebab-key>', () => {
    for (const t of tokens) {
      if (t.kind !== 'color' || t.cssVar === null) continue
      const kebab = t.path.slice('colors.'.length).replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)
      expect(t.cssVar).toBe(`--color-${kebab}`)
    }
  })

  it('gives every token a valid default, a label, a known group and sane ranges', () => {
    const groups: readonly string[] = TOKEN_GROUPS
    const bad = tokens.filter(
      (t) =>
        validateTokenValue(t, t.default) !== t.default ||
        t.label.length === 0 ||
        !groups.includes(t.group) ||
        ((t.kind === 'px' || t.kind === 'number') && !(t.min < t.max && t.step > 0)) ||
        (t.kind === 'boolean' && t.cssVar !== null),
    )
    expect(bad.map((t) => t.path)).toEqual([])
  })

  it('derives only from known tokens', () => {
    for (const d of DERIVED_TOKENS) {
      expect(d.from.filter((path) => !byPath.has(path))).toEqual([])
    }
  })

  it('is plain data that survives a JSON round trip', () => {
    expect(JSON.parse(JSON.stringify(TOKENS))).toEqual(TOKENS)
    expect(JSON.parse(JSON.stringify(DERIVED_TOKENS))).toEqual(DERIVED_TOKENS)
  })
})

describe('built-in themes', () => {
  it('Dark is exactly the token defaults (ADR 0017)', () => {
    const fromTokens: Record<string, Record<string, unknown>> = {}
    for (const t of tokens) {
      const [section, key] = t.path.split('.') as [string, string]
      ;(fromTokens[section] ??= {})[key] = t.default
    }
    expect(darkDocument).toEqual({ version: 1, ...fromTokens })
    expect(DARK_THEME).toEqual(darkDocument)
  })

  it.each([
    ['dark.json', darkDocument, 'dark'],
    ['light.json', lightDocument, 'light'],
  ])('%s is complete and valid, with the expected color scheme', (_, document, scheme) => {
    const { theme, issues } = parseTheme(document)
    expect(issues).toEqual([])
    expect(theme).toEqual(document)
    expect(colorSchemeOf(theme)).toBe(scheme)
  })

  it('Light has the ADR 0093 colors, and Dark shape, effects and motion except a lighter shadow', () => {
    expect(LIGHT_THEME.colors).toEqual({
      background: '#F2F4F8',
      surface: '#FFFFFF',
      border: '#D7DCE6',
      input: '#FFFFFF',
      focusRing: '#2F5BD3',
      text: '#1A1D29',
      textMuted: '#535B73',
      link: '#2747B8',
      cardStart: '#FFFFFF',
      cardEnd: '#EDF0F6',
      running: '#1E7A3E',
      progressStart: '#3D63DD',
      progressEnd: '#7C5CD6',
      button: '#3157D5',
      buttonPositive: '#1E7A3E',
      buttonNegative: '#C42B2B',
      buttonText: '#FFFFFF',
      shadow: '#1A1D29',
    })
    expect(LIGHT_THEME.shape).toEqual(DARK_THEME.shape)
    expect(LIGHT_THEME.motion).toEqual(DARK_THEME.motion)
    expect(LIGHT_THEME.effects).toEqual({ ...DARK_THEME.effects, shadowStrength: 0.12 })
  })

  it('are frozen', () => {
    expect(Object.isFrozen(LIGHT_THEME)).toBe(true)
    expect(Object.isFrozen(LIGHT_THEME.colors)).toBe(true)
    expect(Object.isFrozen(DARK_THEME.effects)).toBe(true)
  })
})
