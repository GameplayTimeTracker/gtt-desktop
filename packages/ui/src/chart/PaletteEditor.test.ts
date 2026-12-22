import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { applyTheme, DARK_THEME, LIGHT_THEME } from '../theme/index.ts'
import PaletteEditor from './PaletteEditor.vue'
import PaletteStrip from './PaletteStrip.vue'
import { BUILTIN_PALETTES, DEFAULT_PALETTE } from './palettes.ts'
import { warningText } from './warningText.ts'

const colors = DEFAULT_PALETTE.colors
const root = document.documentElement
let wrapper: ReturnType<typeof show> | undefined

const show = (list: readonly string[] = colors) =>
  mount(PaletteEditor, {
    props: { name: 'Mine', colors: list, theme: DARK_THEME },
    attachTo: document.body,
  })
const texts = () => wrapper!.findAll('input[type="text"]')
const chart = () => wrapper!.get('.preview').element as HTMLElement
const emitted = () => wrapper!.emitted<[string[]]>('update:colors') ?? []

afterEach(() => {
  wrapper?.unmount()
  wrapper = undefined
  root.removeAttribute('style')
})

const edge = () => chart().style.getPropertyValue('--chart-edge-1')

describe('PaletteEditor', () => {
  it('has a text field and a picker for each of the ten colors, labelled by its rank', () => {
    wrapper = show()
    expect(wrapper.get('legend').text()).toBe('Colors of “Mine”')
    expect(wrapper.text()).toContain('Color 1 belongs to the most played game')
    expect(wrapper.findAll('label').map((l) => l.text())).toEqual(
      colors.map((_, i) => `Color ${i + 1}`),
    )
    expect(texts().map((f) => (f.element as HTMLInputElement).value)).toEqual(colors)
    const pickers = wrapper.findAll('input[type="color"]')
    expect(pickers).toHaveLength(10)
    expect(pickers[0]!.attributes('aria-label')).toBe('Color 1: choose a color')
  })

  it('emits the whole list with the changed color, from the text and from the picker', async () => {
    wrapper = show()
    await texts()[2]!.setValue('#112233')
    expect(emitted().at(-1)![0]).toEqual(colors.map((c, i) => (i === 2 ? '#112233' : c)))
    await wrapper.findAll('input[type="color"]')[0]!.setValue('#abcdef')
    expect(emitted().at(-1)![0][0]).toBe('#ABCDEF')
    expect((texts()[0]!.element as HTMLInputElement).value).toBe('#ABCDEF')
  })

  it('neither emits nor shows in the preview a text that is no color', async () => {
    wrapper = show()
    for (const text of ['#12', 'red', '#1234567', '#GGGGGG', '#123456FF']) {
      await texts()[0]!.setValue(text)
      expect(texts()[0]!.attributes('aria-invalid')).toBe('true')
      expect(wrapper.get('[role="alert"]').text()).toContain('Not saved.')
    }
    expect(emitted()).toEqual([])
    expect(chart().style.getPropertyValue('--chart-1')).toBe(colors[0]!.toLowerCase())
  })

  it('draws the preview in the draft colors, and leaves the page’s palette alone', async () => {
    root.style.setProperty('--chart-1', '#000000')
    wrapper = show()
    expect(chart().style.getPropertyValue('--chart-1')).toBe(colors[0]!.toLowerCase())
    await wrapper.setProps({ colors: ['#112233', ...colors.slice(1)] })
    await nextTick()
    expect(chart().style.getPropertyValue('--chart-1')).toBe('#112233')
    expect(root.style.getPropertyValue('--chart-1')).toBe('#000000')
    // Ten games and the others, so that every color shows.
    expect(wrapper.findAll('.legend__name')).toHaveLength(11)
  })

  it('writes the edges of the preview again when the theme of the page changes', async () => {
    const stop = applyTheme(DARK_THEME, {}, root)
    wrapper = show()
    const dark = edge()
    const light = applyTheme(LIGHT_THEME, {}, root)
    await vi.waitFor(() => expect(edge()).not.toBe(dark))
    light()
    stop()
  })

  it('switches the preview between bars and lines', async () => {
    wrapper = show()
    expect(wrapper.findAll('svg.chart path.line')).toHaveLength(0)
    await wrapper
      .findAll('button')
      .find((b) => b.text() === 'Line')!
      .trigger('click')
    expect(wrapper.findAll('svg.chart path.line').length).toBeGreaterThan(0)
  })

  it('lists warnings that name the colors, and still emits', async () => {
    wrapper = show()
    expect(wrapper.find('.warnings').exists()).toBe(false)
    await wrapper.setProps({ colors: [colors[0]!, colors[0]!, ...colors.slice(2)] })
    const notice = wrapper.get('.warnings')
    expect(notice.text()).toContain('saved all the same')
    expect(notice.findAll('li').map((li) => li.text())).toContain(
      `Colors 1 (${colors[0]}) and 2 (${colors[0]}) look alike.`,
    )
    await texts()[3]!.setValue('#000000')
    expect(emitted()).toHaveLength(1)
  })

  it('shows five warnings of many, and the rest on request', async () => {
    wrapper = show(Array<string>(10).fill('#808080'))
    expect(wrapper.findAll('.warnings li')).toHaveLength(5)
    await wrapper.get('[aria-label^="Show "]').trigger('click')
    expect(wrapper.findAll('.warnings li').length).toBeGreaterThan(5)
  })
})

describe('warningText', () => {
  it('says which color vision cannot tell a pair apart', () => {
    expect(
      warningText({ kind: 'pair', index: 0, other: 1, visions: ['protanopia', 'deuteranopia'] }, [
        '#aa0000',
        '#00aa00',
      ]),
    ).toBe(
      'Colors 1 (#AA0000) and 2 (#00AA00) look alike with protanopia and deuteranopia (color blindness).',
    )
    expect(warningText({ kind: 'panel', index: 0 }, ['#ffffff'])).toBe(
      'Color 1 (#FFFFFF) is hard to tell from the background of the chart.',
    )
  })
})

describe('PaletteStrip', () => {
  it('is a picture of the ten colors that assistive technology skips', () => {
    const strip = mount(PaletteStrip, { props: { colors: BUILTIN_PALETTES[1]!.colors } })
    expect(strip.attributes('aria-hidden')).toBe('true')
    expect(strip.findAll('rect').map((r) => r.attributes('fill'))).toEqual(
      BUILTIN_PALETTES[1]!.colors,
    )
  })

  it('leaves a square empty for a text that is no color', () => {
    const strip = mount(PaletteStrip, { props: { colors: ['url(x)'] } })
    expect(strip.get('rect').attributes('fill')).toBe('none')
  })
})
