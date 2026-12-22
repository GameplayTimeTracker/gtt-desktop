import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { commands, fail, ok, resetCore } from '../test/core'
import { alerts, button, field, hasButton, text } from '../test/dom'
import { see } from '../test/intersection'
import { userGame } from './fixtures'
import IdentifyDialog from './IdentifyDialog.vue'

vi.mock('../bindings', () => import('../test/core'))

let wrapper: ReturnType<typeof mount>

async function open() {
  wrapper = mount(IdentifyDialog, {
    props: { gameId: 'g1', gameName: 'Hades' },
    attachTo: document.body,
  })
  await flushPromises()
  return wrapper
}

const a = userGame({ id: 'u1', display_name: 'Hades' })
const b = userGame({ id: 'u2', display_name: 'Celeste', sgdb_id: 3 })

beforeEach(() => {
  resetCore()
  commands.cloudGameCandidates.mockResolvedValue(ok({ outcome: 'needs_decision', candidates: [a] }))
  commands.cloudUserGames.mockResolvedValue(ok([a, b]))
  commands.cloudGameMap.mockResolvedValue(ok({ outcome: 'mapped', user_game: a }))
  commands.assetsSgdbSearch.mockResolvedValue(
    ok([{ id: 1245, name: 'Hades II', year: 2024, verified: true }]),
  )
})
afterEach(() => wrapper.unmount())

describe('the Identify game dialog', () => {
  it('starts with the warning, then the candidates and all user games', async () => {
    await open()
    expect(text(wrapper.element)).toContain('attaches this game to the wrong shared stats')
    expect(text(wrapper.element).indexOf('wrong shared stats')).toBeLessThan(
      text(wrapper.element).indexOf('Suggested by the server'),
    )
    expect(hasButton('Use Hades, suggested by the server')).toBe(true)
    expect(hasButton('Use Celeste')).toBe(true)
  })

  it('maps a candidate as a user game', async () => {
    await open()
    await button('Use Hades, suggested by the server').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledWith('g1', {
      kind: 'user_game',
      user_game_id: 'u1',
    })
    expect(wrapper.emitted('changed')).toBeTruthy()
    expect(wrapper.emitted('close')).toBeTruthy()
  })

  it('stays open and changes nothing when the native dialog is declined', async () => {
    commands.cloudGameMap.mockResolvedValue(ok({ outcome: 'declined' }))
    await open()
    await button('Use Celeste').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledWith('g1', {
      kind: 'user_game',
      user_game_id: 'u2',
    })
    expect(wrapper.emitted('changed')).toBeFalsy()
    expect(wrapper.emitted('close')).toBeFalsy()
    expect(alerts(wrapper.element)).toEqual([])
    expect(hasButton('Use Celeste')).toBe(true)
  })

  it('filters the user games', async () => {
    await open()
    await field('Filter your games').setValue('cel')
    expect(hasButton('Use Celeste')).toBe(true)
    expect(hasButton('Use Hades')).toBe(false)
    await field('Filter your games').setValue('zzz')
    expect(text(wrapper.element)).toContain('No game matches')
  })

  it('searches SteamGridDB and maps the pick by SGDB ID', async () => {
    await open()
    await button('Search').trigger('click')
    await flushPromises()
    expect(commands.assetsSgdbSearch).toHaveBeenCalledWith('Hades')
    await button('Use Hades II (2024)').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledWith('g1', { kind: 'sgdb', sgdb_id: 1245 })
  })

  it('says that search is off when there is no key', async () => {
    commands.assetsSgdbSearch.mockResolvedValue(fail('sgdb.no_key'))
    await open()
    await button('Search').trigger('click')
    await flushPromises()
    expect(text(wrapper.element)).toContain('SteamGridDB search is off')
  })

  it('keeps the game as unidentified', async () => {
    await open()
    await button('Keep as unidentified').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledWith('g1', { kind: 'unidentified' })
  })

  it('names the other game on game.conflict and stays open', async () => {
    commands.cloudGameMap.mockResolvedValue(
      fail('game.conflict', 'Another game, “Hades 2”, already has this SteamGridDB ID.'),
    )
    await open()
    await button('Use Hades, suggested by the server').trigger('click')
    await flushPromises()
    expect(alerts().join(' ')).toContain('Hades 2')
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('reloads the lists on cloud.user_game_not_found', async () => {
    commands.cloudGameMap.mockResolvedValue(fail('cloud.user_game_not_found'))
    await open()
    commands.cloudUserGames.mockClear()
    await button('Use Hades, suggested by the server').trigger('click')
    await flushPromises()
    expect(alerts().join(' ')).toContain('no longer on the server')
    expect(commands.cloudUserGames).toHaveBeenCalledTimes(1)
    expect(wrapper.emitted('close')).toBeUndefined()
  })

  it('shows "Identified automatically" when the server mapped the game', async () => {
    commands.cloudGameCandidates.mockResolvedValue(ok({ outcome: 'mapped', user_game: a }))
    await open()
    expect(text(wrapper.element)).toContain('Identified automatically')
    expect(hasButton('Keep as unidentified')).toBe(false)
    expect(wrapper.emitted('changed')).toBeTruthy()
    await button('Close').trigger('click')
    expect(wrapper.emitted('close')).toBeTruthy()
  })

  it('closes on Escape', async () => {
    await open()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    expect(wrapper.emitted('close')).toBeTruthy()
  })
})

const asked = () => commands.assetsSgdbPreview.mock.calls.map((call) => call.slice(1))

describe('the icons of the Identify game dialog', () => {
  it('shows one for each row with an SGDB ID, and cancels on close', async () => {
    const identified = userGame({ id: 'u3', display_name: 'Bastion', sgdb_id: 8 })
    commands.cloudGameCandidates.mockResolvedValue(
      ok({ outcome: 'needs_decision', candidates: [identified] }),
    )
    commands.assetsSgdbPreview.mockReturnValue(new Promise(() => {}))
    await open()
    await button('Search').trigger('click')
    await flushPromises()
    see()
    // One icon for each row with an SGDB ID. Each list asks in reverse order, so the core loads its top row first:
    // the candidate (8), the user games (5254, 3), and the search result.
    expect(asked()).toEqual([
      [3, 'icon'],
      [a.sgdb_id, 'icon'],
      [8, 'icon'],
      [1245, 'icon'],
    ])
    const numbers = commands.assetsSgdbPreview.mock.calls.map((call) => call[0])
    wrapper.unmount()
    expect(commands.assetsSgdbPreviewsCancel.mock.calls.map((call) => call[0]).toSorted()).toEqual(
      [...new Set(numbers)].toSorted(),
    )
  })

  it('cancels only the old search on a new search', async () => {
    commands.assetsSgdbPreview.mockReturnValue(new Promise(() => {}))
    await open()
    see()
    const lists = commands.assetsSgdbPreview.mock.calls[0]![0]
    await button('Search').trigger('click')
    await flushPromises()
    see()
    const first = commands.assetsSgdbPreview.mock.lastCall![0]
    await button('Search').trigger('click')
    await flushPromises()
    expect(commands.assetsSgdbPreviewsCancel).toHaveBeenCalledExactlyOnceWith(first)
    expect(first).not.toBe(lists)
  })
})
