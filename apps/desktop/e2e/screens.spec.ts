// Every page of the desktop and the component gallery, in the built-in Dark and Light themes (ADR 0092, ADR 0094).
// A test fails when the page logs an error, for example a command that the fake core does not answer. With
// SCREENSHOTS_COMPARE=1 (scripts/screenshots.sh) it also compares each page with the picture in the ignored local
// folder e2e/__screenshots__; CI does not compare, because no picture is in the repository. To take new pictures:
// scripts/screenshots.sh --update.
import { expect, test, type Page } from '@playwright/test'
import { installFakeCore } from './fake-core'
import { artSvg, fixturesFor, games, NOW, type Scenario } from './fixtures'

type Scheme = 'dark' | 'light'

async function openApp(page: Page, scheme: Scheme, scenario: Scenario = {}): Promise<string[]> {
  const errors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text())
  })
  page.on('pageerror', (error) => errors.push(error.message))
  await page.context().route('http://asset.localhost/**', (route) =>
    route.fulfill({
      contentType: 'image/svg+xml',
      body: artSvg(decodeURIComponent(new URL(route.request().url()).pathname.slice(1))),
    }),
  )
  await page.clock.setFixedTime(NOW)
  await page.emulateMedia({ colorScheme: scheme })
  await page.addInitScript(installFakeCore, fixturesFor({ scheme, ...scenario }))
  await page.goto('/')
  await page.getByRole('heading', { name: 'Library', level: 1 }).waitFor()
  return errors
}

const COMPARE = process.env.SCREENSHOTS_COMPARE === '1'

/**
 * Waits until the fonts and the pictures are in. Not `networkidle`: the dev server can keep a request open under load.
 * The picture comparison itself waits until two shots in a row are the same.
 */
async function shoot(page: Page, errors: string[], name: string, fullPage = true): Promise<void> {
  await page.evaluate(async () => {
    await document.fonts.ready
  })
  await page.waitForFunction(() => [...document.images].every((image) => image.complete))
  if (COMPARE) await expect(page).toHaveScreenshot(`${name}.png`, { fullPage })
  expect(errors).toEqual([])
}

const link = (page: Page, name: string) =>
  page.getByRole('link', { name, exact: true }).first().click()
/** A game's card link, whose name holds more than the game's name. */
const openGame = (page: Page, name: string) => page.getByRole('link', { name }).first().click()

/** Opens Settings, then a button by its name, and shoots the window (a dialog) or the page. */
function settingsWith(
  scheme: Scheme,
  title: string,
  name: string | RegExp,
  shot: string,
  full = false,
): void {
  test(title, async ({ page }) => {
    const errors = await openApp(page, scheme)
    await link(page, 'Settings')
    await page.getByRole('heading', { name: 'Settings', level: 1 }).waitFor()
    await page.getByRole('button', { name }).first().click()
    if (!full) await page.getByRole('dialog').waitFor()
    await shoot(page, errors, `${scheme}/${shot}`, full)
  })
}

for (const scheme of ['dark', 'light'] as const) {
  test.describe(scheme, () => {
    for (const layout of ['horizontal', 'vertical', 'compact'] as const) {
      test(`library, ${layout} layout`, async ({ page }) => {
        const errors = await openApp(page, scheme, { layout })
        await shoot(page, errors, `${scheme}/library-${layout}`)
      })
    }

    test('library, no games', async ({ page }) => {
      const errors = await openApp(page, scheme, { empty: true, cloud: false })
      await shoot(page, errors, `${scheme}/library-empty`)
    })

    test('library, the GTT 2 import offer', async ({ page }) => {
      const errors = await openApp(page, scheme, { legacy: true })
      await shoot(page, errors, `${scheme}/library-legacy-offer`)
    })

    test('library, re-pair needed', async ({ page }) => {
      const errors = await openApp(page, scheme, { reauth: true })
      await page.getByRole('link', { name: 'Re-pair needed' }).hover()
      await shoot(page, errors, `${scheme}/library-reauth`, false)
    })

    test('game page', async ({ page }) => {
      const errors = await openApp(page, scheme)
      await openGame(page, games[0]!.name)
      await page.getByRole('heading', { name: games[0]!.name, level: 1 }).waitFor()
      await shoot(page, errors, `${scheme}/game`)
    })

    test('game page, never played, no images', async ({ page }) => {
      const errors = await openApp(page, scheme)
      await openGame(page, games[8]!.name)
      await page.getByRole('heading', { name: games[8]!.name, level: 1 }).waitFor()
      await shoot(page, errors, `${scheme}/game-plain`)
    })

    test('settings, connected to a server', async ({ page }) => {
      const errors = await openApp(page, scheme)
      await link(page, 'Settings')
      await page.getByRole('heading', { name: 'Settings', level: 1 }).waitFor()
      await shoot(page, errors, `${scheme}/settings`)
    })

    test('settings, the server does not answer', async ({ page }) => {
      const errors = await openApp(page, scheme, { unreachable: true })
      await link(page, 'Settings')
      await page.getByRole('heading', { name: 'Settings', level: 1 }).waitFor()
      const mark = page.getByRole('button', { name: 'The server does not answer' })
      await mark.focus()
      await expect(page.getByRole('tooltip').filter({ hasText: 'No answer' })).toBeVisible()
      await shoot(page, errors, `${scheme}/settings-unreachable`, false)
    })

    settingsWith(scheme, 'settings, theme preview', 'Preview “Dusk”', 'settings-theme-preview')
    settingsWith(
      scheme,
      'settings, layout preview',
      'Preview the Vertical layout',
      'settings-layout-preview',
    )
    settingsWith(scheme, 'settings, theme editor', 'Edit “Dusk”', 'settings-theme-editor', true)
    settingsWith(
      scheme,
      'settings, picture history',
      'Show history',
      'settings-picture-history',
      true,
    )
    settingsWith(scheme, 'settings, picture crop', 'Change…', 'settings-picture-crop')
    settingsWith(scheme, 'settings, identify dialog', 'Identify…', 'settings-identify')

    test('settings, no server', async ({ page }) => {
      const errors = await openApp(page, scheme, { cloud: false })
      await link(page, 'Settings')
      await page.getByRole('heading', { name: 'Settings', level: 1 }).waitFor()
      // The connect form starts with the device name (ADR 0097 § 4).
      await expect(page.getByLabel('Device name')).toHaveValue('Desktop PC')
      await shoot(page, errors, `${scheme}/settings-not-connected`)
    })

    for (const range of ['Week', 'Month', 'Year'] as const) {
      test(`stats, ${range.toLowerCase()}`, async ({ page }) => {
        const errors = await openApp(page, scheme)
        await link(page, 'Stats')
        await page.getByRole('heading', { name: 'Stats', level: 1 }).waitFor()
        await page.getByRole('button', { name: range, exact: true }).click()
        await shoot(page, errors, `${scheme}/stats-${range.toLowerCase()}`)
      })
    }

    test('stats, no playtime', async ({ page }) => {
      const errors = await openApp(page, scheme, { empty: true, cloud: false })
      await link(page, 'Stats')
      await page.getByRole('heading', { name: 'Stats', level: 1 }).waitFor()
      await shoot(page, errors, `${scheme}/stats-empty`)
    })

    test('component gallery', async ({ page }) => {
      const errors: string[] = []
      page.on('console', (message) => message.type() === 'error' && errors.push(message.text()))
      await page.goto(`/gallery.html?scheme=${scheme}`)
      await page.getByRole('heading', { name: 'Component gallery' }).waitFor()
      await shoot(page, errors, `${scheme}/gallery`)
      await page.getByRole('button', { name: 'Confirmation' }).click()
      await expect(page.getByRole('dialog')).toBeVisible()
      await shoot(page, errors, `${scheme}/gallery-confirm`, false)
    })
  })
}
