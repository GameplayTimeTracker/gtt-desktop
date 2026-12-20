import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { resetStores } from '../stores'
import { mountApp } from '../test/app'
import { commands, emit, fail, ok, resetCore } from '../test/core'
import { alerts, button, field, hasButton, text } from '../test/dom'
import { cloudStatus, savesStatus } from './fixtures'

vi.mock('../bindings', () => import('../test/core'))

let app: Awaited<ReturnType<typeof mountApp>>

beforeEach(resetCore)
afterEach(() => {
  app.wrapper.unmount()
  resetStores()
})

async function open(path = '/settings'): Promise<void> {
  app = await mountApp(path)
  await flushPromises()
}
const section = (): string => {
  const found = document.querySelector<HTMLElement>('[aria-labelledby="settings-cloud"]')
  if (!found) throw new Error('no Cloud section')
  return text(found)
}
const dialog = (): HTMLElement | null => document.body.querySelector('[role="dialog"]')
const switchBox = () => field('Cloud backups').element as HTMLInputElement

describe('the Cloud backups switch in Settings → Cloud', () => {
  it('is hidden while the server has no save storage', async () => {
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus()))
    await open()
    expect(section()).toContain('Ada')
    expect(section()).not.toContain('Cloud backups')
  })

  it('is hidden without an account, and without an active account', async () => {
    await open()
    expect(section()).not.toContain('Cloud backups')
    app.wrapper.unmount()
    resetStores()
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ status: 'disconnected' })))
    await open()
    expect(section()).not.toContain('Cloud backups')
  })

  it('shows its state and one line of explanation', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await open()
    expect(switchBox().checked).toBe(true)
    expect(section()).toContain('uploads the snapshots of your games')
    app.wrapper.unmount()
    resetStores()
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ cloud_backups: 'off' })))
    await open()
    expect(switchBox().checked).toBe(false)
  })

  it('turns the switch on and off through the core, and reads the status again', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ cloud_backups: 'off' })))
    commands.cloudSetCloudBackups.mockResolvedValue(ok(2))
    await open()
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await field('Cloud backups').setValue(true)
    await flushPromises()
    expect(commands.cloudSetCloudBackups).toHaveBeenCalledWith(true)
    expect(switchBox().checked).toBe(true)

    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ cloud_backups: 'off' })))
    await field('Cloud backups').setValue(false)
    await flushPromises()
    expect(commands.cloudSetCloudBackups).toHaveBeenLastCalledWith(false)
    expect(switchBox().checked).toBe(false)
  })

  it('shows a failure and puts the box back to what the core stored', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    commands.cloudSetCloudBackups.mockResolvedValue(fail('cloud.no_account'))
    await open()
    await field('Cloud backups').setValue(false)
    await flushPromises()
    expect(alerts()).toEqual(['There is no server account on this computer.'])
    expect(switchBox().checked).toBe(true)
  })

  it('says that save files go unencrypted to a plain http server', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await open()
    expect(section()).not.toContain('save files go to it unencrypted')
    app.wrapper.unmount()
    resetStores()
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ plain_http: true })))
    await open()
    expect(section()).toContain('save files go to it unencrypted')
  })

  it('shows the notice of a full quota', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ uploads_paused: 'quota_exceeded' })))
    await open()
    expect(section()).toContain(
      'Cloud storage is full: the quota covers stored files, uploads in progress and snapshot entries. Free space in the web app or ask an admin.',
    )
    expect(section()).not.toContain('may not upload')
  })

  it('shows the notice of a device that may not upload', async () => {
    commands.cloudStatus.mockResolvedValue(
      ok(savesStatus({ uploads_paused: 'upload_not_allowed' })),
    )
    await open()
    expect(section()).toContain(
      "This device may not upload saves. Allow it in the web app's Devices page.",
    )
  })

  it('shows a notice on a change of the status event, and removes it again', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await open()
    expect(section()).not.toContain('Cloud storage is full')
    commands.cloudStatus.mockResolvedValue(ok(savesStatus({ uploads_paused: 'quota_exceeded' })))
    emit('cloud-sync-changed')
    await flushPromises()
    expect(section()).toContain('Cloud storage is full')
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    emit('cloud-sync-changed')
    await flushPromises()
    expect(section()).not.toContain('Cloud storage is full')
  })

  it('says what the server refused in words for a snapshot upload', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    commands.cloudRejections.mockResolvedValue(
      ok([
        {
          kind: 'snapshot.upload',
          entity_id: 'sn1',
          code: 'snapshots.invalid_manifest',
          message: 'A path is not allowed',
          rejected_at: 1_700_000_000_000,
        },
      ]),
    )
    await open()
    expect(section()).toContain('Snapshot upload')
    expect(section()).toContain('snapshots.invalid_manifest')
    expect(section()).toContain('A path is not allowed')
  })
})

const prompt = (overrides = {}) => savesStatus({ cloud_backups_prompt: true, ...overrides })

describe('the cloud backups modal', () => {
  it('does not show while no prompt waits', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await open('/')
    expect(dialog()).toBeNull()
    expect(commands.cloudExistingSnapshots).not.toHaveBeenCalled()
  })

  it('does not show without save storage', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt({ save_storage: false })))
    await open('/')
    expect(dialog()).toBeNull()
  })

  it('asks about the newest backup of N games, on any page of the app', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(
      ok({ waits: true, games: 3, total_size: 5 * 1024 * 1024 }),
    )
    await open('/')
    expect(dialog()?.getAttribute('aria-modal')).toBe('true')
    const words = text(dialog()!)
    expect(words).toContain('Cloud backups are on')
    expect(words).toContain('Settings → Cloud')
    expect(words).toContain('Each game also has its own switch')
    expect(words).toContain('Upload the newest backup of 3 games (about 5.0 MB)?')
    expect(hasButton('Upload')).toBe(true)
    expect(hasButton('Not now')).toBe(true)
    expect(hasButton('OK')).toBe(false)
  })

  it('says game for one game', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(
      ok({ waits: true, games: 1, total_size: 1024 }),
    )
    await open('/')
    expect(text(dialog()!)).toContain('Upload the newest backup of 1 game (about 1.0 KB)?')
  })

  it('sends upload, and closes when the status says that nothing waits any more', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(
      ok({ waits: true, games: 2, total_size: 1024 }),
    )
    commands.cloudAnswerExistingSnapshots.mockResolvedValue(ok(2))
    await open('/')
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await button('Upload').trigger('click')
    await flushPromises()
    expect(commands.cloudAnswerExistingSnapshots).toHaveBeenCalledWith('upload')
    expect(dialog()).toBeNull()
  })

  it('sends skip for Not now', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(
      ok({ waits: true, games: 2, total_size: 1024 }),
    )
    commands.cloudAnswerExistingSnapshots.mockResolvedValue(ok(0))
    await open('/')
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await button('Not now').trigger('click')
    await flushPromises()
    expect(commands.cloudAnswerExistingSnapshots).toHaveBeenCalledWith('skip')
    expect(dialog()).toBeNull()
  })

  it('shows the notice and OK alone without existing snapshots; OK answers skip', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(ok({ waits: true, games: 0, total_size: 0 }))
    commands.cloudAnswerExistingSnapshots.mockResolvedValue(ok(0))
    await open('/')
    expect(text(dialog()!)).not.toContain('Upload the newest')
    expect(hasButton('Upload')).toBe(false)
    expect(hasButton('Not now')).toBe(false)
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    await button('OK').trigger('click')
    await flushPromises()
    expect(commands.cloudAnswerExistingSnapshots).toHaveBeenCalledWith('skip')
    expect(dialog()).toBeNull()
  })

  it('stays open with an alert when the answer fails, and can answer again', async () => {
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    commands.cloudExistingSnapshots.mockResolvedValue(ok({ waits: true, games: 0, total_size: 0 }))
    commands.cloudAnswerExistingSnapshots.mockResolvedValueOnce(fail('cloud.not_connected'))
    await open('/')
    await button('OK').trigger('click')
    await flushPromises()
    expect(alerts(dialog()!)).toEqual(['GTT is not connected to the server. Connect first.'])
    expect(button('OK').attributes('disabled')).toBeUndefined()
  })

  it('opens on a status event, and Escape does not answer', async () => {
    commands.cloudStatus.mockResolvedValue(ok(savesStatus()))
    commands.cloudExistingSnapshots.mockResolvedValue(ok({ waits: true, games: 0, total_size: 0 }))
    await open('/')
    expect(dialog()).toBeNull()
    commands.cloudStatus.mockResolvedValue(ok(prompt()))
    emit('cloud-sync-changed')
    await flushPromises()
    expect(dialog()).not.toBeNull()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushPromises()
    expect(dialog()).not.toBeNull()
    expect(commands.cloudAnswerExistingSnapshots).not.toHaveBeenCalled()
  })
})
