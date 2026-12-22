import { mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { CONTRAST_PAIRS, TOKENS } from '../theme/index.ts'
import type { ChartData, ChartType } from './data.ts'
import { EDGE_WIDTH, MARKER_EDGE_WIDTH, MARKER_HALO_WIDTH } from './paint.ts'
import { edgeVar, fillVar, SERIES_NAMES } from './palettes.ts'
import PlaytimeChart from './PlaytimeChart.vue'
import { PICTURE } from './png.ts'
import { KEY_HEIGHT, KEY_WIDTH, LABEL_SIZE, LEGEND } from './scene.ts'
import { chartData, manyRows } from './testData.ts'

const LONG = 'The Very Long Chronicle of the Forgotten Lighthouse Keepers <b>Edition</b>'
const data = chartData(
  [
    [3, 2, 1],
    [0, 0, 0],
    [1, 0, 0.5],
  ],
  { names: ['Hades', LONG], today: '2026-12-15' },
)
const show = (type: ChartType = 'bar', shown: ChartData = data) =>
  mount(PlaytimeChart, { props: { data: shown, type } })

afterEach(() => vi.unstubAllGlobals())

describe('PlaytimeChart', () => {
  it('is one picture, named by the caption with the range and the total', () => {
    const wrapper = show()
    const caption = wrapper.get('figcaption')
    expect(caption.text()).toMatch(/^Playtime per day, 14 to 16 .* 2026: 7 h 30 m$/)
    const svg = wrapper.get('svg.chart')
    expect(svg.attributes('role')).toBe('img')
    expect(svg.attributes('aria-labelledby')).toBe(caption.attributes('id'))
    expect(svg.attributes('tabindex')).toBeUndefined()
  })

  it('lists the games in the order of the stack, with their times and their full names', () => {
    const entries = show().findAll('.legend__entry')
    expect(entries.map((e) => e.get('.legend__name').text())).toEqual([
      'Hades',
      LONG,
      'Other games',
    ])
    expect(entries.map((e) => e.get('.legend__time').text())).toEqual([
      '4 h 0 m',
      '2 h 0 m',
      '1 h 30 m',
    ])
    expect(entries[1]!.get('.legend__name').attributes('title')).toBe(LONG)
    expect(entries[2]!.get('.legend__name').attributes('title')).toBe('3 other games')
    expect(entries.every((e) => e.get('svg').attributes('aria-hidden') === 'true')).toBe(true)
  })

  it('draws the bars with classes, and says each one in its tooltip', () => {
    const bars = show().findAll('.column .bar')
    expect(bars.map((b) => b.classes().find((c) => c.startsWith('series-')))).toEqual([
      'series-1',
      'series-2',
      'series-other',
      'series-1',
      'series-other',
    ])
    expect(bars[0]!.get('title').text()).toMatch(/^Hades: 3 h 0 m\n.*14.*2026$/)
  })

  it('has a tooltip on every column, the empty one too', () => {
    const titles = show()
      .findAll('.column')
      .map((c) => c.get('title').text())
    expect(titles).toHaveLength(3)
    expect(titles[0]).toContain('6 h 0 m\nHades: 3 h 0 m\n')
    expect(titles[1]).toMatch(/2026: 0 m$/)
  })

  it('draws the lines with a marker, and a tooltip for each played point', () => {
    const wrapper = show('line')
    expect(wrapper.findAll('.chart > .line')).toHaveLength(3)
    expect(wrapper.findAll('.chart > .marker')).toHaveLength(5)
    expect(wrapper.findAll('circle.hit title')).toHaveLength(5)
    expect(wrapper.findAll('.legend .marker')).toHaveLength(3)
  })

  it('holds every number in a table', () => {
    const table = show().get('details table')
    const cells = (row: string) =>
      table.findAll(row).map((r) => r.findAll('th, td').map((c) => c.text()))
    expect(cells('thead tr')).toEqual([['Date', 'Hades', LONG, 'Other games', 'Total']])
    expect(cells('tbody tr').map((r) => r.slice(1))).toEqual([
      ['3 h 0 m', '2 h 0 m', '1 h 0 m', '6 h 0 m'],
      ['0 m', '0 m', '0 m', '0 m'],
      ['1 h 0 m', '0 m', '30 m', '1 h 30 m'],
    ])
    expect(cells('tfoot tr')).toEqual([['Total', '4 h 0 m', '2 h 0 m', '1 h 30 m', '7 h 30 m']])
    expect(table.findAll('tbody th').every((h) => h.attributes('scope') === 'row')).toBe(true)
    expect(table.findAll('thead th').every((h) => h.attributes('scope') === 'col')).toBe(true)
    expect(show().get('summary').text()).toBe('Show as table')
  })

  it('lets the keyboard scroll the table, in a region with a name', () => {
    const wrapper = show()
    const region = wrapper.get('.table-scroll')
    expect(region.attributes()).toMatchObject({ role: 'region', tabindex: '0' })
    expect(region.attributes('aria-labelledby')).toBe(wrapper.get('caption').attributes('id'))
  })

  it('says week and month for the longer units', () => {
    const month = show('bar', chartData([[1, 0]], { unit: 'month', from: '2026-11-01' }))
    expect(month.get('figcaption').text()).toMatch(/^Playtime per month, /)
    expect(month.get('thead th').text()).toBe('Month')
    expect(month.get('tbody th').text()).toMatch(/^\S+ 2026$/)
  })

  it('writes no style attribute and no markup from a name', () => {
    for (const type of ['bar', 'line'] as const) {
      const wrapper = show(type, chartData(manyRows(60, 10), { names: Array(10).fill(LONG) }))
      expect(wrapper.element.querySelectorAll('[style]')).toHaveLength(0)
      expect(wrapper.element.querySelectorAll('b')).toHaveLength(0)
    }
  })

  it('follows the width that it has on the page', async () => {
    let resize!: (width: number) => void
    const disconnect = vi.fn<() => void>()
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: (entries: { contentRect: { width: number } }[]) => void) {
          resize = (width) => callback([{ contentRect: { width } }])
        }
        observe() {}
        disconnect = disconnect
      },
    )
    const wrapper = show()
    resize(331.6)
    await nextTick()
    expect(wrapper.get('svg.chart').attributes('viewBox')).toBe('0 0 332 240')
    // A hidden chart has no width. It keeps the last one.
    resize(0)
    await nextTick()
    expect(wrapper.get('svg.chart').attributes('viewBox')).toBe('0 0 332 240')
    wrapper.unmount()
    expect(disconnect).toHaveBeenCalled()
  })
})

describe('the style block', () => {
  const source = readFileSync(join(import.meta.dirname, 'PlaytimeChart.vue'), 'utf8')
  const style = /<style scoped>([\s\S]*)<\/style>/
    .exec(source)![1]!
    .replace(/\/\*[\s\S]*?\*\//g, '')
  const rule = (selector: string): Record<string, string> => {
    const body = style.split('}').find((part) => part.split('{')[0]!.trim() === selector)
    if (body === undefined) throw new Error(`No rule ${selector}`)
    const lines = body.split('{')[1]!.split(';')
    return Object.fromEntries(
      lines.filter((l) => l.includes(':')).map((l) => l.split(/:(.*)/s).map((p) => p.trim())),
    ) as Record<string, string>
  }

  it('has the sizes of the picture', () => {
    expect(rule('.label')['font-size']).toBe(`${LABEL_SIZE}px`)
    expect(rule('.label--today')['font-weight']).toBe('600')
    expect(rule('.figure').gap).toBe(`${PICTURE.gap}px`)
    expect(rule('.figure__caption')).toMatchObject({
      'font-size': `${PICTURE.titleSize}px`,
      'line-height': `${PICTURE.titleLine}px`,
      'font-weight': '600',
    })
    expect(rule('.legend')).toMatchObject({
      'font-size': `${LEGEND.size}px`,
      'line-height': `${LEGEND.rowHeight}px`,
      'column-gap': `${LEGEND.gap}px`,
      'grid-template-columns': `repeat(auto-fill, minmax(min(${LEGEND.minCell}px, 100%), 1fr))`,
    })
    const key = rule('.legend__key')
    expect(key).toMatchObject({ width: `${KEY_WIDTH}px`, height: `${KEY_HEIGHT}px` })
    expect(KEY_WIDTH + Number.parseInt(key['margin-right']!, 10)).toBe(LEGEND.key)
    expect(rule('.legend__time')['margin-left']).toBe(`${LEGEND.timeGap}px`)
    expect(rule('.bar')['stroke-width']).toBe(String(EDGE_WIDTH))
    expect(rule('.marker__halo')['stroke-width']).toBe(String(MARKER_HALO_WIDTH))
    expect(rule('.marker__shape')['stroke-width']).toBe(String(MARKER_EDGE_WIDTH))
  })

  it('has the fill and the edge of every series', () => {
    for (const name of SERIES_NAMES) {
      expect(rule(`.series-${name}`)).toEqual({
        '--series-fill': `var(${fillVar(name)})`,
        '--series-edge': `var(${edgeVar(name)})`,
      })
    }
  })

  it('draws text and axes in colors that the contrast table covers, on the panel', () => {
    expect(rule('.label').fill).toBe('var(--color-text-muted)')
    expect(rule('.label--today').fill).toBe('var(--color-text)')
    expect(rule('.axis').stroke).toBe('var(--color-text-muted)')
    // The border color is for the grid only: decoration, as around a panel.
    const used = new Set([...style.matchAll(/var\((--color-[\w-]+)\)/g)].map((m) => m[1]))
    expect([...used].toSorted()).toEqual([
      '--color-border',
      '--color-surface',
      '--color-text',
      '--color-text-muted',
    ])
    expect(style.match(/--color-border/g)).toHaveLength(1)
    expect(rule('.grid').stroke).toBe('var(--color-border)')
    for (const cssVar of ['--color-text', '--color-text-muted']) {
      const token = TOKENS.find((t) => t.cssVar === cssVar)!.path
      const pair = CONTRAST_PAIRS.find(
        (p) => p.foreground === token && p.background === 'colors.surface',
      )
      expect(pair?.minimum).toBe(4.5)
    }
    expect(style).not.toMatch(/gradient|opacity|:hover|transition|animation|filter/)
  })
})
