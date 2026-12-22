import { flushPromises } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, type EffectScope } from 'vue'
import { commands, ok, resetCore } from '../test/core'
import { observed, see } from '../test/intersection'
import { useSgdbPreviews } from './usePreviews'

vi.mock('../bindings', () => import('../test/core'))

beforeEach(() => {
  resetCore()
  document.body.innerHTML = '<div></div>'
})

const scopes: EffectScope[] = []
afterEach(() => scopes.splice(0).forEach((scope) => scope.stop()))

function start() {
  const scope = effectScope()
  scopes.push(scope)
  const previews = scope.run(useSgdbPreviews)!
  const element = document.body.appendChild(document.createElement('span'))
  return { scope, previews, element }
}
const SPEC = { sgdbId: 5, kind: 'icon' as const }

describe('the previews of one search or dialog', () => {
  it('asks for a picture that the core dropped again when it comes into view', async () => {
    const { previews, element } = start()
    commands.assetsSgdbPreview.mockResolvedValue(ok({ outcome: 'cancelled' }))
    previews.observe(element, SPEC)
    see()
    await flushPromises()
    expect(previews.picture(SPEC)).toBeUndefined()
    see()
    expect(commands.assetsSgdbPreview).toHaveBeenCalledTimes(2)
  })

  it('cancels nothing when nothing was asked for', () => {
    const { scope, previews, element } = start()
    previews.observe(element, SPEC)
    previews.reset()
    scope.stop()
    expect(commands.assetsSgdbPreviewsCancel).not.toHaveBeenCalled()
  })

  it('asks again after a new search for one that did not come, on an element that stays', async () => {
    const { previews, element } = start()
    commands.assetsSgdbPreview.mockRejectedValue(new Error('no bridge'))
    previews.observe(element, SPEC)
    see()
    await flushPromises()
    expect(previews.picture(SPEC)).toEqual({ status: 'failed' })
    previews.reset()
    see()
    expect(commands.assetsSgdbPreview).toHaveBeenCalledTimes(2)
  })

  it('stops with its component: cancels, watches nothing and takes no late answer', async () => {
    const { scope, previews, element } = start()
    let finish!: (value: unknown) => void
    commands.assetsSgdbPreview.mockReturnValue(new Promise((resolve) => (finish = resolve)))
    previews.observe(element, SPEC)
    see()
    const [request] = commands.assetsSgdbPreview.mock.calls[0]!
    expect(request).toBeGreaterThan(1_700_000_000_000)
    scope.stop()
    expect(commands.assetsSgdbPreviewsCancel).toHaveBeenCalledExactlyOnceWith(request)
    expect(observed()).toEqual([])
    finish(ok({ outcome: 'none' }))
    await flushPromises()
    expect(previews.picture(SPEC)).toEqual({ status: 'waiting' })
  })
})
