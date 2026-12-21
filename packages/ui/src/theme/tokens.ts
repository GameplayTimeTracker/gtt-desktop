// The theme token list: the single source of truth for the theme document, the CSS custom properties, the theme
// editor and the core's validator (frontend.md § Theming, desktop.md § Themes).
//
// Keep this file plain data. Every entry must survive `JSON.stringify` unchanged, so no functions, no class
// instances, no computed values. The defaults are the built-in `Dark` theme: tokens.test.ts checks that they equal
// `builtin/dark.json`.
//
// The core reads this list from `tokens.json`, which a test generates from TOKENS and keeps current (ADR 0021).
// After a change here, run `UPDATE_TOKENS_JSON=1 pnpm --filter @gtt/ui test` and commit `tokens.json`.

export const THEME_VERSION = 1

/** Theme files larger than this are rejected before parsing (desktop.md § Themes). */
export const MAX_THEME_BYTES = 256 * 1024

export type TokenKind = 'color' | 'px' | 'number' | 'boolean'

/** Editor sections, in display order. */
export const TOKEN_GROUPS = [
  'Base',
  'Cards',
  'Progress',
  'Buttons',
  'Shape',
  'Effects',
  'Motion',
] as const

export type TokenGroup = (typeof TOKEN_GROUPS)[number]

interface TokenBase {
  /** Dotted path in the theme document, `<section>.<key>`. */
  path: string
  /**
   * The CSS custom property this value is written to, or `null` when the value only feeds derived tokens
   * (see DERIVED_TOKENS). Inputs such as `effects.shadowStrength` have no property of their own, so components
   * cannot bypass `effects.shadows = false` or reduced motion by reading them directly.
   */
  cssVar: `--${string}` | null
  label: string
  group: TokenGroup
}

export interface ColorToken extends TokenBase {
  kind: 'color'
  /** `#RGB`, `#RRGGBB` or `#RRGGBBAA`. */
  default: string
}

export interface PxToken extends TokenBase {
  kind: 'px'
  default: number
  min: number
  max: number
  step: number
}

export interface NumberToken extends TokenBase {
  kind: 'number'
  default: number
  min: number
  max: number
  step: number
}

export interface BooleanToken extends TokenBase {
  kind: 'boolean'
  cssVar: null
  default: boolean
}

export type TokenSpec = ColorToken | PxToken | NumberToken | BooleanToken

export const TOKENS = [
  // Base surfaces and text.
  {
    path: 'colors.background',
    cssVar: '--color-background',
    kind: 'color',
    default: '#14161F',
    label: 'Background',
    group: 'Base',
  },
  {
    path: 'colors.surface',
    cssVar: '--color-surface',
    kind: 'color',
    default: '#1C1F2B',
    label: 'Surface (panels, dialogs, menus)',
    group: 'Base',
  },
  // Extra: separators and input outlines; v2 had none, but form fields and dialogs need a visible edge.
  {
    path: 'colors.border',
    cssVar: '--color-border',
    kind: 'color',
    default: '#2C3142',
    label: 'Border',
    group: 'Base',
  },
  // Extra: the fill of text fields, selects and switches, so a field stands out from the panel it sits on.
  {
    path: 'colors.input',
    cssVar: '--color-input',
    kind: 'color',
    default: '#10121A',
    label: 'Input fields',
    group: 'Base',
  },
  // Extra: the keyboard focus ring must stay visible on every theme (frontend.md § Accessibility baseline).
  {
    path: 'colors.focusRing',
    cssVar: '--color-focus-ring',
    kind: 'color',
    default: '#8AB4FF',
    label: 'Focus ring',
    group: 'Base',
  },
  {
    path: 'colors.text',
    cssVar: '--color-text',
    kind: 'color',
    default: '#E7EAF3',
    label: 'Text',
    group: 'Base',
  },
  {
    path: 'colors.textMuted',
    cssVar: '--color-text-muted',
    kind: 'color',
    default: '#A2A9BF',
    label: 'Muted text',
    group: 'Base',
  },
  // Extra: links and the selected item of a menu. Apart from the button fill, so buttons can have the same label
  // color in a dark and a light theme while links stay readable on the page.
  {
    path: 'colors.link',
    cssVar: '--color-link',
    kind: 'color',
    default: '#8AB4FF',
    label: 'Links',
    group: 'Base',
  },

  // Game cards.
  {
    path: 'colors.cardStart',
    cssVar: '--color-card-start',
    kind: 'color',
    default: '#272B3D',
    label: 'Card gradient start',
    group: 'Cards',
  },
  {
    path: 'colors.cardEnd',
    cssVar: '--color-card-end',
    kind: 'color',
    default: '#1C1F2B',
    label: 'Card gradient end',
    group: 'Cards',
  },
  {
    path: 'colors.running',
    cssVar: '--color-running',
    kind: 'color',
    default: '#7DDB9A',
    label: 'Running game',
    group: 'Cards',
  },

  // Playtime progress bars.
  {
    path: 'colors.progressStart',
    cssVar: '--color-progress-start',
    kind: 'color',
    default: '#6E9BFF',
    label: 'Progress bar start',
    group: 'Progress',
  },
  {
    path: 'colors.progressEnd',
    cssVar: '--color-progress-end',
    kind: 'color',
    default: '#A78BFA',
    label: 'Progress bar end',
    group: 'Progress',
  },

  // Buttons.
  {
    path: 'colors.button',
    cssVar: '--color-button',
    kind: 'color',
    default: '#3B5FD9',
    label: 'Button',
    group: 'Buttons',
  },
  {
    path: 'colors.buttonPositive',
    cssVar: '--color-button-positive',
    kind: 'color',
    default: '#1E7F45',
    label: 'Positive button',
    group: 'Buttons',
  },
  {
    path: 'colors.buttonNegative',
    cssVar: '--color-button-negative',
    kind: 'color',
    default: '#C93636',
    label: 'Negative button',
    group: 'Buttons',
  },
  // Extra: v2 drew button labels in fixed black; the label color on the button fills needs its own token so a
  // theme with dark buttons stays readable.
  {
    path: 'colors.buttonText',
    cssVar: '--color-button-text',
    kind: 'color',
    default: '#FFFFFF',
    label: 'Button text',
    group: 'Buttons',
  },

  // Shape.
  {
    path: 'shape.radiusSmall',
    cssVar: '--radius-sm',
    kind: 'px',
    default: 6,
    min: 0,
    max: 32,
    step: 1,
    label: 'Small radius',
    group: 'Shape',
  },
  {
    path: 'shape.radiusMedium',
    cssVar: '--radius-md',
    kind: 'px',
    default: 8,
    min: 0,
    max: 32,
    step: 1,
    label: 'Medium radius',
    group: 'Shape',
  },
  {
    path: 'shape.radiusLarge',
    cssVar: '--radius-lg',
    kind: 'px',
    default: 12,
    min: 0,
    max: 32,
    step: 1,
    label: 'Large radius',
    group: 'Shape',
  },

  // Effects. The shadow color only feeds the --shadow-* tokens, so `effects.shadows = false` removes every shadow.
  {
    path: 'colors.shadow',
    cssVar: null,
    kind: 'color',
    default: '#000000',
    label: 'Shadow color',
    group: 'Effects',
  },
  {
    path: 'effects.shadows',
    cssVar: null,
    kind: 'boolean',
    default: true,
    label: 'Shadows',
    group: 'Effects',
  },
  {
    path: 'effects.shadowStrength',
    cssVar: null,
    kind: 'number',
    default: 0.4,
    min: 0,
    max: 1,
    step: 0.05,
    label: 'Shadow strength',
    group: 'Effects',
  },
  {
    path: 'effects.gradients',
    cssVar: null,
    kind: 'boolean',
    default: true,
    label: 'Gradients',
    group: 'Effects',
  },
  {
    path: 'effects.blur',
    cssVar: null,
    kind: 'boolean',
    default: false,
    label: 'Background blur',
    group: 'Effects',
  },

  // Motion. Both values only feed --motion-scale, which also honours the reduced-motion setting and the OS.
  {
    path: 'motion.enabled',
    cssVar: null,
    kind: 'boolean',
    default: true,
    label: 'Animations',
    group: 'Motion',
  },
  {
    path: 'motion.durationScale',
    cssVar: null,
    kind: 'number',
    default: 1,
    min: 0.25,
    max: 3,
    step: 0.05,
    label: 'Animation speed (duration multiplier)',
    group: 'Motion',
  },
] as const satisfies readonly TokenSpec[]

export interface DerivedToken {
  cssVar: `--${string}`
  /** Token paths the value is computed from. */
  from: readonly string[]
  description: string
}

/** CSS custom properties computed from validated token values (see css.ts for the formulas). */
export const DERIVED_TOKENS = [
  {
    cssVar: '--shadow-card',
    from: ['colors.shadow', 'effects.shadows', 'effects.shadowStrength'],
    description: 'Resting shadow for cards and buttons; none when shadows are off.',
  },
  {
    cssVar: '--shadow-raised',
    from: ['colors.shadow', 'effects.shadows', 'effects.shadowStrength'],
    description: 'Stronger shadow for menus, dialogs and dragged cards; none when shadows are off.',
  },
  {
    cssVar: '--card-background',
    from: ['colors.cardStart', 'colors.cardEnd', 'effects.gradients'],
    description:
      'Card fill, left to right (horizontal and compact layouts); flat start color without gradients.',
  },
  {
    cssVar: '--card-background-vertical',
    from: ['colors.cardStart', 'colors.cardEnd', 'effects.gradients'],
    description: 'Card fill, top to bottom (vertical layout); flat start color without gradients.',
  },
  {
    cssVar: '--progress-background',
    from: ['colors.progressStart', 'colors.progressEnd', 'effects.gradients'],
    description: 'Progress bar fill, left to right; flat start color without gradients.',
  },
  {
    cssVar: '--backdrop-blur',
    from: ['effects.blur'],
    description: 'Value for backdrop-filter behind overlays: a blur, or none.',
  },
  {
    cssVar: '--color-scrim',
    from: ['colors.shadow'],
    description:
      'The dimming layer behind a modal dialog and outside the crop square: the shadow color at 60%.',
  },
  {
    cssVar: '--motion-scale',
    from: ['motion.enabled', 'motion.durationScale'],
    description:
      'Multiply every duration by this. 0 when the theme, ui.reduced_motion or the OS asks for reduced motion.',
  },
] as const satisfies readonly DerivedToken[]
