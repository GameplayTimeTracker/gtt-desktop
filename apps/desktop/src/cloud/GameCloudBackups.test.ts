import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { localDateTimeFormatter } from '../game/localTime'
import { resetStores } from '../stores'
import { openGame, progressEvent } from '../test/backups'
import { commands, emit, fail, ok, resetCore } from '../test/core'
import { deferred } from '../test/deferred'
import { alerts, button, field, hasButton, text } from '../test/dom'
import { backupConfig, snapshot } from '../test/fixtures'
import { useTimeZone } from '../test/timezone'
import type { BackupConfig } from '../models'
import { cloudSnapshot, cloudStatus, savesStatus } from './fixtures'

vi.mock('../bindings', () => import('../test/core'))

useTimeZone('America/New_York')

const format = (epochMs: number): string => localDateTimeFormatter()(epochMs)
const T0 = Date.UTC(2026, 11, 14, 20, 0)

let app: Awaited<ReturnType<typeof openGame>>
beforeEach(() => {
  resetCore()
  commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
})
afterEach(() => {
  app?.wrapper.unmount()
  resetStores()
})

const page = (ids: string[], next: string | null = null) =>
  ok({
    snapshots: ids.map((id, i) => cloudSnapshot({ id, created_at: T0 - i * 3_600_000 })),
    next_before: next,
  })

const panel = (): HTMLElement | null => {
  for (const h2 of document.querySelectorAll('h2')) {
    if (h2.textContent === 'Cloud backups') return h2.closest('section')
  }
  return null
}
const panelText = (): string => text(panel()!)
const rowOf = (id: string): HTMLElement =>
  panel()!.querySelector<HTMLElement>(`li[data-cloud-snapshot-id="${id}"]`)!
const dialog = (): HTMLElement | null => document.body.querySelector('[role="dialog"]')
const NORMAL = 'Restore the files'
const EXACT = 'Restore exactly'
const radio = (label: string): HTMLInputElement => {
  const input = [...dialog()!.querySelectorAll('label')].find(
    (l) => l.textContent === label,
  )?.control
  if (!(input instanceof HTMLInputElement)) throw new Error(`no radio ${label}`)
  return input
}

async function open(config: BackupConfig | null = backupConfig()): Promise<void> {
  app = await openGame(config, [])
}
async function openRestore(id: string): Promise<void> {
  await button(/^Restore the cloud backup/, rowOf(id)).trigger('click')
  await flushPromises()
}

describe('when the section shows', () => {
  it.each([
    ['no account', null],
    ['a server without save storage', cloudStatus()],
    ['a disconnected account', savesStatus({ status: 'disconnected' })],
    ['an account that needs re-pairing', savesStatus({ status: 'needs_reauth' })],
  ])('is hidden with %s', async (_name, status) => {
    commands.cloudStatus.mockResolvedValue(ok(status))
    await open()
    expect(panel()).toBeNull()
    expect(commands.cloudSnapshots).not.toHaveBeenCalled()
  })

  it('shows for an active account on a server with save storage', async () => {
    commands.cloudSnapshots.mockResolvedValue(page([]))
    await open()
    expect(panel()).not.toBeNull()
  })

  it('needs a save folder first, and lists nothing without one', async () => {
    await open(null)
    expect(panelText()).toContain('Choose a save folder in Save backups first')
    expect(hasButton('Load more')).toBe(false)
    expect(commands.cloudSnapshots).not.toHaveBeenCalled()
    expect(panel()!.querySelector('input[type="checkbox"]')).toBeNull()
  })
})

describe('the game toggle', () => {
  beforeEach(() => commands.cloudSnapshots.mockResolvedValue(page([])))

  it('shows the stored value', async () => {
    await open(backupConfig({ cloud_sync: false }))
    expect((field('Back up this game to the cloud').element as HTMLInputElement).checked).toBe(
      false,
    )
  })

  it('sets the toggle through the core and shows the stored config', async () => {
    commands.backupsConfigSetCloudSync.mockResolvedValue(ok(backupConfig({ cloud_sync: false })))
    await open()
    await field('Back up this game to the cloud').setValue(false)
    await flushPromises()
    expect(commands.backupsConfigSetCloudSync).toHaveBeenCalledWith('g1', false)
    expect((field('Back up this game to the cloud').element as HTMLInputElement).checked).toBe(
      false,
    )
    expect(alerts(panel()!)).toEqual([])
  })

  it('shows a refusal and keeps the stored value', async () => {
    commands.backupsConfigSetCloudSync.mockResolvedValue(fail('backups.no_config'))
    await open()
    await field('Back up this game to the cloud').setValue(false)
    await flushPromises()
    expect(alerts(panel()!)).toEqual(['This game has no save folder. Choose one first.'])
    expect((field('Back up this game to the cloud').element as HTMLInputElement).checked).toBe(true)
  })

  it('says when the global switch is off', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ cloud_backups: 'off' })))
    await open()
    expect(panelText()).toContain('Cloud backups are off in Settings → Cloud')
  })
})

describe('the list of server snapshots', () => {
  it('lists the first page newest first, with date, trigger, size and device', async () => {
    commands.cloudSnapshots.mockResolvedValue(page(['r1', 'r2']))
    await open()
    expect(commands.cloudSnapshots).toHaveBeenCalledWith('g1', null)
    const first = text(rowOf('r1'))
    expect(first).toContain(format(T0))
    expect(first).toContain('Manual')
    expect(first).toContain('12 files, 3.0 MB')
    expect(first).toContain('Device: Desk')
    expect(text(rowOf('r2'))).toContain(format(T0 - 3_600_000))
    const order = [...panel()!.querySelectorAll('li[data-cloud-snapshot-id]')].map(
      (li) => (li as HTMLElement).dataset.cloudSnapshotId,
    )
    expect(order).toEqual(['r1', 'r2'])
    expect(hasButton('Load more')).toBe(false)
  })

  it('leaves out the device when it is gone', async () => {
    commands.cloudSnapshots.mockResolvedValue(
      ok({ snapshots: [cloudSnapshot({ device_name: null })], next_before: null }),
    )
    await open()
    expect(text(rowOf('r1'))).not.toContain('Device')
  })

  it('says when the server has none', async () => {
    commands.cloudSnapshots.mockResolvedValue(page([]))
    await open()
    expect(panelText()).toContain('The server has no backup of this game yet.')
  })

  it('loads the next page with next_before, and the button goes with the last page', async () => {
    commands.cloudSnapshots.mockResolvedValueOnce(page(['r1', 'r2'], 'cursor-1'))
    await open()
    commands.cloudSnapshots.mockResolvedValueOnce(page(['r3'], null))
    await button('Load more').trigger('click')
    await flushPromises()
    expect(commands.cloudSnapshots).toHaveBeenLastCalledWith('g1', 'cursor-1')
    expect(panel()!.querySelectorAll('li[data-cloud-snapshot-id]')).toHaveLength(3)
    expect(hasButton('Load more')).toBe(false)
  })

  it('shows a failed page, keeps the loaded ones, and lets the user load again', async () => {
    commands.cloudSnapshots.mockResolvedValueOnce(page(['r1'], 'cursor-1'))
    await open()
    commands.cloudSnapshots.mockResolvedValueOnce(fail('cloud.unreachable'))
    await button('Load more').trigger('click')
    await flushPromises()
    expect(alerts(panel()!)).toEqual([
      'GTT cannot reach the server. Check the address and your connection.',
    ])
    expect(rowOf('r1')).not.toBeNull()
    expect(button('Load more').attributes('disabled')).toBeUndefined()
  })

  it('shows a failed list with Try again', async () => {
    commands.cloudSnapshots.mockResolvedValueOnce(fail('cloud.unreachable'))
    await open()
    expect(alerts(panel()!)[0]).toContain('GTT cannot reach the server.')
    commands.cloudSnapshots.mockResolvedValueOnce(page(['r1']))
    await button('Try again', panel()!).trigger('click')
    await flushPromises()
    expect(rowOf('r1')).not.toBeNull()
    expect(alerts(panel()!)).toEqual([])
  })
})

describe('a game that is not linked', () => {
  beforeEach(() => commands.cloudSnapshots.mockResolvedValue(fail('cloud.not_mapped')))

  it('says so and offers Identify, with no list', async () => {
    await open()
    expect(panelText()).toContain('This game is not linked to a game on the server yet')
    expect(alerts(panel()!)).toEqual([])
    expect(hasButton(/^Restore/, panel()!)).toBe(false)
    await button('Identify…', panel()!).trigger('click')
    await flushPromises()
    expect(dialog()?.textContent).toContain('Identify “Hades”')
  })

  it('loads the list when a sync run maps the game', async () => {
    await open()
    commands.cloudSnapshots.mockResolvedValue(page(['r1']))
    emit('cloud-sync-changed')
    await flushPromises()
    expect(rowOf('r1')).not.toBeNull()
    expect(panelText()).not.toContain('not linked')
  })
})

describe('a device that may not download', () => {
  it('shows a notice and no Restore when the list is refused', async () => {
    commands.cloudSnapshots.mockResolvedValue(fail('cloud.download_not_allowed'))
    await open()
    expect(panelText()).toContain('does not let this computer download saves')
    expect(alerts(panel()!)).toEqual([])
    expect(hasButton(/^Restore/, panel()!)).toBe(false)
  })

  it('hides Restore once a restore is refused', async () => {
    commands.cloudSnapshots.mockResolvedValue(page(['r1']))
    commands.cloudRestore.mockResolvedValue(fail('cloud.download_not_allowed'))
    await open()
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(alerts(dialog()!)).toEqual([
      'The server does not allow this computer to download saves.',
    ])
    await button('Cancel', dialog()!).trigger('click')
    await flushPromises()
    expect(panelText()).toContain('does not let this computer download saves')
    expect(hasButton(/^Restore/, panel()!)).toBe(false)
  })
})

const restored = (overrides = {}) =>
  ok({
    snapshot_id: 'local1',
    restore: {
      outcome: 'restored',
      summary: {
        files_written: 12,
        files_deleted: 0,
        links_left: [],
        not_deleted: [],
        pre_restore_snapshot_id: null,
        ...overrides,
      },
    },
  })

describe('restoring a server snapshot', () => {
  beforeEach(() => commands.cloudSnapshots.mockResolvedValue(page(['r1', 'r2'])))

  it('opens a dialog that says what the snapshot is and offers both modes', async () => {
    await open()
    await openRestore('r2')
    expect(dialog()?.getAttribute('aria-modal')).toBe('true')
    expect(text(dialog()!)).toContain(format(T0 - 3_600_000))
    expect(text(dialog()!)).toContain('from Desk')
    expect(radio(NORMAL).checked).toBe(true)
    expect(radio(EXACT).checked).toBe(false)
    expect(commands.cloudRestore).not.toHaveBeenCalled()
  })

  it('calls the core with the game, the server ID and a normal restore, then shows the summary', async () => {
    commands.cloudRestore.mockResolvedValue(restored())
    await open()
    await openRestore('r2')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(commands.cloudRestore).toHaveBeenCalledWith('g1', 'r2', false)
    expect(text(dialog()!)).toContain('Restored: 12 files written.')
    await button('Close', dialog()!).trigger('click')
    expect(dialog()).toBeNull()
  })

  it('sends exact for Restore exactly and reports the deleted files', async () => {
    commands.cloudRestore.mockResolvedValue(restored({ files_deleted: 2 }))
    await open()
    await openRestore('r1')
    radio(EXACT).click()
    await flushPromises()
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(commands.cloudRestore).toHaveBeenCalledWith('g1', 'r1', true)
    expect(text(dialog()!)).toContain('12 files written, 2 files deleted')
  })

  it('reloads the local snapshots after a restore, for the From the cloud one', async () => {
    commands.cloudRestore.mockResolvedValue(restored())
    await open()
    const loads = commands.backupsSnapshotsList.mock.calls.length
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(commands.backupsSnapshotsList.mock.calls.length).toBeGreaterThan(loads)
  })

  it('shows the download progress, and the restore after it', async () => {
    const pending = deferred<ReturnType<typeof ok>>()
    commands.cloudRestore.mockReturnValue(pending.promise)
    await open()
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(text(dialog()!)).toContain('Downloading, then waiting for you to confirm')
    emit('backup-progress', progressEvent({ operation: 'cloud_download', done_files: 4 }))
    await flushPromises()
    expect(text(dialog()!)).toContain('Downloading from the cloud…')
    expect(text(dialog()!)).toContain('4 of 10 files')
    expect(button('Cancel', dialog()!).attributes('disabled')).toBeDefined()
    // The Restore buttons of the page wait too.
    expect(button(/^Restore the cloud backup/, rowOf('r2')).attributes('disabled')).toBeDefined()
    emit('backup-progress', progressEvent({ operation: 'cloud_download', finished: true }))
    emit('backup-progress', progressEvent({ operation: 'restore', done_files: 7 }))
    await flushPromises()
    expect(text(dialog()!)).toContain('Restoring…')
    pending.resolve(restored())
    await flushPromises()
    expect(text(dialog()!)).toContain('Restored')
  })

  it('goes back to the form when the user declines the native dialog, and says the download stays', async () => {
    commands.cloudRestore.mockResolvedValue(
      ok({ snapshot_id: 'local1', restore: { outcome: 'declined' } }),
    )
    await open()
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(text(dialog()!)).toContain('Nothing was restored')
    expect(text(dialog()!)).toContain('From the cloud')
    expect(alerts(dialog()!)).toEqual([])
    expect(button('Restore…', dialog()!).attributes('disabled')).toBeUndefined()
    expect(commands.cloudRestore).toHaveBeenCalledTimes(1)
  })

  it.each([
    ['cloud.bad_response', 'cannot use, or that fails its checks'],
    ['cloud.unreachable', 'cannot reach the server'],
    ['backups.game_running', 'The game is running'],
  ])('shows %s as an alert and stays on the form', async (code, words) => {
    commands.cloudRestore.mockResolvedValue(fail(code))
    await open()
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(alerts(dialog()!)).toHaveLength(1)
    expect(alerts(dialog()!)[0]).toContain(words)
    expect(button('Restore…', dialog()!).attributes('disabled')).toBeUndefined()
  })

  it('says it stopped half way for a failure after the restore began', async () => {
    commands.cloudRestore.mockResolvedValue(
      fail('backups.write_failed', 'x', { pre_restore_snapshot_id: null }),
    )
    await open()
    await openRestore('r1')
    await button('Restore…', dialog()!).trigger('click')
    await flushPromises()
    expect(text(dialog()!)).toContain('stopped half way')
  })

  it('closes with Cancel and gives the focus back to the button of the row', async () => {
    await open()
    await openRestore('r2')
    await button('Cancel', dialog()!).trigger('click')
    await flushPromises()
    expect(dialog()).toBeNull()
    expect(document.activeElement).toBe(rowOf('r2').querySelector('button[data-action="restore"]'))
  })

  it('does not call the core while a local snapshot runs', async () => {
    await open()
    await openRestore('r1')
    emit('backup-progress', progressEvent({ operation: 'snapshot' }))
    await flushPromises()
    expect(button('Restore…', dialog()!).attributes('disabled')).toBeDefined()
  })
})

it('keeps the list of local snapshots apart from the list on the server', async () => {
  commands.cloudSnapshots.mockResolvedValue(page(['r1']))
  app = await openGame(backupConfig(), [snapshot({ id: 'local1' })])
  expect(document.querySelectorAll('li[data-snapshot-id]')).toHaveLength(1)
  expect(panel()!.querySelectorAll('li[data-cloud-snapshot-id]')).toHaveLength(1)
})
