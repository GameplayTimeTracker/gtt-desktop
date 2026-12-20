import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { userGame } from '../cloud/fixtures'
import { localDateTimeFormatter } from '../game/localTime'
import { resetStores } from '../stores'
import { mountApp } from '../test/app'
import { alerts, button, hasButton, link, text } from '../test/dom'
import { commands, fail, ok, resetCore } from '../test/core'
import { detail } from '../test/fixtures'
import { useTimeZone } from '../test/timezone'

vi.mock('../bindings', () => import('../test/core'))

useTimeZone('America/New_York')

let app: Awaited<ReturnType<typeof mountApp>>
beforeEach(async () => {
  resetCore()
  commands.gamesAddViaPicker.mockResolvedValue(ok(detail({ id: 'g7', name: 'Hades II' })))
  app = await mountApp('/')
})
afterEach(() => {
  app.wrapper.unmount()
  resetStores()
})

const addGame = async () => {
  await button('Add game').trigger('click')
  await flushPromises()
}
const dialog = (): HTMLElement | null => document.body.querySelector('[role="dialog"]')
const hades = userGame({
  id: 'u1',
  display_name: 'Hades',
  snapshot_count: 3,
  latest_snapshot_at: '2026-12-14T20:00:00Z',
})
const celeste = userGame({
  id: 'u2',
  display_name: 'Celeste',
  snapshot_count: 1,
  latest_snapshot_at: '2026-12-01T10:00:00Z',
})

describe('the add-game step', () => {
  it('asks nothing when the core has no game to offer', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([]))
    await addGame()
    expect(commands.cloudRestorableUserGames).toHaveBeenCalledTimes(1)
    expect(dialog()).toBeNull()
    expect(text()).toContain('Added “Hades II”.')
  })

  it('asks nothing when the picker is closed', async () => {
    commands.gamesAddViaPicker.mockResolvedValue(ok(null))
    await addGame()
    expect(commands.cloudRestorableUserGames).not.toHaveBeenCalled()
    expect(dialog()).toBeNull()
  })

  it('asks nothing, and shows no error, when the list cannot be read', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(fail('cloud.unreachable'))
    await addGame()
    expect(dialog()).toBeNull()
    expect(alerts()).toEqual([])
    expect(text()).toContain('Added “Hades II”.')
  })

  it('lists the games with the date of their newest snapshot', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([hades, celeste]))
    await addGame()
    expect(dialog()?.getAttribute('aria-modal')).toBe('true')
    const words = text(dialog()!)
    expect(words).toContain('Restore saves from an existing game?')
    expect(words).toContain('Hades')
    expect(words).toContain(
      `3 backups, newest ${localDateTimeFormatter()(Date.parse(hades.latest_snapshot_at!))}`,
    )
    expect(words).toContain('Celeste')
    expect(words).toContain('1 backup, newest')
    expect(hasButton('Skip')).toBe(true)
  })

  it('links the new game to the picked one, and says what comes next', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([hades, celeste]))
    commands.cloudGameMap.mockResolvedValue(ok({ outcome: 'mapped', user_game: hades }))
    await addGame()
    await button('Use this game: Hades').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledTimes(1)
    expect(commands.cloudGameMap).toHaveBeenCalledWith('g7', {
      kind: 'user_game',
      user_game_id: 'u1',
    })
    expect(text(dialog()!)).toContain('“Hades II” is linked to “Hades”')
    expect(text(dialog()!)).toContain('save folder')
    expect(link('Open the game', dialog()!).attributes('href')).toBe('/games/g7')
    await button('Close', dialog()!).trigger('click')
    expect(dialog()).toBeNull()
  })

  it('keeps the list open with an alert when the mapping fails', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([hades]))
    commands.cloudGameMap.mockResolvedValue(fail('cloud.user_game_not_found'))
    await addGame()
    await button('Use this game: Hades').trigger('click')
    await flushPromises()
    expect(alerts(dialog()!)).toEqual([
      'That game is no longer on the server. The list was reloaded.',
    ])
    expect(hasButton('Skip')).toBe(true)
  })

  it('keeps the list when the native dialog of a remap is declined', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([hades]))
    commands.cloudGameMap.mockResolvedValue(ok({ outcome: 'declined' }))
    await addGame()
    await button('Use this game: Hades').trigger('click')
    await flushPromises()
    expect(commands.cloudGameMap).toHaveBeenCalledTimes(1)
    expect(text(dialog()!)).not.toContain('is linked to')
    expect(alerts(dialog()!)).toEqual([])
    expect(hasButton('Use this game: Hades')).toBe(true)
  })

  it('does nothing for Skip', async () => {
    commands.cloudRestorableUserGames.mockResolvedValue(ok([hades]))
    await addGame()
    await button('Skip', dialog()!).trigger('click')
    expect(dialog()).toBeNull()
    expect(commands.cloudGameMap).not.toHaveBeenCalled()
    expect(text()).toContain('Added “Hades II”.')
  })

  it('does not come back on the next add that has nothing to offer', async () => {
    commands.cloudRestorableUserGames.mockResolvedValueOnce(ok([hades]))
    await addGame()
    await button('Skip', dialog()!).trigger('click')
    commands.cloudRestorableUserGames.mockResolvedValue(ok([]))
    await addGame()
    expect(dialog()).toBeNull()
  })
})
