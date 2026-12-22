import { DEFAULT_PALETTE } from '@gtt/ui/chart'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { builtinPalettes, commands, emit, fail, ok, resetCore } from '../test/core'
import { deferred } from '../test/deferred'
import { alerts, button, field, hasButton, text } from '../test/dom'
import { SAVE_DELAY_MS } from './palette/usePaletteEditor'
import PalettesSection from './PalettesSection.vue'

vi.mock('../bindings', () => import('../test/core'))

const [pastel, vivid] = builtinPalettes()
const mine = {
  ...pastel!,
  id: 'own-1',
  name: 'Mine',
  is_builtin: false,
}
const list = () => [pastel!, vivid!, mine]

let wrapper: ReturnType<typeof mount> | undefined

beforeEach(() => {
  resetCore()
  commands.palettesList.mockResolvedValue(ok(list()))
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
})
afterEach(() => {
  wrapper?.unmount()
  wrapper = undefined
  vi.useRealTimers()
  vi.restoreAllMocks()
})

async function open(): Promise<void> {
  wrapper = mount(PalettesSection, { attachTo: document.body })
  await flushPromises()
}
const rows = () => [...document.querySelectorAll('ul[aria-label="Chart palettes"] > li')]
const radios = () =>
  rows().map((row) => row.querySelector<HTMLInputElement>('input[type="radio"]')!)
const inUse = () =>
  rows()
    .filter((row) => row.textContent?.includes('In use'))
    .map((row) => row.querySelector('label')?.textContent?.trim())
const click = async (name: string | RegExp) => {
  await button(name).trigger('click')
  await flushPromises()
}

const names = (i: number) =>
  [...rows()[i]!.querySelectorAll('button')].map((b) => b.getAttribute('aria-label'))

describe('the list', () => {
  it('shows each palette with its colors, marks the built-in ones and the one in use', async () => {
    await open()
    expect(rows().map((r) => r.querySelector('label')?.textContent?.trim())).toEqual([
      'Pastel',
      'Vivid',
      'Mine',
    ])
    expect(rows().map((r) => r.textContent?.includes('Built-in'))).toEqual([true, true, false])
    expect(rows().map((r) => r.querySelectorAll('.strip rect').length)).toEqual([10, 10, 10])
    expect(inUse()).toEqual(['Pastel'])
    expect(radios().map((r) => r.checked)).toEqual([true, false, false])
  })

  it('offers only duplicate for a built-in palette', async () => {
    await open()
    expect(names(0)).toEqual(['Duplicate “Pastel”'])
    expect(names(2)).toEqual(['Edit “Mine”', 'Duplicate “Mine”', 'Rename “Mine”', 'Delete “Mine”'])
  })

  it('chooses a palette, and the default one as no choice', async () => {
    commands.palettesSetActive.mockResolvedValue(ok(null))
    await open()
    commands.palettesActive.mockResolvedValue(ok({ selected_id: mine.id, palette: mine }))
    radios()[2]!.click()
    await flushPromises()
    expect(commands.palettesSetActive).toHaveBeenLastCalledWith('own-1')
    expect(inUse()).toEqual(['Mine'])

    commands.palettesActive.mockResolvedValue(ok({ selected_id: null, palette: pastel }))
    radios()[0]!.click()
    await flushPromises()
    expect(commands.palettesSetActive).toHaveBeenLastCalledWith(null)
  })

  it('keeps the stored choice and says why when it is refused', async () => {
    commands.palettesSetActive.mockResolvedValue(fail('internal.database', 'Database error'))
    await open()
    radios()[1]!.click()
    await flushPromises()
    expect(radios()[0]!.checked).toBe(true)
    expect(alerts()).toEqual(['The palette could not be changed. Database error'])
  })

  it('duplicates, and renames with the reason when the name is taken', async () => {
    commands.palettesDuplicate.mockResolvedValue(ok(mine))
    await open()
    await click('Duplicate “Vivid”')
    expect(commands.palettesDuplicate).toHaveBeenCalledWith(vivid!.id, null)

    await click('Rename “Mine”')
    commands.palettesUpdate.mockResolvedValue(fail('palette.conflict'))
    await field('New name of “Mine”').setValue('Vivid')
    await document.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }))
    await flushPromises()
    expect(commands.palettesUpdate).toHaveBeenLastCalledWith('own-1', { name: 'Vivid' })
    expect(alerts()).toEqual(['A palette with this name exists already. Choose another name.'])

    await click('Cancel')
    expect(document.querySelector('form')).toBeNull()
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Rename “Mine”')
  })

  it('deletes after the confirmation, and says when it is the palette in use', async () => {
    commands.palettesDelete.mockResolvedValue(ok(null))
    commands.palettesActive.mockResolvedValue(ok({ selected_id: mine.id, palette: mine }))
    await open()
    await click('Delete “Mine”')
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      'It is the palette in use.',
    )
    expect(commands.palettesDelete).not.toHaveBeenCalled()
    await click('Cancel')
    await click('Delete “Mine”')
    commands.palettesList.mockResolvedValue(ok([pastel, vivid]))
    commands.palettesActive.mockResolvedValue(ok({ selected_id: null, palette: pastel }))
    await click('Delete palette')
    expect(commands.palettesDelete).toHaveBeenCalledWith('own-1')
    expect(rows()).toHaveLength(2)
    expect(inUse()).toEqual(['Pastel'])
  })

  it('says nothing about use for another palette, and why a delete failed', async () => {
    commands.palettesDelete.mockResolvedValue(fail('palette.not_found'))
    await open()
    await click('Delete “Mine”')
    expect(document.querySelector('[role="dialog"]')?.textContent).not.toContain('in use')
    await click('Delete palette')
    expect(alerts()).toEqual(['This palette no longer exists. It may have been deleted.'])
    expect(document.querySelector('[role="dialog"]')).toBeNull()
  })

  it('loads again on the events, and says that a load failed', async () => {
    commands.palettesList.mockResolvedValue(fail('internal.database', 'Database error'))
    await open()
    expect(alerts()[0]).toContain('Your chart palettes could not be loaded. Database error')
    commands.palettesList.mockResolvedValue(ok(list()))
    await click('Try again')
    expect(rows()).toHaveLength(3)
    for (const event of ['palettes-changed', 'core-resync'] as const) {
      commands.palettesList.mockResolvedValue(ok([pastel]))
      emit(event)
      await flushPromises()
      expect(rows()).toHaveLength(1)
      commands.palettesList.mockResolvedValue(ok(list()))
      emit(event)
      await flushPromises()
      expect(rows()).toHaveLength(3)
    }
  })

  it('drops a late answer of an older load', async () => {
    await open()
    const slow = deferred<unknown>()
    commands.palettesList.mockReturnValueOnce(slow.promise)
    emit('palettes-changed')
    emit('palettes-changed')
    await flushPromises()
    slow.resolve(ok([pastel]))
    await flushPromises()
    expect(rows()).toHaveLength(3)
  })
})

const status = () => text(document.querySelector('.editor [role="status"]')!)
const colorField = (n: number) => field(`Color ${n}`)
const wait = async (ms = SAVE_DELAY_MS) => {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}
const stored = (next: readonly string[]) => ok({ ...mine, colors: next })
async function edit(): Promise<void> {
  await open()
  await click('Edit “Mine”')
}

const colors = DEFAULT_PALETTE.colors
const changed = (i: number, color: string) => colors.map((c, n) => (n === i ? color : c))

describe('the editor', () => {
  it('saves all colors a moment after the last change', async () => {
    commands.palettesUpdate.mockResolvedValue(stored(changed(0, '#222222')))
    await edit()
    expect(document.activeElement?.textContent).toBe('Edit “Mine”')
    await colorField(1).setValue('#111111')
    await wait(SAVE_DELAY_MS - 1)
    await colorField(1).setValue('#222222')
    expect(status()).toBe('Saving soon…')
    await wait(SAVE_DELAY_MS - 1)
    expect(commands.palettesUpdate).not.toHaveBeenCalled()
    await wait(1)
    expect(commands.palettesUpdate).toHaveBeenCalledExactlyOnceWith('own-1', {
      colors: changed(0, '#222222'),
    })
    expect(status()).toBe('All changes are saved.')
  })

  it('saves nothing for a text that is no color', async () => {
    await edit()
    await colorField(1).setValue('#12')
    await wait(10 * SAVE_DELAY_MS)
    expect(commands.palettesUpdate).not.toHaveBeenCalled()
  })

  it('does not overlap saves, and sends what came in while one ran', async () => {
    const first = deferred<unknown>()
    commands.palettesUpdate
      .mockReturnValueOnce(first.promise)
      .mockResolvedValue(stored(changed(0, '#222222')))
    await edit()
    await colorField(1).setValue('#111111')
    await wait()
    await colorField(1).setValue('#222222')
    await wait()
    expect(commands.palettesUpdate).toHaveBeenCalledTimes(1)
    first.resolve(stored(changed(0, '#111111')))
    await flushPromises()
    expect(commands.palettesUpdate).toHaveBeenCalledTimes(2)
    // The older answer did not replace the newer text.
    expect((colorField(1).element as HTMLInputElement).value).toBe('#222222')
    expect(status()).toBe('All changes are saved.')
  })

  it('keeps the draft and says why a save failed, and Done tries again', async () => {
    commands.palettesUpdate.mockResolvedValueOnce(fail('internal.database', 'Database error'))
    await edit()
    await colorField(1).setValue('#111111')
    await wait()
    expect(alerts()).toContain('The changes could not be saved. Database error')
    expect(status()).toBe('Not saved.')

    commands.palettesUpdate.mockResolvedValueOnce(fail('internal.database', 'Database error'))
    await click('Done')
    expect(document.querySelector('.editor')).not.toBeNull()

    commands.palettesUpdate.mockResolvedValue(stored(changed(0, '#111111')))
    await click('Done')
    expect(document.querySelector('.editor')).toBeNull()
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Edit “Mine”')
  })

  it('reverts to the colors of the opening, also the text that was no color', async () => {
    commands.palettesUpdate.mockResolvedValue(stored(colors))
    await edit()
    await colorField(1).setValue('#111111')
    await colorField(2).setValue('nonsense')
    await click('Revert changes')
    expect(commands.palettesUpdate).toHaveBeenLastCalledWith('own-1', { colors: [...colors] })
    expect((colorField(1).element as HTMLInputElement).value).toBe(colors[0])
    expect((colorField(2).element as HTMLInputElement).value).toBe(colors[1])
  })

  it('saves what is waiting when the page closes', async () => {
    commands.palettesUpdate.mockResolvedValue(stored(changed(0, '#111111')))
    await edit()
    await colorField(1).setValue('#111111')
    wrapper!.unmount()
    wrapper = undefined
    expect(commands.palettesUpdate).toHaveBeenCalledOnce()
  })

  it('closes when its palette is deleted', async () => {
    await edit()
    commands.palettesList.mockResolvedValue(ok([pastel, vivid]))
    emit('palettes-changed')
    await flushPromises()
    expect(document.querySelector('.editor')).toBeNull()
    expect(hasButton('Edit “Mine”')).toBe(false)
  })
})
