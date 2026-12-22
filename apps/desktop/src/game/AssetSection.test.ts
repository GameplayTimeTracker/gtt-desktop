import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { resetStores } from '../stores'
import { mountApp } from '../test/app'
import { commands, emit, fail, ok, resetCore } from '../test/core'
import { alerts, button, hasButton, link, text } from '../test/dom'
import { detail } from '../test/fixtures'
import { see } from '../test/intersection'

vi.mock('../bindings', () => import('../test/core'))
vi.mock('@tauri-apps/api/core', () => ({
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}))

const ICON = '/images/g1/icon.0123abcd.png'
const HERO = '/images/g1/hero.89abcdef.png'
const NEW_HERO = '/images/g1/hero.76543210.png'

let app: Awaited<ReturnType<typeof mountApp>>
beforeEach(() => {
  resetCore()
  commands.gamesGet.mockResolvedValue(ok(detail({ name: 'Hades' })))
})
afterEach(() => {
  app?.wrapper.unmount()
  resetStores()
})

async function open(game = detail({ name: 'Hades' }), key = false, proxy = false): Promise<void> {
  commands.gamesGet.mockResolvedValue(ok(game))
  commands.assetsSgdbAvailable.mockResolvedValue(ok({ key, proxy }))
  app = await mountApp('/games/g1')
}

const section = (): HTMLElement => {
  const found = document.querySelector<HTMLElement>('[aria-labelledby="assets-title"]')
  if (!found) throw new Error('no images section')
  return found
}
const hero = (): HTMLElement => section().querySelector<HTMLElement>('.hero')!
const heroStyle = (): string => hero().style.getPropertyValue('--hero')

/** Opens the Refresh menu and clicks the item. */
async function refreshWith(item: string | RegExp): Promise<void> {
  await button('Refresh images').trigger('click')
  await button(item).trigger('click')
  await flushPromises()
}

describe('the hero and the icon', () => {
  it('shows the stored hero over the default, with a name for screen readers', async () => {
    await open(detail({ icon_file: ICON, hero_file: HERO }))
    expect(heroStyle()).toBe(
      `url("asset://localhost/${HERO}") center / cover no-repeat, var(--card-background)`,
    )
    expect(hero().getAttribute('role')).toBe('img')
    expect(hero().getAttribute('aria-label')).toBe('Hero image of Hades')
    expect(section().querySelector('img')?.getAttribute('src')).toBe(`asset://localhost/${ICON}`)
  })

  it('shows the default hero, made from theme tokens, and the initial of a game with no images', async () => {
    await open(detail({ name: 'hades' }))
    expect(heroStyle()).toBe('var(--card-background)')
    expect(hero().getAttribute('aria-label')).toBe('Default hero image')
    expect(section().querySelector('img')).toBeNull()
    expect(section().textContent).toContain('This game has none, so the default shows.')
    expect(section().querySelector('.game-icon__initial')?.textContent).toBe('H')
  })

  it('has no literal color, radius or shadow in its styles', async () => {
    const files = import.meta.glob(
      [
        './AssetSection.vue',
        './AssetMenu.vue',
        './SgdbMatchSection.vue',
        './SgdbChoiceDialog.vue',
        '../sgdb/SgdbPicture.vue',
      ],
      {
        query: '?raw',
        import: 'default',
        eager: true,
      },
    )
    for (const [file, source] of Object.entries(files)) {
      const styles = (source as string).split('<style')[1] ?? ''
      expect(`${file}: ${styles}`).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i)
      expect(`${file}: ${styles}`).not.toMatch(/box-shadow:[ \t]*(?![ \t])(?!var\(|none)/)
      expect(`${file}: ${styles}`).not.toMatch(/border-radius:[ \t]*(?![ \t])(?!var\(|0)/)
    }
  })
})

describe('refreshing', () => {
  it('makes the icon from the program', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'updated', hero: null }))
    await refreshWith('Icon from the program')
    expect(commands.assetsRefresh).toHaveBeenCalledWith('g1', 'icon_from_exe')
    expect(text(section())).toContain('Updated the icon.')
    expect(alerts()).toEqual([])
  })

  it('makes the hero image from the icon, which needs an icon', async () => {
    await open()
    await button('Refresh images').trigger('click')
    const item = button('Hero image from the icon (needs an icon)')
    expect(item.attributes('disabled')).toBeDefined()
    await item.trigger('click')
    expect(commands.assetsRefresh).not.toHaveBeenCalled()
    app.wrapper.unmount()
    resetStores()

    commands.assetsRefresh.mockResolvedValue(ok({ icon: null, hero: 'updated' }))
    await open(detail({ icon_file: ICON }))
    await refreshWith('Hero image from the icon')
    expect(commands.assetsRefresh).toHaveBeenCalledWith('g1', 'hero_from_icon')
    expect(text(section())).toContain('Updated the hero image.')
  })

  it('offers SteamGridDB only when an API key is saved', async () => {
    await open(detail(), false)
    expect(commands.assetsSgdbAvailable).toHaveBeenCalled()
    await button('Refresh images').trigger('click')
    expect(hasButton(/SteamGridDB/)).toBe(false)
    expect(text(section())).toContain(
      'To download images from SteamGridDB, save an API key in Settings.',
    )
    expect(link('Settings').attributes('href')).toBe('/settings')
    app.wrapper.unmount()
    resetStores()

    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'updated', hero: 'updated' }))
    await open(detail(), true)
    expect(text(section())).not.toContain('save an API key')
    await refreshWith('Icon and hero image from SteamGridDB')
    expect(commands.assetsRefresh).toHaveBeenCalledWith('g1', 'sgdb_full')
    expect(text(section())).toContain('Updated the icon and the hero image.')
  })

  it('offers SteamGridDB through the cloud proxy without an API key', async () => {
    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'updated', hero: 'updated' }))
    await open(detail(), false, true)
    expect(text(section())).not.toContain('save an API key')
    await refreshWith('Icon and hero image from SteamGridDB')
    expect(commands.assetsRefresh).toHaveBeenCalledWith('g1', 'sgdb_full')
  })

  it('hides SteamGridDB when the sources cannot be read', async () => {
    commands.gamesGet.mockResolvedValue(ok(detail()))
    commands.assetsSgdbAvailable.mockResolvedValue(fail('internal.database', 'Database error'))
    app = await mountApp('/games/g1')
    await button('Refresh images').trigger('click')
    expect(hasButton(/SteamGridDB/)).toBe(false)
  })

  it('says when nothing changed', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'unchanged', hero: 'unchanged' }))
    await refreshWith('Icon from the program')
    expect(text(section())).toContain('The icon and the hero image are already the best ones.')
  })

  it('loads the game again after a change', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'updated', hero: null }))
    commands.gamesGet.mockClear()
    commands.gamesGet.mockResolvedValue(ok(detail({ icon_file: ICON })))
    await refreshWith('Icon from the program')
    expect(commands.gamesGet).toHaveBeenCalledWith('g1')
    expect(section().querySelector('img')?.getAttribute('src')).toBe(`asset://localhost/${ICON}`)
  })

  it('shows the core message when the program has no icon', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(
      fail('assets.no_image', 'The game has no executable or icon to take an icon from'),
    )
    await refreshWith('Icon from the program')
    expect(alerts()).toEqual(['The game has no executable or icon to take an icon from'])
  })

  it.each([
    ['sgdb.no_key', 'Save your SteamGridDB API key in Settings first.'],
    ['sgdb.unauthorized', 'SteamGridDB did not accept the API key. Check it in Settings.'],
    ['sgdb.not_found', 'SteamGridDB has no images for this game.'],
    ['sgdb.rate_limited', 'SteamGridDB asks you to slow down. Try again in a minute.'],
    ['sgdb.network', 'GTT could not connect to SteamGridDB. Check your connection and try again.'],
    ['game.not_found', 'This game no longer exists. It may have been deleted.'],
  ])('tells the user what to do for %s', async (code, message) => {
    await open(detail(), true)
    commands.assetsRefresh.mockResolvedValue(fail(code, 'raw text'))
    await refreshWith('Icon and hero image from SteamGridDB')
    expect(alerts()).toEqual([message])
  })

  it('adds a lead-in to an error it has no text for', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(fail('internal.database', 'Database error'))
    await refreshWith('Icon from the program')
    expect(alerts()).toEqual(['The icon could not be updated. Database error'])
  })

  it('disables every control while it works, and says what it does', async () => {
    await open(detail({ icon_file: ICON, hero_file: HERO }))
    let finish!: (value: unknown) => void
    commands.assetsRefresh.mockReturnValue(new Promise((resolve) => (finish = resolve)))
    await refreshWith('Icon from the program')
    expect(text(section())).toContain('Reading the icon…')
    for (const name of [
      'Choose icon…',
      'Remove icon',
      'Choose hero image…',
      'Remove hero image',
      'Refresh images',
    ]) {
      expect(button(name).attributes('disabled')).toBeDefined()
    }
    finish(ok({ icon: 'updated', hero: null }))
    await flushPromises()
    expect(button('Refresh images').attributes('disabled')).toBeUndefined()
    expect(text(section())).not.toContain('Reading the icon…')
  })

  it('clears an old message when the next action starts', async () => {
    await open()
    commands.assetsRefresh.mockResolvedValue(fail('assets.no_image', 'No icon in the program'))
    await refreshWith('Icon from the program')
    expect(alerts()).toEqual(['No icon in the program'])
    commands.assetsRefresh.mockResolvedValue(ok({ icon: 'updated', hero: null }))
    await refreshWith('Icon from the program')
    expect(alerts()).toEqual([])
  })
})

describe('custom images and removal', () => {
  it.each([
    ['Choose icon…', 'icon', 'Changed the icon.'],
    ['Choose hero image…', 'hero', 'Changed the hero image.'],
  ])('%s opens the native picker for the %s and sends no path', async (name, kind, notice) => {
    await open()
    commands.assetsSetCustomViaPicker.mockResolvedValue(ok(detail({ hero_file: HERO })))
    await button(name).trigger('click')
    await flushPromises()
    expect(commands.assetsSetCustomViaPicker).toHaveBeenCalledTimes(1)
    expect(commands.assetsSetCustomViaPicker).toHaveBeenCalledWith('g1', kind)
    expect(text(section())).toContain(notice)
  })

  it('changes nothing when the user closes the picker', async () => {
    await open()
    commands.assetsSetCustomViaPicker.mockResolvedValue(ok(null))
    commands.gamesGet.mockClear()
    await button('Choose icon…').trigger('click')
    await flushPromises()
    expect(commands.gamesGet).not.toHaveBeenCalled()
    expect(alerts()).toEqual([])
    expect(section().querySelector('.notice')).toBeNull()
  })

  it('shows why a picked file cannot be used', async () => {
    await open()
    commands.assetsSetCustomViaPicker.mockResolvedValue(
      fail('assets.invalid_image', 'The image cannot be used: it is damaged or incomplete'),
    )
    await button('Choose hero image…').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual(['The image cannot be used: it is damaged or incomplete'])
  })

  it.each([
    ['Remove icon', 'icon', 'Removed the icon.'],
    ['Remove hero image', 'hero', 'Removed the hero image.'],
  ])('%s clears the %s', async (name, kind, notice) => {
    await open(detail({ icon_file: ICON, hero_file: HERO }))
    commands.assetsClear.mockResolvedValue(ok(detail()))
    await button(name).trigger('click')
    await flushPromises()
    expect(commands.assetsClear).toHaveBeenCalledWith('g1', kind)
    expect(text(section())).toContain(notice)
  })

  it('has nothing to remove for a game without images', async () => {
    await open()
    expect(button('Remove icon').attributes('disabled')).toBeDefined()
    expect(button('Remove hero image').attributes('disabled')).toBeDefined()
    await button('Remove icon').trigger('click')
    expect(commands.assetsClear).not.toHaveBeenCalled()
  })

  it('shows a failed removal', async () => {
    await open(detail({ icon_file: ICON }))
    commands.assetsClear.mockResolvedValue(fail('internal.database', 'Database error'))
    await button('Remove icon').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual(['The icon could not be removed. Database error'])
  })
})

describe('assets-changed', () => {
  it('shows a new hero when the core says the game changed', async () => {
    await open(detail({ hero_file: HERO }))
    expect(heroStyle()).toContain(HERO)
    commands.gamesGet.mockResolvedValue(ok(detail({ hero_file: NEW_HERO })))
    emit('assets-changed', { game_id: 'g1' })
    await flushPromises()
    expect(heroStyle()).toContain(NEW_HERO)
    expect(heroStyle()).not.toContain(HERO)
  })

  it('ignores the images of another game', async () => {
    await open(detail({ hero_file: HERO }))
    commands.gamesGet.mockClear()
    emit('assets-changed', { game_id: 'g2' })
    await flushPromises()
    expect(commands.gamesGet).not.toHaveBeenCalled()
  })

  it('falls back to the default hero when the images are removed elsewhere', async () => {
    await open(detail({ icon_file: ICON, hero_file: HERO }))
    commands.gamesGet.mockResolvedValue(ok(detail()))
    emit('assets-changed', { game_id: 'g1' })
    await flushPromises()
    expect(heroStyle()).toBe('var(--card-background)')
    expect(section().querySelector('img')).toBeNull()
  })
})

describe('the answer of a SteamGridDB refresh', () => {
  it.each([
    ['updated', null, ['Updated the icon.'], []],
    [null, 'updated', ['Updated the hero image.'], []],
    ['updated', 'updated', ['Updated the icon and the hero image.'], []],
    ['unchanged', 'unchanged', ['The icon and the hero image are already the best ones.'], []],
    ['kept', 'kept', ['Kept the icon and the hero image that you picked.'], []],
    ['not_found', 'not_found', ['SteamGridDB has no icon and no hero image for this game.'], []],
    ['failed', 'failed', [], ['The icon and the hero image could not be loaded.']],
    ['kept', 'updated', ['Kept the icon that you picked. Updated the hero image.'], []],
    [
      'unchanged',
      'not_found',
      ['The icon is already the best one. SteamGridDB has no hero image for this game.'],
      [],
    ],
    ['updated', 'failed', ['Updated the icon.'], ['The hero image could not be loaded.']],
    ['failed', 'kept', ['Kept the hero image that you picked.'], ['The icon could not be loaded.']],
    [null, null, ['Nothing changed.'], []],
  ])('says for icon %s and hero %s what happened', async (icon, heroOutcome, done, failed) => {
    await open(detail(), true)
    commands.assetsRefresh.mockResolvedValue(ok({ icon, hero: heroOutcome }))
    await refreshWith('Icon and hero image from SteamGridDB')
    expect([...section().querySelectorAll('.notice')].map((p) => text(p))).toEqual(done)
    expect(alerts()).toEqual(failed)
  })
})

const ORIGIN = { picked: true, sgdb_asset_id: 12 }

describe('a picked image', () => {
  it('is tagged, and can go back to the best-rated one', async () => {
    await open(detail({ icon_file: ICON, icon_origin: ORIGIN }), true)
    expect([...section().querySelectorAll('h3 .tag')].map((t) => text(t))).toEqual([
      'Picked by you',
    ])
    expect(hasButton('Use the best-rated image (hero image)')).toBe(false)

    commands.assetsUseBest.mockResolvedValue(ok(detail()))
    commands.gamesGet.mockResolvedValue(ok(detail({ icon_file: ICON })))
    const useBest = button('Use the best-rated image (icon)')
    ;(useBest.element as HTMLElement).focus()
    await useBest.trigger('click')
    await flushPromises()
    expect(commands.assetsUseBest).toHaveBeenCalledWith('g1', 'icon')
    expect(text(section())).toContain('The icon is now the best-rated one.')
    expect(section().querySelector('.tag')).toBeNull()
    expect(document.activeElement).toBe(button('Choose icon…').element)
  })

  it('stays when the best-rated image cannot be got', async () => {
    await open(detail({ hero_file: HERO, hero_origin: ORIGIN }), true)
    commands.assetsUseBest.mockResolvedValue(fail('sgdb.network', 'no network'))
    await button('Use the best-rated image (hero image)').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([
      'GTT could not connect to SteamGridDB. Check your connection and try again. The hero image stays as it is.',
    ])
    expect(section().querySelector('h3 .tag')).not.toBeNull()
  })

  it('has no way back without a SteamGridDB source', async () => {
    await open(detail({ icon_file: ICON, icon_origin: ORIGIN }))
    expect(section().querySelector('h3 .tag')).not.toBeNull()
    expect(hasButton(/best-rated/)).toBe(false)
  })

  it('is named by the two menu actions that replace it', async () => {
    await open(detail({ icon_file: ICON, icon_origin: ORIGIN, hero_origin: ORIGIN }))
    await button('Refresh images').trigger('click')
    expect(hasButton('Icon from the program (replaces your pick)')).toBe(true)
    expect(hasButton('Hero image from the icon (replaces your pick)')).toBe(true)
  })
})

const CHOICES = [
  { id: 11, width: 512, height: 512 },
  { id: 12, width: 256, height: 256 },
]
const matched = (overrides = {}) =>
  detail({ sgdb_id: 1145, icon_file: ICON, icon_origin: ORIGIN, ...overrides })
const dialog = (): HTMLElement | null => document.querySelector('[role="dialog"]')
const tiles = (): HTMLButtonElement[] => [
  ...dialog()!.querySelectorAll<HTMLButtonElement>('.choice__tile'),
]
const opener = () => button('Choose from SteamGridDB… (icon)')

async function openDialog(): Promise<void> {
  ;(opener().element as HTMLElement).focus()
  await opener().trigger('click')
  await flushPromises()
}

describe('choosing among the images of SteamGridDB', () => {
  it('is offered only for a game with a match and a source', async () => {
    await open(detail(), true)
    expect(hasButton(/Choose from SteamGridDB/)).toBe(false)
    app.wrapper.unmount()
    resetStores()
    await open(matched(), false)
    expect(hasButton(/Choose from SteamGridDB/)).toBe(false)
  })

  it('lists the images with their sizes and marks the current one, which has the focus', async () => {
    commands.assetsSgdbChoices.mockResolvedValue(ok(CHOICES))
    await open(matched(), true)
    await openDialog()
    expect(commands.assetsSgdbChoices).toHaveBeenCalledWith(1145, 'icon')
    expect(text(dialog()!)).toContain('Choose an icon')
    expect(tiles().map((t) => t.getAttribute('aria-label'))).toEqual([
      'Icon 1 of 2, 512 × 512',
      'Icon 2 of 2, 256 × 256',
    ])
    expect(tiles().map((t) => t.getAttribute('aria-pressed'))).toEqual(['false', 'true'])
    expect(tiles().map((t) => t.querySelector('.choice__tick') !== null)).toEqual([false, true])
    expect(text(tiles()[0]!)).toContain('512 × 512')
    expect(document.activeElement).toBe(tiles()[1])
  })

  it('sets the clicked image, closes, and gives the focus back', async () => {
    commands.assetsSgdbChoices.mockResolvedValue(ok(CHOICES))
    commands.assetsSgdbChoose.mockResolvedValue(ok(detail()))
    await open(matched(), true)
    await openDialog()
    tiles()[0]!.click()
    await flushPromises()
    expect(commands.assetsSgdbChoose).toHaveBeenCalledWith('g1', 'icon', 11)
    expect(dialog()).toBeNull()
    expect(text(section())).toContain('Changed the icon.')
    expect(document.activeElement).toBe(opener().element)
  })

  it('stays open while it sets one, and after a failure', async () => {
    commands.assetsSgdbChoices.mockResolvedValue(ok(CHOICES))
    let finish!: (value: unknown) => void
    commands.assetsSgdbChoose.mockReturnValue(new Promise((resolve) => (finish = resolve)))
    await open(matched(), true)
    await openDialog()
    tiles()[0]!.click()
    tiles()[1]!.click()
    await flushPromises()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushPromises()
    expect(dialog()).not.toBeNull()
    expect(commands.assetsSgdbChoose).toHaveBeenCalledTimes(1)
    finish(fail('assets.invalid_image', 'The image cannot be used'))
    await flushPromises()
    expect(alerts()).toEqual(['The image cannot be used'])
    expect(dialog()).not.toBeNull()
  })

  it('closes with Escape, cancels its previews and gives the focus back', async () => {
    commands.assetsSgdbChoices.mockResolvedValue(ok(CHOICES))
    commands.assetsSgdbChoicePreview.mockReturnValue(new Promise(() => {}))
    await open(matched(), true)
    await openDialog()
    see()
    const [request] = commands.assetsSgdbChoicePreview.mock.calls[0]!
    expect(commands.assetsSgdbChoicePreview.mock.calls.map((c) => c.slice(1))).toEqual([
      [1145, 12, 'icon'],
      [1145, 11, 'icon'],
    ])
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushPromises()
    expect(dialog()).toBeNull()
    expect(commands.assetsSgdbPreviewsCancel).toHaveBeenCalledWith(request)
    expect(commands.assetsSgdbChoose).not.toHaveBeenCalled()
    expect(document.activeElement).toBe(opener().element)
  })

  it('says when there is none', async () => {
    commands.assetsSgdbChoices.mockResolvedValue(ok([]))
    await open(matched(), true)
    await openDialog()
    expect(text(dialog()!)).toContain('SteamGridDB has no icons for this game.')
  })

  it('shows why the list did not load, and tries again', async () => {
    commands.assetsSgdbChoices.mockResolvedValueOnce(fail('sgdb.timeout'))
    commands.assetsSgdbChoices.mockResolvedValue(ok(CHOICES))
    await open(matched(), true)
    await button('Choose from SteamGridDB… (hero image)').trigger('click')
    await flushPromises()
    expect(text(dialog()!)).toContain('Choose a hero image')
    expect(alerts()).toEqual(['SteamGridDB did not answer in time. Try again later.'])
    await button('Try again').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([])
    expect(tiles()).toHaveLength(2)
  })
})
