import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { memoryHistory, type RouterHistory } from './history.ts'
import { createRouter, defineRoutes } from './router.ts'

const page = defineComponent({ render: () => h('p') })
const routes = defineRoutes({
  library: { path: '/', component: page },
  game: { path: '/games/:id', component: page },
})

/** jsdom has no layout: a window whose position ends at `max`, as in a browser. */
let max = 0
let top = 0

beforeEach(() => {
  max = 1000
  top = 0
  Object.defineProperty(document.documentElement, 'scrollTop', {
    configurable: true,
    get: () => top,
    set: (y: number) => {
      top = Math.min(y, max)
    },
  })
})
afterEach(() => {
  Reflect.deleteProperty(document.documentElement, 'scrollTop')
})

async function setup(history: RouterHistory = memoryHistory()) {
  const router = createRouter({ routes, history })
  await router.start()
  return router
}
const frames = (count: number) =>
  Array.from({ length: count }).reduce<Promise<unknown>>(
    (before) => before.then(() => new Promise((resolve) => requestAnimationFrame(resolve))),
    Promise.resolve(),
  )

describe('the scroll position', () => {
  it('starts a new page at its top, also one with the same component', async () => {
    const router = await setup()
    top = 600
    await router.push('game', { id: '1' })
    await vi.waitFor(() => expect(top).toBe(0))
    top = 300
    await router.push('game', { id: '2' })
    await vi.waitFor(() => expect(top).toBe(0))
    top = 200
    await router.replace('library')
    await vi.waitFor(() => expect(top).toBe(0))
  })

  it('stays for a link to the current page', async () => {
    const router = await setup()
    top = 600
    await router.push('library')
    await frames(2)
    expect(top).toBe(600)
  })

  it('returns with back and forward', async () => {
    const router = await setup()
    top = 600
    await router.push('game', { id: '1' })
    await vi.waitFor(() => expect(top).toBe(0))
    top = 250
    router.back()
    await vi.waitFor(() => expect(top).toBe(600))
    router.forward()
    await vi.waitFor(() => expect(top).toBe(250))
  })

  it('waits for a page that is still too short', async () => {
    const router = await setup()
    top = 600
    await router.push('game', { id: '1' })
    max = 100
    router.back()
    await vi.waitFor(() => expect(top).toBe(100))
    max = 1000
    await vi.waitFor(() => expect(top).toBe(600))
  })

  it('stops waiting when the user scrolls, or at the next navigation', async () => {
    const router = await setup()
    top = 600
    await router.push('game', { id: '1' })
    max = 100
    router.back()
    await vi.waitFor(() => expect(top).toBe(100))
    top = 40
    max = 1000
    await frames(3)
    expect(top).toBe(40)

    top = 600
    await router.push('game', { id: '2' })
    max = 100
    router.back()
    await vi.waitFor(() => expect(top).toBe(100))
    await router.push('game', { id: '3' })
    max = 1000
    await frames(3)
    expect(top).toBe(0)
  })

  it('leaves back and forward to a history that restores the position itself', async () => {
    const router = await setup({ ...memoryHistory(), restoresScroll: true })
    top = 600
    await router.push('game', { id: '1' })
    await vi.waitFor(() => expect(top).toBe(0))
    top = 70
    router.back()
    await frames(3)
    expect([router.route.path, top]).toEqual(['/', 70])
  })
})
