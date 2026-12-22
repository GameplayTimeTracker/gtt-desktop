import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { resetStores } from '../stores'
import { mountApp } from '../test/app'
import { commands, emit, fail, ok, resetCore } from '../test/core'
import { deferred } from '../test/deferred'
import { alerts, button, field, hasButton, text } from '../test/dom'
import { cloudStatus } from './fixtures'

vi.mock('../bindings', () => import('../test/core'))

let app: Awaited<ReturnType<typeof mountApp>>

async function open(): Promise<void> {
  app = await mountApp('/settings')
  await flushPromises()
}
const section = (): string => {
  const found = document.querySelector<HTMLElement>('[aria-labelledby="settings-cloud"]')
  if (!found) throw new Error('no Cloud section')
  return text(found)
}

beforeEach(resetCore)
afterEach(() => {
  app.wrapper.unmount()
  resetStores()
  vi.restoreAllMocks()
})

async function typeAndConnect(url = 'gtt.example.com', device = 'Desk'): Promise<void> {
  await field('Server address').setValue(url)
  await field('Device name').setValue(device)
  await button('Connect').trigger('click')
  await flushPromises()
}

describe('connecting', () => {
  it('shows the fields, with the computer name as the placeholder', async () => {
    await open()
    expect(field('Device name').attributes('placeholder')).toBe('this computer’s name')
    expect(hasButton('Connect')).toBe(true)
  })

  it('sends the typed text once, waits for the browser, and shows the account when connected', async () => {
    const pending = deferred<ReturnType<typeof ok>>()
    commands.cloudConnectBegin.mockReturnValue(pending.promise)
    await open()
    await typeAndConnect()
    expect(commands.cloudConnectBegin).toHaveBeenCalledWith('gtt.example.com', 'Desk')
    expect(section()).toContain('Finish in your browser…')
    expect(hasButton('Cancel')).toBe(true)

    commands.cloudStatus.mockResolvedValue(ok(cloudStatus({ backfill_choice: null })))
    pending.resolve(ok({ outcome: 'connected' }))
    await flushPromises()
    expect(section()).toContain('Ada')
    expect(section()).toContain('Which sessions should GTT upload?')
  })

  it('cancels the pairing in the core when the user cancels the wait', async () => {
    const pending = deferred<ReturnType<typeof ok>>()
    commands.cloudConnectBegin.mockReturnValue(pending.promise)
    await open()
    await typeAndConnect()
    await button('Cancel').trigger('click')
    expect(commands.cloudConnectCancel).toHaveBeenCalledTimes(1)
    expect(section()).toContain('Connection cancelled')
    expect(hasButton('Connect')).toBe(true)
    // The begin that the cancel ended answers `cancelled`; the page has moved on already.
    pending.resolve(ok({ outcome: 'cancelled' }))
    await flushPromises()
    expect(alerts()).toEqual([])
    expect(hasButton('Connect')).toBe(true)
  })

  it.each([
    [{ outcome: 'cancelled' }, 'Connection cancelled.'],
    [{ outcome: 'declined' }, 'Nothing was changed.'],
  ])('shows a quiet note for %j', async (outcome, note) => {
    commands.cloudConnectBegin.mockResolvedValue(ok(outcome))
    await open()
    await typeAndConnect()
    expect(section()).toContain(note)
    expect(alerts()).toEqual([])
  })

  it('leaves the question about another account to the native dialog', async () => {
    commands.cloudConnectBegin.mockResolvedValue(
      ok({ outcome: 'other_user', pending_changes: 3, username: 'bob', display_name: 'Bob' }),
    )
    const answer = deferred<ReturnType<typeof ok>>()
    commands.cloudConnectReplace.mockReturnValue(answer.promise)
    await open()
    await typeAndConnect()
    // No page buttons: Rust asks, naming the waiting changes.
    expect(commands.cloudConnectReplace).toHaveBeenCalledWith(true)
    expect(section()).toContain('Bob (bob)')
    expect(section()).toContain('Answer the dialog')
    expect(hasButton('Replace the account')).toBe(false)
    expect(hasButton('Keep the old account')).toBe(false)

    // Declined in the dialog: nothing changed.
    answer.resolve(ok({ outcome: 'declined' }))
    await flushPromises()
    expect(section()).toContain('Nothing was changed.')
    expect(hasButton('Connect')).toBe(true)

    // Approved: connected.
    commands.cloudConnectReplace.mockResolvedValue(ok({ outcome: 'connected' }))
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus()))
    await typeAndConnect()
    expect(commands.cloudConnectReplace).toHaveBeenCalledTimes(2)
    expect(section()).toContain('Ada')
  })

  it.each([
    ['cloud.url_invalid', 'not a valid server address'],
    ['cloud.scheme_downgrade', 'plain http'],
    ['cloud.server_too_old', 'server is too old'],
    ['cloud.server_too_new', 'newer than this version'],
    ['cloud.desktop_too_old', 'version of GTT is too old'],
    ['cloud.server_not_set_up', 'no admin yet'],
    ['cloud.pairing_timeout', 'not approved in time'],
    ['cloud.unreachable', 'cannot reach the server'],
  ])('explains %s', async (code, words) => {
    commands.cloudConnectBegin.mockResolvedValue(fail(code))
    await open()
    await typeAndConnect()
    expect(alerts().join(' ')).toContain(words)
    expect(hasButton('Connect')).toBe(true)
  })
})

async function show(overrides = {}): Promise<void> {
  commands.cloudStatus.mockResolvedValue(ok(cloudStatus(overrides)))
  await open()
}

async function changeAddressTo(url: string): Promise<void> {
  await button('Change address').trigger('click')
  await field('New server address').setValue(url)
  await button('Sign in at the new address').trigger('click')
  await flushPromises()
}

describe('the account', () => {
  it('shows the server, the account, the status and the waiting changes', async () => {
    await show({ pending_changes: 4 })
    expect(section()).toContain('https://gtt.example.com')
    expect(section()).toContain('Ada')
    expect(section()).toContain('Connected')
    expect(section()).toContain('4 changes waiting')
    expect(section()).not.toContain('plain http')
    expect(section()).not.toContain('Secret Service')
    expect(hasButton('Forget server')).toBe(false)
  })

  it('warns about plain http and about a token in a file', async () => {
    await show({ plain_http: true, token_storage: 'file' })
    expect(section()).toContain('plain http')
    expect(section()).toContain('stored in a file')
  })

  it('shows the paused reason and the last error', async () => {
    await show({ paused_reason: 'cloud.server_too_old', last_error: 'cloud.unreachable' })
    expect(alerts().join(' ')).toContain('Sync is paused')
    await app.wrapper.unmount()
    await show({ last_error: 'cloud.unreachable' })
    expect(alerts().join(' ')).toContain('cannot reach the server')
  })

  it('offers Re-pair for needs_reauth, with the stored address and no typed text', async () => {
    commands.cloudConnectBegin.mockResolvedValue(ok({ outcome: 'connected' }))
    await show({ status: 'needs_reauth' })
    expect(section()).toContain('no longer accepts this computer')
    expect(hasButton('Forget server')).toBe(true)
    await button('Re-pair').trigger('click')
    await flushPromises()
    expect(commands.cloudConnectBegin).toHaveBeenCalledWith('https://gtt.example.com', '')
  })

  it('syncs now, toggles session sync and uploads the history', async () => {
    commands.cloudSyncNow.mockResolvedValue(ok(null))
    commands.cloudSetSessionSync.mockResolvedValue(ok(null))
    commands.cloudUploadHistory.mockResolvedValue(ok(12))
    await show()
    await button('Sync now').trigger('click')
    await flushPromises()
    expect(commands.cloudSyncNow).toHaveBeenCalled()
    await field('Upload my sessions').setValue(false)
    expect(commands.cloudSetSessionSync).toHaveBeenCalledWith(false)
    await button('Upload all history').trigger('click')
    await flushPromises()
    expect(section()).toContain('12 sessions queued')
  })

  it('shows a sync error as an alert', async () => {
    commands.cloudSyncNow.mockResolvedValue(fail('cloud.unreachable'))
    await show()
    await button('Sync now').trigger('click')
    await flushPromises()
    expect(alerts().join(' ')).toContain('cannot reach the server')
  })

  it('changes the address with a new pairing, and can cancel the wait', async () => {
    const pending = deferred<ReturnType<typeof ok>>()
    commands.cloudAccountChangeUrl.mockReturnValue(pending.promise)
    await show()
    await changeAddressTo('https://new.example.com')
    expect(commands.cloudAccountChangeUrl).toHaveBeenCalledWith('https://new.example.com')
    expect(section()).toContain('Finish in your browser…')
    await button('Cancel').trigger('click')
    expect(commands.cloudConnectCancel).toHaveBeenCalledTimes(1)
    pending.resolve(ok({ outcome: 'cancelled' }))
    await flushPromises()

    commands.cloudAccountChangeUrl.mockResolvedValue(ok({ outcome: 'connected' }))
    await button('Sign in at the new address').trigger('click')
    await flushPromises()
    expect(section()).toContain('The server address was changed.')
    expect(hasButton('Sign in at the new address')).toBe(false)
  })

  it('says nothing changed when the change dialog is declined', async () => {
    commands.cloudAccountChangeUrl.mockResolvedValue(ok({ outcome: 'declined' }))
    await show()
    await changeAddressTo('https://new.example.com')
    expect(section()).toContain('Nothing was changed.')
    expect(section()).not.toContain('The server address was changed.')
  })

  it('refuses a plain http address with its own text', async () => {
    commands.cloudAccountChangeUrl.mockResolvedValue(fail('cloud.https_required'))
    await show()
    await changeAddressTo('http://x')
    expect(alerts().join(' ')).toContain('must use https')
  })

  it('asks before it disconnects, and does nothing on Cancel', async () => {
    commands.cloudDisconnect.mockResolvedValue(ok(null))
    await show({ pending_changes: 2 })
    await button('Disconnect').trigger('click')
    expect(section()).toContain('2 changes waiting')
    expect(commands.cloudDisconnect).not.toHaveBeenCalled()
    await button('Cancel').trigger('click')
    expect(commands.cloudDisconnect).not.toHaveBeenCalled()
    await button('Disconnect').trigger('click')
    // The confirmation modal (ADR 0093) has its own Disconnect.
    await button('Disconnect', document.querySelector<HTMLElement>('[role="dialog"]')!).trigger(
      'click',
    )
    await flushPromises()
    expect(commands.cloudDisconnect).toHaveBeenCalled()
  })

  it('leaves the Forget server question to the native dialog', async () => {
    commands.cloudForget.mockResolvedValue(ok('declined'))
    await show({ status: 'disconnected', pending_changes: 5 })
    expect(section()).toContain('Disconnected')
    await button('Forget server').trigger('click')
    await flushPromises()
    // No page confirmation: Rust asks, naming the server and the waiting changes.
    expect(commands.cloudForget).toHaveBeenCalledTimes(1)
    expect(document.querySelector('.confirm')).toBeNull()
    expect(section()).toContain('Nothing was changed.')

    commands.cloudForget.mockResolvedValue(ok('forgotten'))
    commands.cloudStatus.mockResolvedValue(ok(null))
    await button('Forget server').trigger('click')
    await flushPromises()
    expect(hasButton('Connect')).toBe(true)
  })

  it('reloads on cloud-sync-changed', async () => {
    await show({ pending_changes: 1 })
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus({ pending_changes: 7 })))
    emit('cloud-sync-changed', { status: 'active', pending: 7 })
    await flushPromises()
    expect(section()).toContain('7 changes waiting')
  })
})

describe('the backfill prompt', () => {
  it.each([
    ['All sessions', 'all'],
    ['From now on', 'from_now'],
    ['None', 'none'],
  ])('%s calls cloud_backfill', async (name, choice) => {
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus({ backfill_choice: null })))
    commands.cloudBackfill.mockResolvedValue(ok(null))
    await open()
    await button(name).trigger('click')
    expect(commands.cloudBackfill).toHaveBeenCalledWith(choice)
  })

  it('does not show once the choice is stored', async () => {
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus()))
    await open()
    expect(section()).not.toContain('Which sessions')
  })
})

describe('games and sync details', () => {
  it('lists the games that need identifying and the rejections', async () => {
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus()))
    commands.cloudGamesUnidentified.mockResolvedValue(ok([{ game_id: 'g1', name: 'Hades' }]))
    commands.cloudRejections.mockResolvedValue(
      ok([
        {
          kind: 'session.upsert',
          entity_id: 's9',
          code: 'sessions.too_long',
          message: 'Too long',
          rejected_at: 1_700_000_000_000,
        },
      ]),
    )
    await open()
    expect(section()).toContain('Hades')
    expect(section()).toContain('sessions.too_long')
    expect(section()).toContain('Too long')
    await button('Identify… Hades').trigger('click')
    await flushPromises()
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Identify “Hades”')
  })
})

const deviceValue = () => (field('Device name').element as HTMLInputElement).value

describe('the device name', () => {
  it('is filled with the name that the core would use', async () => {
    await open()
    expect(deviceValue()).toBe('Gaming PC')
    await field('Server address').setValue('gtt.example.com')
    commands.cloudConnectBegin.mockResolvedValue(ok({ outcome: 'connected' }))
    await button('Connect').trigger('click')
    await flushPromises()
    expect(commands.cloudConnectBegin).toHaveBeenCalledWith('gtt.example.com', 'Gaming PC')
  })

  it.each(['Laptop', ''])('does not replace what the user typed (%j)', async (typed) => {
    const name = deferred<string>()
    commands.cloudDefaultDeviceName.mockReturnValue(name.promise)
    await open()
    await field('Device name').setValue(typed)
    name.resolve('Gaming PC')
    await flushPromises()
    expect(deviceValue()).toBe(typed)
  })

  it('may be emptied, and the empty text is sent', async () => {
    commands.cloudConnectBegin.mockResolvedValue(ok({ outcome: 'connected' }))
    await open()
    await typeAndConnect('gtt.example.com', '')
    expect(commands.cloudConnectBegin).toHaveBeenCalledWith('gtt.example.com', '')
  })

  it('stays empty, with no alert, when the command fails', async () => {
    commands.cloudDefaultDeviceName.mockRejectedValue(new Error('no'))
    await open()
    expect(deviceValue()).toBe('')
    expect(alerts()).toEqual([])
  })

  it('is not asked for by Re-pair', async () => {
    await show({ status: 'needs_reauth' })
    expect(commands.cloudDefaultDeviceName).not.toHaveBeenCalled()
  })

  it('takes an answer after the page is gone without an error', async () => {
    const name = deferred<string>()
    commands.cloudDefaultDeviceName.mockReturnValue(name.promise)
    const errors = vi.spyOn(console, 'error')
    await open()
    app.wrapper.unmount()
    name.resolve('Gaming PC')
    await flushPromises()
    expect(errors).not.toHaveBeenCalled()
  })
})

const mark = () => document.querySelector<HTMLElement>('.mark')
const checked = (overrides = {}) =>
  commands.cloudCheckConnection.mockResolvedValue(ok(cloudStatus(overrides)))

describe('the state of the server', () => {
  it('checks once when the section opens, and shows a dot with a text for a server that answers', async () => {
    checked()
    await show({ reachable: null, last_answer_at: null })
    expect(commands.cloudCheckConnection).toHaveBeenCalledTimes(1)
    expect(mark()?.querySelector('.mark__dot')?.getAttribute('aria-hidden')).toBe('true')
    expect(text(mark()!)).toBe('The server answers.')
    emit('cloud-sync-changed')
    await flushPromises()
    expect(commands.cloudCheckConnection).toHaveBeenCalledTimes(1)
  })

  it('says "Checking…" while the check runs and nothing is known', async () => {
    const pending = deferred<unknown>()
    commands.cloudCheckConnection.mockReturnValue(pending.promise)
    await show({ reachable: null })
    expect(text(mark()!)).toBe('Checking…')
    pending.resolve(ok(cloudStatus({ reachable: true })))
    await flushPromises()
    expect(text(mark()!)).toBe('The server answers.')
  })

  it.each([
    [1_700_000_000_000, `Last answer: ${new Date(1_700_000_000_000).toLocaleString()}.`],
    [null, 'The server has not answered yet.'],
  ])(
    'marks a server that does not answer, with a tooltip that the keyboard reaches (%s)',
    async (last_answer_at, words) => {
      checked({ reachable: false, last_answer_at })
      await show({ reachable: null })
      const mine = button('The server does not answer')
      const tip = document.getElementById(mine.attributes('aria-describedby')!)!
      expect(tip.getAttribute('role')).toBe('tooltip')
      expect(text(tip)).toBe(`No answer from the server. ${words}`)
      expect(mine.element.tabIndex).toBe(0)
      expect(mark()?.querySelector('.mark__dot')).toBeNull()
    },
  )

  it('follows cloud-sync-changed', async () => {
    checked()
    await show()
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus({ reachable: false })))
    emit('cloud-sync-changed')
    await flushPromises()
    expect(hasButton('The server does not answer')).toBe(true)
  })

  it('drops the answer of the check when a newer status was read meanwhile', async () => {
    const pending = deferred<unknown>()
    commands.cloudCheckConnection.mockReturnValue(pending.promise)
    await show()
    commands.cloudStatus.mockResolvedValue(ok(cloudStatus({ reachable: false })))
    emit('cloud-sync-changed')
    await flushPromises()
    pending.resolve(ok(cloudStatus({ reachable: true })))
    await flushPromises()
    expect(hasButton('The server does not answer')).toBe(true)
  })

  it('keeps what it shows, with no alert, when the check fails', async () => {
    commands.cloudCheckConnection.mockResolvedValue(fail('internal.database'))
    await show()
    expect(text(mark()!)).toBe('The server answers.')
    expect(alerts()).toEqual([])
  })

  it('shows no mark when the check fails and nothing is known', async () => {
    commands.cloudCheckConnection.mockResolvedValue(fail('internal.database'))
    await show({ reachable: null })
    expect(text(mark()!)).toBe('')
  })

  it.each(['needs_reauth', 'disconnected'])('shows no mark while %s', async (status) => {
    await show({ status, reachable: false })
    expect(mark()).toBeNull()
  })

  it('takes a late answer after the page is gone without an error', async () => {
    const pending = deferred<unknown>()
    commands.cloudCheckConnection.mockReturnValue(pending.promise)
    const errors = vi.spyOn(console, 'error')
    await show()
    app.wrapper.unmount()
    pending.resolve(ok(cloudStatus({ reachable: false })))
    await flushPromises()
    expect(errors).not.toHaveBeenCalled()
  })
})
