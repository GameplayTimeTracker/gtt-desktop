// `@gtt/ui/chart`: the playtime chart of both apps, its data and dates, its palettes, and the chart as a PNG
// (ADR 0099, frontend.md § Stats chart).
export { default as PaletteEditor } from './PaletteEditor.vue'
export { default as PaletteStrip } from './PaletteStrip.vue'
export { default as PlaytimeChart } from './PlaytimeChart.vue'
export {
  colorDistance,
  contrastOfColors,
  edgeColor,
  isPaletteColor,
  MARK_CONTRAST,
  VISIONS,
  type Vision,
} from './color.ts'
export {
  captionOf,
  DAY_UNIT_MAX_DAYS,
  formatBucket,
  formatPlaytime,
  MAX_RANGE_DAYS,
  rangeProblem,
  unitForRange,
  WEEK_UNIT_MAX_DAYS,
  type ChartBucket,
  type ChartData,
  type ChartGame,
  type ChartType,
  type ChartUnit,
} from './data.ts'
export * from './dates.ts'
export {
  applyChartPalette,
  BUILTIN_PALETTES,
  chartCssVars,
  DEFAULT_PALETTE,
  isPaletteColors,
  OTHER_COLOR,
  PALETTE_SIZE,
  panelColor,
  paletteWarnings,
  type ChartPalette,
  type PaletteWarning,
} from './palettes.ts'
export { ChartPictureError, MAX_PNG_SIDE, renderChartPng, type ChartPngOptions } from './png.ts'
export { useRange, type PageRangeKind } from './useRange.ts'
