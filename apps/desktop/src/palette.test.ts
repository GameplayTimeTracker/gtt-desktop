import { BUILTIN_PALETTES, DEFAULT_PALETTE } from '@gtt/ui/chart'
import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { startPalette } from './palette'
import { builtinPalettes, commands, emit, fail, listenerCount, ok, resetCore } from './test/core'
import { deferred } from './test/deferred'

vi.mock('./bindings', () => import('./test/core'))

const [pastel, vivid] = BUILTIN_PALETTES
const color = (n = 1): string =>
  document.documentElement.style.getPropertyValue(`--chart-${n}`).toUpperCase()
const answer = (i: number) => ok({ selected_id: null, palette: builtinPalettes()[i] })

let stop: (() => void) | undefined

beforeEach(() => resetCore())
afterEach(() => {
  stop?.()
  stop = undefined
  document.documentElement.removeAttribute('style')
  vi.restoreAllMocks()
})

describe('startPalette', () => {
  it('has colors at once, then the palette in use, and follows its events', async () => {
    commands.palettesActive.mockResolvedValue(answer(1))
    stop = startPalette()
    expect(color()).toBe(DEFAULT_PALETTE.colors[0])
    await flushPromises()
    expect(color()).toBe(vivid!.colors[0])

    commands.palettesActive.mockResolvedValue(answer(0))
    emit('palettes-changed', { active_id: pastel!.id })
    await flushPromises()
    expect(color(10)).toBe(pastel!.colors[9])

    commands.palettesActive.mockResolvedValue(answer(1))
    emit('core-resync')
    await flushPromises()
    expect(color()).toBe(vivid!.colors[0])
  })

  it('keeps the colors that it has when a load fails', async () => {
    const log = vi.spyOn(console, 'error').mockImplementation(() => {})
    commands.palettesActive.mockResolvedValue(answer(1))
    stop = startPalette()
    await flushPromises()
    commands.palettesActive.mockResolvedValue(fail('internal.database', 'Database error'))
    emit('palettes-changed')
    await flushPromises()
    expect(color()).toBe(vivid!.colors[0])
    expect(log).toHaveBeenCalledOnce()
  })

  it('drops a late answer of an older load', async () => {
    const slow = deferred<unknown>()
    commands.palettesActive.mockReturnValueOnce(slow.promise).mockResolvedValue(answer(1))
    stop = startPalette()
    await flushPromises()
    emit('palettes-changed')
    await flushPromises()
    slow.resolve(answer(0))
    await flushPromises()
    expect(color()).toBe(vivid!.colors[0])
  })

  it('stops listening, also while the first load runs', async () => {
    const slow = deferred<unknown>()
    commands.palettesActive.mockReturnValue(slow.promise)
    stop = startPalette()
    await flushPromises()
    stop()
    slow.resolve(answer(1))
    await flushPromises()
    expect(color()).toBe(DEFAULT_PALETTE.colors[0])
    expect(listenerCount('palettes-changed')).toBe(0)
  })
})
