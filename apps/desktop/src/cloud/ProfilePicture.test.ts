import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { commands, emit, fail, ok, resetCore } from '../test/core'
import { alerts, button, hasButton, text } from '../test/dom'
import PictureCropper from './PictureCropper.vue'
import PrivateSessionSwitch from './PrivateSessionSwitch.vue'
import ProfilePictureSection from './ProfilePictureSection.vue'

vi.mock('../bindings', () => import('../test/core'))
vi.mock('../assets', async (original) => ({
  ...(await original<typeof import('../assets')>()),
  assetUrl: (file: string | null | undefined) => (file ? `asset://${file}` : null),
}))

const PNG = 'data:image/png;base64,AAAA'
const choice = (over = {}) => ({
  token: 'tok',
  width: 2000,
  height: 1000,
  preview: PNG,
  format: 'png' as const,
  ...over,
})
const status = (over = {}) => ({
  available: true,
  picture_file: null,
  pending: false,
  updated_at: null,
  ...over,
})

let wrapper: ReturnType<typeof mount> | null = null
beforeEach(resetCore)
afterEach(() => {
  wrapper?.unmount()
  wrapper = null
})

/** Gives the preview image of the cropper a size, as the browser does after loading it. */
async function loadPreview(width: number, height: number): Promise<void> {
  const img = document.querySelector<HTMLImageElement>('.crop__image')!
  Object.defineProperty(img, 'naturalWidth', { value: width, configurable: true })
  Object.defineProperty(img, 'naturalHeight', { value: height, configurable: true })
  img.dispatchEvent(new Event('load'))
  await flushPromises()
}

async function mountSection() {
  wrapper = mount(ProfilePictureSection, { props: { name: 'Ada' }, attachTo: document.body })
  await flushPromises()
}

async function mountCropper() {
  wrapper = mount(PictureCropper, {
    props: { choice: choice(), busy: false, error: null },
    attachTo: document.body,
  })
  await loadPreview(1000, 500)
}
const saved = () => wrapper!.emitted('save')?.[0]?.[0]
const item = (id: string, current: boolean) => ({
  id,
  created_at: 1_700_000_000_000,
  current,
  preview: PNG,
})
const privacy = (over = {}) => ({
  available: true,
  private_now: false,
  private_session_on: false,
  default_visibility: 'public' as const,
  until: null,
  pending: false,
  ...over,
})
async function mountSwitch() {
  wrapper = mount(PrivateSessionSwitch, { attachTo: document.body })
  await flushPromises()
}
const box = () => document.querySelector<HTMLInputElement>('input[type="checkbox"]')!

describe('PictureCropper', () => {
  it('starts with the centred largest square, scaled to image pixels', async () => {
    await mountCropper()
    await button('Save').trigger('click')
    expect(saved()).toEqual({ x: 500, y: 0, size: 1000 })
  })

  it('moves with the arrow keys; a half-size preview doubles the crop', async () => {
    await mountCropper()
    const frame = document.querySelector<HTMLElement>('.crop__frame')!
    // 500 px high preview: the step is 10 preview pixels.
    await frame.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }))
    await frame.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }))
    await flushPromises()
    await button('Save').trigger('click')
    expect(saved()).toEqual({ x: 460, y: 0, size: 1000 })
  })

  it('resizes with Shift and the arrows, plus, minus, and the wheel', async () => {
    await mountCropper()
    const frame = document.querySelector<HTMLElement>('.crop__frame')!
    const key = (init: KeyboardEventInit) =>
      frame.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, ...init }))
    key({ key: '-' })
    key({ key: 'ArrowLeft', shiftKey: true })
    frame.dispatchEvent(new WheelEvent('wheel', { deltaY: 100, bubbles: true, cancelable: true }))
    await flushPromises()
    await button('Save').trigger('click')
    // 500 - 3 * 10 = 470 preview pixels, centred at 500, 250: x = 265, y = 15.
    expect(saved()).toEqual({ x: 530, y: 30, size: 940 })
    key({ key: '+' })
    await flushPromises()
    await button('Save').trigger('click')
    expect((wrapper!.emitted('save')![1] as unknown[])[0]).toEqual({ x: 520, y: 20, size: 960 })
  })

  it('stays inside the image', async () => {
    await mountCropper()
    const frame = document.querySelector<HTMLElement>('.crop__frame')!
    for (let i = 0; i < 100; i++) {
      frame.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))
    }
    await flushPromises()
    await button('Save').trigger('click')
    expect(saved()).toEqual({ x: 1000, y: 0, size: 1000 })
  })

  it('cancels with Cancel and Escape', async () => {
    await mountCropper()
    await button('Cancel').trigger('click')
    document
      .querySelector('.crop')!
      .dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    expect(wrapper!.emitted('cancel')).toHaveLength(2)
  })
})

describe('ProfilePictureSection', () => {
  it('is hidden when the picture is not available', async () => {
    await mountSection()
    expect(wrapper!.html()).not.toContain('Profile picture')
  })

  it('shows the initial when there is no picture, and the asset URL when there is one', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    await mountSection()
    expect(text()).toContain('You have no picture')
    expect(document.querySelector('.picture__initial')?.textContent).toBe('A')
    expect(hasButton('Remove picture')).toBe(false)

    commands.picturesStatus.mockResolvedValue(ok(status({ picture_file: '/img/p.png' })))
    emit('profile-changed')
    await flushPromises()
    expect(document.querySelector('img.picture__image')?.getAttribute('src')).toBe(
      'asset:///img/p.png',
    )
    expect(hasButton('Remove picture')).toBe(true)
  })

  it('says when a change waits for the server', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status({ pending: true })))
    await mountSection()
    expect(text()).toContain('Waiting to sync')
  })

  it('does nothing when the picker is cancelled', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValue(ok(null))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    expect(document.querySelector('.crop')).toBeNull()
    expect(alerts()).toEqual([])
  })

  it('crops and saves in image pixels', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValue(ok(choice()))
    commands.picturesUpload.mockResolvedValue(ok(null))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    await loadPreview(1000, 500)
    await button('Save').trigger('click')
    await flushPromises()
    expect(commands.picturesUpload).toHaveBeenCalledWith('tok', { x: 500, y: 0, size: 1000 })
    expect(document.querySelector('.crop')).toBeNull()
  })

  it('closes the crop step on Cancel without uploading', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValue(ok(choice()))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    await button('Cancel').trigger('click')
    expect(document.querySelector('.crop')).toBeNull()
    expect(commands.picturesUpload).not.toHaveBeenCalled()
  })

  it('shows a choose error in the section and a busy upload in the crop step', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValueOnce(fail('pictures.too_large'))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    expect(alerts()).toEqual(['The file is too large. Use a picture of at most 10 MiB.'])

    commands.picturesChooseViaPicker.mockResolvedValueOnce(ok(choice()))
    commands.picturesUpload.mockResolvedValueOnce(fail('pictures.busy'))
    await button('Change…').trigger('click')
    await flushPromises()
    await loadPreview(1000, 500)
    await button('Save').trigger('click')
    await flushPromises()
    expect(document.querySelector('.crop')).not.toBeNull()
    expect(alerts().at(-1)).toBe('Another picture is being prepared. Try again in a moment.')
  })

  it('closes the crop step after a failed upload: the pick is used', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValue(ok(choice()))
    commands.picturesUpload.mockResolvedValue(fail('pictures.invalid'))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    await loadPreview(1000, 500)
    await button('Save').trigger('click')
    await flushPromises()
    expect(document.querySelector('.crop')).toBeNull()
    expect(alerts()).toEqual(['GTT cannot read this file as a picture. Choose another file.'])
  })

  it('closes the crop step when the choice expired', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesChooseViaPicker.mockResolvedValue(ok(choice()))
    commands.picturesUpload.mockResolvedValue(fail('pictures.choice_expired'))
    await mountSection()
    await button('Change…').trigger('click')
    await flushPromises()
    await loadPreview(1000, 500)
    await button('Save').trigger('click')
    await flushPromises()
    expect(document.querySelector('.crop')).toBeNull()
    expect(alerts()).toEqual(['The chosen picture is no longer available. Choose it again.'])
  })

  it('removes the picture after a confirmation', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status({ picture_file: '/img/p.png' })))
    commands.picturesRemove.mockResolvedValue(ok(null))
    await mountSection()
    await button('Remove picture').trigger('click')
    expect(commands.picturesRemove).not.toHaveBeenCalled()
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!
    expect(dialog.textContent).toContain('Remove your picture?')
    commands.picturesStatus.mockResolvedValue(ok(status()))
    await button('Remove picture', dialog).trigger('click')
    await flushPromises()
    expect(commands.picturesRemove).toHaveBeenCalledTimes(1)
    expect(hasButton('Remove picture')).toBe(false)
  })

  it('lists the history, marks the current picture and picks another one', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesHistory.mockResolvedValue(
      ok([item('a', true), item('b', false), item('c', false)]),
    )
    commands.picturesPick.mockResolvedValue(ok(null))
    await mountSection()
    await button('Show history').trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('.picture__history img')).toHaveLength(3)
    // The current picture has the tick and the green outline, not a word (ADR 0093).
    const current = button(/^Current picture 1,/)
    expect(current.attributes('aria-pressed')).toBe('true')
    expect(current.find('.picture-thumb__tick').exists()).toBe(true)
    expect(document.querySelectorAll('.picture-thumb__tick')).toHaveLength(1)
    await button(/^Use picture 2,/).trigger('click')
    await flushPromises()
    expect(commands.picturesPick).toHaveBeenCalledWith('b')
    expect(button(/^Current picture 1,/).attributes('disabled')).toBeDefined()
  })

  it('says that the history needs a connection', async () => {
    commands.picturesStatus.mockResolvedValue(ok(status()))
    commands.picturesHistory.mockResolvedValue(fail('cloud.unreachable'))
    await mountSection()
    await button('Show history').trigger('click')
    await flushPromises()
    expect(text()).toContain('The history needs a connection to the server.')
  })
})

describe('PrivateSessionSwitch', () => {
  it('is hidden when not available', async () => {
    await mountSwitch()
    expect(wrapper!.html()).not.toContain('Private session')
  })

  it('shows the state, the explanation and the default visibility', async () => {
    commands.cloudPrivacy.mockResolvedValue(ok(privacy({ private_session_on: true })))
    await mountSwitch()
    expect(box().checked).toBe(true)
    expect(text()).toContain('other users do not see what you play')
    expect(text()).toContain('Your profile is public by default; change it in the web UI.')
  })

  it('toggles to the opposite value', async () => {
    commands.cloudPrivacy.mockResolvedValue(ok(privacy()))
    commands.cloudSetPrivateSession.mockResolvedValue(ok(privacy({ private_session_on: true })))
    await mountSwitch()
    await box().click()
    await flushPromises()
    expect(commands.cloudSetPrivateSession).toHaveBeenCalledWith(true)
    expect(box().checked).toBe(true)
  })

  it('shows the pending note and the end of a timed session', async () => {
    const until = new Date(2030, 5, 1, 18, 45).getTime()
    commands.cloudPrivacy.mockResolvedValue(
      ok(privacy({ private_session_on: true, pending: true, until })),
    )
    await mountSwitch()
    expect(text()).toContain('Waiting to sync')
    expect(text()).toMatch(/Private until .*2030/)
  })

  it('reloads on privacy-changed and shows an error when the toggle fails', async () => {
    commands.cloudPrivacy.mockResolvedValue(ok(privacy()))
    await mountSwitch()
    emit('privacy-changed', privacy({ private_session_on: true }))
    await flushPromises()
    expect(box().checked).toBe(true)
    commands.cloudSetPrivateSession.mockResolvedValue(fail('cloud.unreachable'))
    await box().click()
    await flushPromises()
    expect(alerts()[0]).toContain('GTT cannot reach the server')
    expect(box().checked).toBe(true)
  })
})
