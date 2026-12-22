import { ChartPictureError } from '@gtt/ui/chart'
import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { formatDuration } from '../format'
import { resetStores } from '../stores'
import { mountApp } from '../test/app'
import { builtinPalettes, commands, emit, fail, ok, resetCore } from '../test/core'
import { alerts, button, field, hasButton, link, text } from '../test/dom'
import { deferred } from '../test/deferred'
import { game, runningSession } from '../test/fixtures'
import { answerPlaytime, HOUR, playtimeStats, quietStats, totals } from '../test/stats'
import { formatDay, formatRange } from './dates'
import { REFRESH_MS } from './useStats'

vi.mock('../bindings', () => import('../test/core'))
// The zone that the page sends. The tests set it; the real one is whatever the machine has.
const zone = vi.hoisted(() => ({ name: 'UTC' }))
vi.mock('./timeZone', () => ({ localTimeZone: () => zone.name }))
// The test environment has no canvas, so the drawing of the picture is scripted.
const renderPng = vi.hoisted(() => vi.fn<(...args: unknown[]) => Promise<Uint8Array>>())
vi.mock('../../../../packages/ui/src/chart/png.ts', async (original) => ({
  ...(await original<object>()),
  renderChartPng: renderPng,
}))

/** A Thursday, 12:00 UTC. The week of Monday 28 December runs into 2027, and December is the last month. */
const NOW = new Date('2026-12-31T12:00:00Z')

let app: Awaited<ReturnType<typeof mountApp>> | undefined

beforeEach(() => {
  resetCore()
  quietStats()
  zone.name = 'UTC'
  vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] })
  vi.setSystemTime(NOW)
})
afterEach(() => {
  app?.wrapper.unmount()
  app = undefined
  resetStores()
  vi.useRealTimers()
})

const open = async (path = '/stats') => (app = await mountApp(path))
/** The range, the zone and the game of each question. */
const asked = () =>
  commands.statsPlaytime.mock.calls.map(([from, to, zoneName, , , gameId]) => [
    from,
    to,
    zoneName,
    gameId,
  ])
/** The unit and the week start of the last question. */
const lastBuckets = () => commands.statsPlaytime.mock.calls.at(-1)?.slice(3, 5)
const lastAsked = () => asked()[asked().length - 1]
const select = () => field('Game').element as HTMLSelectElement
/** The bars of the chart; the legend has its own. */
const bars = () => document.querySelectorAll('.column path.bar')
/** What each column says in its tooltip. */
const columnTitles = () =>
  [...document.querySelectorAll('.column > title')].map((t) => t.textContent)

/** The rows of the totals table, as the texts of their cells. */
const totalsRows = () =>
  [...document.querySelectorAll('section[aria-labelledby="stats-totals"] tbody tr')].map((tr) =>
    [...tr.children].map((cell) => cell.textContent?.trim()),
  )

describe('reaching the page', () => {
  it('opens from the library, and has a way back', async () => {
    await open('/')
    await link('Stats').trigger('click')
    await flushPromises()
    expect(app!.router.route.name).toBe('stats')
    expect(document.querySelector('h1')?.textContent).toBe('Stats')

    await link('Library').trigger('click')
    await flushPromises()
    expect(app!.router.route.name).toBe('library')
  })

  it('asks the core for the totals and for this week, once', async () => {
    await open()
    expect(commands.statsTotals).toHaveBeenCalledTimes(1)
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1)
  })
})

describe('loading and errors', () => {
  it('says that it is loading until the core answers', async () => {
    const daily = deferred<unknown>()
    const totalsAnswer = deferred<unknown>()
    commands.statsPlaytime.mockReturnValue(daily.promise)
    commands.statsTotals.mockReturnValue(totalsAnswer.promise)
    await open()
    expect(text()).toContain('Loading the chart…')
    expect(text()).toContain('Loading the totals…')
    expect(document.querySelector('figure, .empty-state')).toBeNull()
    expect(alerts()).toEqual([])

    daily.resolve(ok(playtimeStats('2026-12-28', '2027-01-03')))
    totalsAnswer.resolve(ok(totals()))
    await flushPromises()
    expect(text()).not.toContain('Loading')
    expect(document.querySelector('figure, .empty-state')).not.toBeNull()
  })

  it('shows the text of the core when it refuses the range or the zone', async () => {
    commands.statsPlaytime.mockResolvedValue(
      fail('validation.invalid', 'time_zone is not a time zone of the database', {
        field: 'time_zone',
      }),
    )
    await open()
    expect(alerts()).toEqual(['time_zone is not a time zone of the database Try again'])
    expect(document.querySelector('figure, .empty-state')).toBeNull()
    expect(text()).not.toContain('Loading the chart')
  })

  it('shows another error with what failed, and tries again on request', async () => {
    commands.statsPlaytime.mockResolvedValue(fail('internal.database', 'Database error'))
    await open()
    expect(alerts()[0]).toContain('The chart could not be loaded. Database error')

    answerPlaytime()
    await button('Try again').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([])
    expect(document.querySelector('figure, .empty-state')).not.toBeNull()
  })

  it('does not hide the totals when only the chart fails, nor the chart when only the totals fail', async () => {
    commands.statsPlaytime.mockResolvedValue(fail('internal.database', 'Database error'))
    commands.gamesList.mockResolvedValue(ok([game({ id: 'g1', name: 'Hades' })]))
    commands.statsTotals.mockResolvedValue(ok(totals([{ game_id: 'g1', session_seconds: 600 }])))
    await open()
    expect(text()).toContain('Hades')
    expect(alerts()).toHaveLength(1)

    app!.wrapper.unmount()
    resetStores()
    answerPlaytime()
    commands.statsTotals.mockResolvedValue(fail('internal.database', 'Database error'))
    await open()
    expect(alerts()[0]).toContain('The totals could not be loaded. Database error')
    expect(document.querySelector('figure, .empty-state')).not.toBeNull()
    commands.statsTotals.mockResolvedValue(ok(totals()))
    await button('Try again').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([])
  })

  it('keeps the chart when a refresh of the same range fails, and drops it for another range', async () => {
    commands.statsPlaytime.mockResolvedValue(
      ok(playtimeStats('2026-12-28', '2027-01-03', { '2026-12-30': HOUR })),
    )
    await open()
    expect(bars()).toHaveLength(1)

    commands.statsPlaytime.mockResolvedValue(fail('internal.database', 'Database error'))
    emit('games-changed', { game_ids: [] })
    await flushPromises()
    expect(alerts()[0]).toContain('Database error')
    expect(bars()).toHaveLength(1)

    await button('Month').trigger('click')
    await flushPromises()
    expect(alerts()[0]).toContain('Database error')
    expect(document.querySelector('figure, .empty-state')).toBeNull()
  })

  it('shows an empty answer without failing', async () => {
    commands.statsPlaytime.mockResolvedValue(
      ok({ as_of: Date.now(), unit: 'day', games: [], other_games: 0, buckets: [] }),
    )
    await open()
    expect(alerts()).toEqual([])
    expect(document.querySelector('.empty-state')?.textContent).toContain('No playtime in')
  })
})

describe('the range', () => {
  it('starts with this week, cut at the first day of the week, over a year boundary', async () => {
    await open()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
    expect(button('Week').attributes('aria-pressed')).toBe('true')
    expect(button('Month').attributes('aria-pressed')).toBe('false')
    expect(button('Year').attributes('aria-pressed')).toBe('false')
    expect(text()).toContain(formatRange({ from: '2026-12-28', to: '2027-01-03' }))
  })

  it.each([
    ['monday', '2026-12-28', '2027-01-03'],
    ['sunday', '2026-12-27', '2027-01-02'],
    ['saturday', '2026-12-26', '2027-01-01'],
    ['friday', '2026-12-28', '2027-01-03'], // Not a value of the core: Monday shows.
    [7, '2026-12-28', '2027-01-03'],
  ])('with the week start %s, this week is %s to %s', async (weekStart, from, to) => {
    commands.settingsGetAll.mockResolvedValue(ok({ 'stats.week_start': weekStart }))
    await open()
    expect(lastAsked()).toEqual([from, to, 'UTC', null])
  })

  it('asks for days up to a month, and for weeks from the week start for a year', async () => {
    commands.settingsGetAll.mockResolvedValue(ok({ 'stats.week_start': 'sunday' }))
    await open()
    expect(lastBuckets()).toEqual(['day', 'sunday'])
    await button('Month').trigger('click')
    await flushPromises()
    expect(lastBuckets()).toEqual(['day', 'sunday'])
    await button('Year').trigger('click')
    await flushPromises()
    expect(lastBuckets()).toEqual(['week', 'sunday'])

    // The weeks of the year move with the setting, though the range stays.
    commands.settingsGetAll.mockResolvedValue(ok({ 'stats.week_start': 'saturday' }))
    emit('settings-changed', { keys: ['stats.week_start'] })
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-01-01', '2026-12-31', 'UTC', null])
    expect(lastBuckets()).toEqual(['week', 'saturday'])
  })

  it('moves the week when the setting changes', async () => {
    await open()
    commands.settingsGetAll.mockResolvedValue(ok({ 'stats.week_start': 'sunday' }))
    emit('settings-changed', { keys: ['stats.week_start'] })
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-27', '2027-01-02', 'UTC', null])
  })

  it('steps back and forward over the end of a year, a week at a time', async () => {
    vi.setSystemTime(new Date('2027-01-05T12:00:00Z')) // A Tuesday.
    await open()
    expect(lastAsked()).toEqual(['2027-01-04', '2027-01-10', 'UTC', null])

    await button('Previous week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
    await button('Previous week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'UTC', null])
    await button('Next week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
    await button('Next week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2027-01-04', '2027-01-10', 'UTC', null])
  })

  it('steps through months and years, and a month that follows a boundary', async () => {
    await open()
    await button('Month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-01', '2026-12-31', 'UTC', null])
    expect(button('Month').attributes('aria-pressed')).toBe('true')

    await button('Previous month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-11-01', '2026-11-30', 'UTC', null])
    await button('Previous month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-10-01', '2026-10-31', 'UTC', null])

    // The kind changes, the place in time stays: the year that holds October 2026.
    await button('Year').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-01-01', '2026-12-31', 'UTC', null])
    await button('Previous year').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2025-01-01', '2025-12-31', 'UTC', null])
    await button('Next year').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-01-01', '2026-12-31', 'UTC', null])
  })

  it('goes from January back to December of the year before, and from December on to January', async () => {
    vi.setSystemTime(new Date('2027-02-10T12:00:00Z'))
    await open()
    await button('Month').trigger('click')
    await button('Previous month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2027-01-01', '2027-01-31', 'UTC', null])
    await button('Previous month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-01', '2026-12-31', 'UTC', null])
    await button('Next month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2027-01-01', '2027-01-31', 'UTC', null])
  })

  it('asks for the 29 days of February in a leap year, and for a year of 366 days', async () => {
    vi.setSystemTime(new Date('2028-03-05T12:00:00Z'))
    await open()
    await button('Month').trigger('click')
    await button('Previous month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2028-02-01', '2028-02-29', 'UTC', null])

    answerPlaytime({ '2028-06-15': 3_600_000 })
    await button('Year').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2028-01-01', '2028-12-31', 'UTC', null])
    // The page asks for weeks, and the chart and the table show the 53 of them (ADR 0093).
    expect(lastBuckets()).toEqual(['week', 'monday'])
    expect(document.querySelectorAll('.hit')).toHaveLength(53)
    expect(document.querySelectorAll('tbody tr')).toHaveLength(53)
    expect(columnTitles()).toHaveLength(53)
  })

  it('does not go past the range that holds today', async () => {
    await open()
    expect(button('Next week').element.disabled).toBe(true)
    expect(button('Today').element.disabled).toBe(true)
    await button('Previous week').trigger('click')
    await flushPromises()
    expect(button('Next week').element.disabled).toBe(false)
    expect(button('Today').element.disabled).toBe(false)

    await button('Today').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
    expect(button('Next week').element.disabled).toBe(true)
  })

  it('takes this week from the date in the time zone of the webview, and sends the zone', async () => {
    // Sunday 27 December 12:00 UTC: in UTC the week of Monday 21 December, but it is already Monday in Auckland.
    vi.setSystemTime(new Date('2026-12-27T12:00:00Z'))
    await open()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'UTC', null])

    app!.wrapper.unmount()
    resetStores()
    zone.name = 'Pacific/Auckland'
    await open()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'Pacific/Auckland', null])

    app!.wrapper.unmount()
    resetStores()
    zone.name = 'America/Los_Angeles'
    await open()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'America/Los_Angeles', null])
  })

  it('follows the clock past midnight while the page stays open on the current week', async () => {
    vi.setSystemTime(new Date('2027-01-03T23:50:00Z')) // Sunday night.
    await open()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
    vi.setSystemTime(new Date('2027-01-04T00:10:00Z'))
    vi.advanceTimersByTime(60_000) // The clock of the page ticks once a minute.
    await flushPromises()
    expect(lastAsked()).toEqual(['2027-01-04', '2027-01-10', 'UTC', null])
  })
})

describe('the game filter', () => {
  const library = [
    game({ id: 'g2', name: 'Hades' }),
    game({ id: 'g1', name: 'Celeste' }),
    game({ id: 'g3', name: '<img src=x onerror=alert(1)>' }),
  ]

  it('lists all games first, then each game by name', async () => {
    commands.gamesList.mockResolvedValue(ok(library))
    await open()
    expect([...select().options].map((o) => o.textContent?.trim())).toEqual([
      'All games',
      '<img src=x onerror=alert(1)>',
      'Celeste',
      'Hades',
    ])
    expect(select().value).toBe('')
    // Names are text, never markup.
    expect(document.querySelector('main img')).toBeNull()
  })

  it('asks for one game, and for all games again', async () => {
    commands.gamesList.mockResolvedValue(ok(library))
    await open()
    await field('Game').setValue('g2')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', 'g2'])
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(2)

    await button('Previous week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'UTC', 'g2'])

    await field('Game').setValue('')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'UTC', null])
  })

  it('does not change the totals', async () => {
    commands.gamesList.mockResolvedValue(ok(library))
    await open()
    await field('Game').setValue('g1')
    await flushPromises()
    expect(commands.statsTotals).toHaveBeenCalledTimes(1)
  })

  it('goes back to all games when the filtered game is deleted', async () => {
    commands.gamesList.mockResolvedValue(ok(library))
    await open()
    await field('Game').setValue('g2')
    await flushPromises()

    commands.gamesList.mockResolvedValue(ok(library.filter((g) => g.id !== 'g2')))
    emit('games-changed', { game_ids: ['g2'] })
    await flushPromises()
    expect(select().value).toBe('')
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
  })
})

describe('the chart and its text alternative', () => {
  const WEEK = { from: '2026-12-28', to: '2027-01-03' }

  beforeEach(() => {
    commands.statsPlaytime.mockResolvedValue(
      ok(
        playtimeStats(WEEK.from, WEEK.to, { '2026-12-30': 2.5 * HOUR, '2027-01-02': 45 * 60_000 }),
      ),
    )
  })

  it('names the range and the total in a caption that labels the picture', async () => {
    await open()
    const caption = document.querySelector('figcaption')!
    expect(caption.textContent).toBe(`Playtime per day, ${formatRange(WEEK)}: 3 h 15 m`)
    const svg = document.querySelector('figure svg')!
    expect(svg.getAttribute('role')).toBe('img')
    expect(document.getElementById(svg.getAttribute('aria-labelledby') ?? '')).toBe(caption)
    expect(svg.closest('figure')?.contains(document.querySelector('details'))).toBe(true)
  })

  it('draws a bar for each day with playtime and a tooltip for each day', async () => {
    await open()
    expect(bars()).toHaveLength(2)
    const titles = columnTitles()
    expect(titles).toHaveLength(7)
    expect(titles[2]).toBe(`${formatDay('2026-12-30')}: 2 h 30 m\nUnknown game: 2 h 30 m`)
    expect(titles[0]).toBe(`${formatDay('2026-12-28')}: 0 m`)
  })

  it('splits each bar by game, with the names of the library, and the others in one', async () => {
    commands.gamesList.mockResolvedValue(ok([game({ id: 'g1', name: 'Hades' })]))
    commands.statsPlaytime.mockResolvedValue(
      ok({
        as_of: Date.now(),
        unit: 'day',
        games: [
          { game_id: 'g1', ms: 2 * HOUR },
          { game_id: 'gone', ms: HOUR },
        ],
        other_games: 3,
        buckets: [
          { from: '2026-12-28', to: '2026-12-28', values: [2 * HOUR, 0], other: 0 },
          { from: '2026-12-29', to: '2026-12-29', values: [0, HOUR], other: HOUR / 2 },
        ],
      }),
    )
    await open()
    expect(columnTitles()).toEqual([
      `${formatDay('2026-12-28')}: 2 h 0 m\nHades: 2 h 0 m`,
      `${formatDay('2026-12-29')}: 1 h 30 m\nUnknown game: 1 h 0 m\nOther games: 30 m`,
    ])
    const legend = [...document.querySelectorAll('.legend__name')].map((e) => e.textContent?.trim())
    expect(legend).toEqual(['Hades', 'Unknown game', 'Other games'])
  })

  it('has no style attribute, and nothing in the picture that takes the keyboard', async () => {
    await open()
    expect(document.querySelectorAll('main [style]')).toHaveLength(0)
    const svg = document.querySelector('figure svg')!
    expect(
      svg.querySelectorAll('a, button, input, select, textarea, [tabindex], foreignObject'),
    ).toHaveLength(0)
    expect(svg.hasAttribute('tabindex')).toBe(false)
  })

  it('holds a closed table with a row for each day, also the days with no play, and a total', async () => {
    await open()
    const details = document.querySelector('details')!
    expect(details.querySelector('summary')?.textContent).toBe('Show as table')
    expect(details.open).toBe(false)
    const rows = [...details.querySelectorAll('tbody tr')].map((tr) =>
      [...tr.children].map((cell) => cell.textContent),
    )
    expect(rows).toHaveLength(7)
    expect(rows[0]).toEqual([formatDay('2026-12-28'), '0 m', '0 m'])
    expect(rows[2]).toEqual([formatDay('2026-12-30'), '2 h 30 m', '2 h 30 m'])
    expect(rows[5]).toEqual([formatDay('2027-01-02'), '45 m', '45 m'])
    expect(rows[6]).toEqual([formatDay('2027-01-03'), '0 m', '0 m'])
    const total = [...details.querySelectorAll('tfoot tr')].map((tr) =>
      [...tr.children].map((cell) => cell.textContent),
    )
    expect(total).toEqual([['Total', '3 h 15 m', '3 h 15 m']])
    expect(details.querySelector('caption')?.textContent?.trim()).toBe(
      `Playtime per day, ${formatRange(WEEK)}`,
    )
    // Rows are headed, so a screen reader says the date with each time.
    expect(details.querySelectorAll('tbody th[scope="row"]')).toHaveLength(7)
    expect(details.querySelectorAll('thead th[scope="col"]')).toHaveLength(3)
  })

  it('changes the chart, the caption and the table together when the range changes', async () => {
    await open()
    answerPlaytime({ '2026-12-15': 4 * HOUR })
    await button('Month').trigger('click')
    await flushPromises()
    const range = { from: '2026-12-01', to: '2026-12-31' }
    expect(document.querySelector('figcaption')?.textContent).toBe(
      `Playtime per day, ${formatRange(range)}: 4 h 0 m`,
    )
    expect(document.querySelectorAll('tbody tr')).toHaveLength(31)
    expect(bars()).toHaveLength(1)
  })

  it('shows a day of 25 hours as it is', async () => {
    commands.statsPlaytime.mockResolvedValue(
      ok(playtimeStats(WEEK.from, WEEK.to, { '2026-12-30': 25 * HOUR })),
    )
    await open()
    const row = [...document.querySelectorAll('tbody tr')][2]!
    expect(row.lastElementChild?.textContent).toBe('25 h 0 m')
    expect(document.querySelector('figcaption')?.textContent).toContain('25 h 0 m')
    expect(bars()).toHaveLength(1)
  })

  it('shows the empty state, not an empty chart, when nothing was played (ADR 0093)', async () => {
    commands.statsPlaytime.mockResolvedValue(ok(playtimeStats(WEEK.from, WEEK.to)))
    await open()
    expect(document.querySelector('figure')).toBeNull()
    const empty = document.querySelector('.empty-state')
    expect(empty?.textContent).toContain(`No playtime in ${formatRange(WEEK)}`)
    expect(empty?.textContent).toContain('Play a game, or choose another range.')
  })
})

describe('the totals', () => {
  beforeEach(() => {
    commands.gamesList.mockResolvedValue(
      ok([game({ id: 'g1', name: 'Celeste' }), game({ id: 'g2', name: 'Hades' })]),
    )
    commands.statsTotals.mockResolvedValue(
      ok(
        totals([
          { game_id: 'g1', session_seconds: 1800 },
          { game_id: 'g2', session_seconds: 7200, imported_seconds: 3600 },
        ]),
      ),
    )
  })

  it('lists every game with its total and its imported time, longest first, and the sum', async () => {
    await open()
    expect(totalsRows()).toEqual([
      ['Hades', '3 h 0 m', '1 h 0 m'],
      ['Celeste', '30 m', 'None'],
    ])
    const section = document.querySelector('section[aria-labelledby="stats-totals"]')!
    expect(section.querySelector('.overall')?.textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'All games: 3 h 30 m',
    )
  })

  it('says that imported time is in the totals but has no date and is not in the chart', async () => {
    await open()
    const note = document.querySelector('section[aria-labelledby="stats-totals"]')?.textContent
    expect(note).toContain('1 h 0 m of imported playtime')
    expect(note).toContain('Imported playtime has no date')
    expect(note).toContain('the chart below does not')
  })

  it('has no imported note when nothing was imported', async () => {
    commands.statsTotals.mockResolvedValue(ok(totals([{ game_id: 'g1', session_seconds: 60 }])))
    await open()
    expect(text()).not.toContain('imported playtime')
    expect(totalsRows()).toEqual([['Celeste', '1 m', 'None']])
  })

  it('says so when there are no games, and for a game the library does not know', async () => {
    commands.statsTotals.mockResolvedValue(ok(totals()))
    await open()
    expect(text()).toContain('No games yet.')

    app!.wrapper.unmount()
    resetStores()
    commands.statsTotals.mockResolvedValue(ok(totals([{ game_id: 'gone', session_seconds: 60 }])))
    await open()
    expect(totalsRows()).toEqual([['Unknown game', '1 m', 'None']])
  })

  it('adds the running time from the clock, and keeps adding it', async () => {
    commands.sessionsActive.mockResolvedValue(
      ok([runningSession({ game_id: 'g1', started_at: Date.now() - 10 * 60_000 })]),
    )
    await open()
    expect(totalsRows()[1]).toEqual(['Celeste', formatDuration(1800 + 600), 'None'])
    expect(text()).toContain('All games: 3 h 40 m')
    vi.advanceTimersByTime(60_000)
    await nextTick()
    expect(totalsRows()[1]?.[1]).toBe(formatDuration(1800 + 660))
    expect(text()).toContain('All games: 3 h 41 m')
  })

  it('does not let the total drop when a session ends before the new totals arrive', async () => {
    const started = Date.now() - 10 * 60_000
    commands.sessionsActive.mockResolvedValue(
      ok([runningSession({ id: 's1', game_id: 'g1', started_at: started })]),
    )
    await open()
    expect(totalsRows()[1]?.[1]).toBe('40 m')

    commands.statsTotals.mockReturnValue(new Promise(() => {})) // The reload does not answer yet.
    emit('session-ended', {
      session_id: 's1',
      game_id: 'g1',
      started_at: started,
      ended_at: Date.now(),
    })
    await nextTick()
    expect(totalsRows()[1]?.[1]).toBe('40 m') // The ended session moved from the clock into the total.
    expect(text()).toContain('All games: 3 h 40 m')

    // The core's numbers then replace the guess.
    commands.statsTotals.mockResolvedValue(
      ok(
        totals([
          { game_id: 'g1', session_seconds: 2400 },
          { game_id: 'g2', session_seconds: 7200, imported_seconds: 3600 },
        ]),
      ),
    )
    emit('games-changed', { game_ids: [] })
    await flushPromises()
    expect(totalsRows()[1]?.[1]).toBe('40 m')
  })
})

describe('refreshing', () => {
  it.each([
    ['session-started', { session_id: 's1', game_id: 'g1', started_at: 1 }],
    ['session-ended', { session_id: 's1', game_id: 'g1', started_at: 1, ended_at: 2 }],
    ['games-changed', { game_ids: ['g1'] }],
    ['core-resync', null],
  ] as const)('loads the chart and the totals again on %s', async (event, payload) => {
    await open()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1)
    expect(commands.statsTotals).toHaveBeenCalledTimes(1)
    emit(event, payload)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(2)
    expect(commands.statsTotals).toHaveBeenCalledTimes(2)
    expect(lastAsked()).toEqual(['2026-12-28', '2027-01-03', 'UTC', null])
  })

  it('shows what the core answers after the event', async () => {
    await open()
    expect(bars()).toHaveLength(0)
    commands.statsPlaytime.mockResolvedValue(
      ok(playtimeStats('2026-12-28', '2027-01-03', { '2026-12-31': HOUR })),
    )
    emit('games-changed', { game_ids: ['g1'] })
    await flushPromises()
    expect(bars()).toHaveLength(1)
  })

  it('does nothing for the events after the page is closed', async () => {
    await open()
    await app!.router.push('library')
    await flushPromises()
    const before = commands.statsPlaytime.mock.calls.length
    emit('games-changed', { game_ids: [] })
    emit('session-started', { session_id: 's1', game_id: 'g1', started_at: 1 })
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(before)
  })

  it('loads the chart again every minute while a session runs, and not otherwise', async () => {
    await open()
    vi.advanceTimersByTime(10 * REFRESH_MS)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1) // Idle: no timer, no work.

    app!.wrapper.unmount()
    resetStores()
    commands.statsPlaytime.mockClear()
    commands.statsTotals.mockClear()
    commands.sessionsActive.mockResolvedValue(
      ok([runningSession({ game_id: 'g1', started_at: Date.now() - 1000 })]),
    )
    await open()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(REFRESH_MS - 1)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(1)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(2)
    vi.advanceTimersByTime(REFRESH_MS)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(3)
    // The totals need no timer: the page adds the running time itself.
    expect(commands.statsTotals).toHaveBeenCalledTimes(1)
  })

  it('starts the minute timer when a session starts, and stops it when the session ends', async () => {
    await open()
    commands.sessionsActive.mockResolvedValue(
      ok([runningSession({ id: 's1', game_id: 'g1', started_at: Date.now() })]),
    )
    emit('session-started', { session_id: 's1', game_id: 'g1', started_at: Date.now() })
    await flushPromises()
    const afterStart = commands.statsPlaytime.mock.calls.length
    vi.advanceTimersByTime(REFRESH_MS)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(afterStart + 1)

    emit('session-ended', {
      session_id: 's1',
      game_id: 'g1',
      started_at: Date.now() - REFRESH_MS,
      ended_at: Date.now(),
    })
    await flushPromises()
    const afterEnd = commands.statsPlaytime.mock.calls.length
    vi.advanceTimersByTime(5 * REFRESH_MS)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(afterEnd)
  })

  it('stops the minute timer when the page closes', async () => {
    commands.sessionsActive.mockResolvedValue(
      ok([runningSession({ game_id: 'g1', started_at: Date.now() })]),
    )
    await open()
    await app!.router.push('library')
    await flushPromises()
    const before = commands.statsPlaytime.mock.calls.length
    vi.advanceTimersByTime(3 * REFRESH_MS)
    await flushPromises()
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(before)
  })

  it('shows the answer to the newest question, however late the old one arrives', async () => {
    const week = deferred<unknown>()
    await open()
    commands.statsPlaytime.mockReturnValueOnce(week.promise)
    await button('Previous week').trigger('click')
    answerPlaytime({ '2026-12-10': 2 * HOUR })
    await button('Month').trigger('click')
    await flushPromises()
    expect(bars()).toHaveLength(1)

    // The answer for the previous week comes last. It must not replace the month.
    week.resolve(ok(playtimeStats('2026-12-21', '2026-12-27', { '2026-12-22': 9 * HOUR })))
    await flushPromises()
    expect(document.querySelectorAll('tbody tr')).toHaveLength(31)
    expect(document.querySelector('figcaption')?.textContent).toContain('2 h 0 m')
  })
})

describe('the controls', () => {
  it('are buttons and a select with names, which the keyboard reaches', async () => {
    await open()
    for (const name of ['Week', 'Month', 'Year', 'Previous week', 'Today']) {
      expect(hasButton(name), `button ${name}`).toBe(true)
    }
    expect(field('Game').element.tagName).toBe('SELECT')
    expect(document.querySelector('[role="group"][aria-label="Range"]')).not.toBeNull()
    // The visible words of a button are in its name, so "Previous" can be said as "Previous week".
    expect(button('Previous week').element.textContent?.trim()).toBe('Previous week')
  })
})

const dateField = (label: 'From' | 'To') => field(label).element as HTMLInputElement
const shownDates = () => [dateField('From').value, dateField('To').value]
async function setDates(from: string, to: string): Promise<void> {
  await field('From').setValue(from)
  await field('To').setValue(to)
  await flushPromises()
}

describe('a custom range', () => {
  it('starts with the range that was on the screen', async () => {
    await open()
    await button('Month').trigger('click')
    await button('Previous month').trigger('click')
    await button('Custom').trigger('click')
    await flushPromises()
    expect(shownDates()).toEqual(['2026-11-01', '2026-11-30'])
    expect(lastAsked()).toEqual(['2026-11-01', '2026-11-30', 'UTC', null])
  })

  it('asks for the two dates, with the unit of their length', async () => {
    await open()
    await button('Custom').trigger('click')
    for (const [from, to, unit] of [
      ['2026-12-05', '2026-12-05', 'day'],
      ['2026-10-01', '2026-12-31', 'day'],
      ['2026-09-30', '2026-12-31', 'week'],
      ['2023-01-01', '2026-12-31', 'month'],
    ] as const) {
      await setDates(from, to)
      expect(lastAsked()).toEqual([from, to, 'UTC', null])
      expect(lastBuckets()?.[0]).toBe(unit)
      expect(document.querySelector('#stats-daily')?.textContent).toBe(`Playtime per ${unit}`)
    }
  })

  it.each([
    ['2026-12-10', '2026-12-09', 'The first date must not be after the last one.'],
    ['2000-01-01', '2026-12-31', 'A range can have at most 7320 days (20 years).'],
    ['', '2026-12-31', 'Enter both dates.'],
  ])('keeps the chart and sends nothing for %s to %s', async (from, to, message) => {
    answerPlaytime({ '2026-12-30': HOUR })
    await open()
    await button('Custom').trigger('click')
    await flushPromises()
    await field('To').setValue('')
    const calls = commands.statsPlaytime.mock.calls.length
    await field('From').setValue(from)
    await field('To').setValue(to)
    await flushPromises()
    expect(alerts()).toEqual([message])
    expect(dateField('From').getAttribute('aria-invalid')).toBe('true')
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(calls)
    expect(bars()).toHaveLength(1)
    expect(text()).toContain(formatRange({ from: '2026-12-28', to: '2027-01-03' }))

    await setDates('2026-12-01', '2026-12-31')
    expect(alerts()).toEqual([])
    expect(lastAsked()).toEqual(['2026-12-01', '2026-12-31', 'UTC', null])
  })

  it('steps by its own length, and Today ends it today', async () => {
    await open()
    await button('Custom').trigger('click')
    await setDates('2026-12-01', '2026-12-10')
    await button('Previous range').trigger('click')
    await flushPromises()
    expect(shownDates()).toEqual(['2026-11-21', '2026-11-30'])
    expect(lastAsked()).toEqual(['2026-11-21', '2026-11-30', 'UTC', null])
    await button('Next range').trigger('click')
    await flushPromises()
    expect(shownDates()).toEqual(['2026-12-01', '2026-12-10'])
    await button('Today').trigger('click')
    await flushPromises()
    expect(shownDates()).toEqual(['2026-12-22', '2026-12-31'])
    expect(button('Today').element.disabled).toBe(true)
    expect(button('Next range').element.disabled).toBe(true)
  })

  it('takes the page to the end of a changed range, and leaves an unchanged one in place', async () => {
    await open()
    await button('Previous week').trigger('click')
    await button('Custom').trigger('click')
    await button('Week').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2026-12-21', '2026-12-27', 'UTC', null])

    await button('Custom').trigger('click')
    await setDates('2025-03-01', '2025-03-05')
    await button('Month').trigger('click')
    await flushPromises()
    expect(lastAsked()).toEqual(['2025-03-01', '2025-03-31', 'UTC', null])
  })
})

describe('bars and lines', () => {
  it('draws the same answer as lines, without asking again', async () => {
    answerPlaytime({ '2026-12-30': HOUR, '2026-12-31': 2 * HOUR })
    await open()
    expect(document.querySelectorAll('svg.chart path.line')).toHaveLength(0)
    await button('Line').trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('svg.chart path.line')).toHaveLength(1)
    expect(bars()).toHaveLength(0)
    expect(commands.statsPlaytime).toHaveBeenCalledTimes(1)
  })
})

const paletteField = () => field('Palette').element as HTMLSelectElement

describe('the palette', () => {
  const [pastel, vivid] = builtinPalettes()

  it('lists the palettes and picks one, the default one as no choice', async () => {
    commands.palettesSetActive.mockResolvedValue(ok(null))
    await open()
    expect([...paletteField().options].map((o) => o.textContent?.trim())).toEqual([
      'Pastel',
      'Vivid',
    ])
    expect(paletteField().value).toBe(pastel!.id)

    commands.palettesActive.mockResolvedValue(ok({ selected_id: vivid!.id, palette: vivid }))
    await field('Palette').setValue(vivid!.id)
    await flushPromises()
    expect(commands.palettesSetActive).toHaveBeenLastCalledWith(vivid!.id)
    expect(paletteField().value).toBe(vivid!.id)

    commands.palettesActive.mockResolvedValue(ok({ selected_id: null, palette: pastel }))
    await field('Palette').setValue(pastel!.id)
    await flushPromises()
    expect(commands.palettesSetActive).toHaveBeenLastCalledWith(null)
  })

  it('stays on the stored one and says why when the choice is refused', async () => {
    commands.palettesSetActive.mockResolvedValue(fail('palette.not_found'))
    await open()
    await field('Palette').setValue(vivid!.id)
    await flushPromises()
    expect(paletteField().value).toBe(pastel!.id)
    expect(alerts()).toEqual(['This palette no longer exists. It may have been deleted.'])
  })

  it('says that the palettes could not be loaded, and tries again', async () => {
    commands.palettesList.mockResolvedValue(fail('internal.database', 'Database error'))
    await open()
    expect(paletteField().disabled).toBe(true)
    expect(alerts()[0]).toContain('Your chart palettes could not be loaded. Database error')
    commands.palettesList.mockResolvedValue(ok(builtinPalettes()))
    await button('Try again').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([])
    expect(paletteField().disabled).toBe(false)
  })
})

const save = () => button('Save as image')
const notice = () => document.querySelector('.status')?.textContent?.trim()

describe('saving the chart as an image', () => {
  const bytes = new Uint8Array([1, 2, 3])
  beforeEach(() => {
    answerPlaytime({ '2026-12-30': HOUR })
    renderPng.mockReset().mockResolvedValue(bytes)
    commands.statsChartSaveViaPicker.mockResolvedValue(ok('saved'))
  })

  it('sends the picture with the dates of the range on the screen', async () => {
    await open()
    await save().trigger('click')
    await flushPromises()
    expect(renderPng.mock.calls[0]?.[1]).toMatchObject({ type: 'bar' })
    expect(commands.statsChartSaveViaPicker).toHaveBeenCalledWith(bytes, {
      headers: { 'gtt-chart-from': '2026-12-28', 'gtt-chart-to': '2027-01-03' },
    })
    expect(notice()).toBe('The picture was saved.')

    // The words were about that chart.
    await button('Line').trigger('click')
    expect(notice()).toBe('')
  })

  it('is off while a picture is being saved, and says nothing when the user cancels', async () => {
    const answer = deferred<unknown>()
    commands.statsChartSaveViaPicker.mockReturnValue(answer.promise)
    await open()
    await save().trigger('click')
    expect(save().element.disabled).toBe(true)
    await flushPromises()
    answer.resolve(ok('cancelled'))
    await flushPromises()
    expect(save().element.disabled).toBe(false)
    expect(notice()).toBe('')
    expect(alerts()).toEqual([])
  })

  it.each([
    [
      'the core refuses it',
      () => commands.statsChartSaveViaPicker.mockResolvedValue(fail('io', 'The disk is full.')),
      'The picture could not be saved. The disk is full.',
    ],
    [
      'it cannot be drawn',
      () => renderPng.mockRejectedValue(new ChartPictureError('The canvas gave no PNG')),
      'The picture of the chart could not be made. Try again.',
    ],
  ])('says so when %s', async (_, arrange, message) => {
    vi.spyOn(console, 'error').mockImplementation(() => {})
    arrange()
    await open()
    await save().trigger('click')
    await flushPromises()
    expect(alerts()).toEqual([message])
    expect(save().element.disabled).toBe(false)
  })

  it('is off while there is no chart', async () => {
    answerPlaytime()
    await open()
    expect(save().element.disabled).toBe(true)
  })
})
