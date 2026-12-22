// Where the window is on a page: a new page starts at its top, and back and forward return to the old position.
// It uses `scrollTop` of the root element, which jsdom has too.
import { nextTick } from 'vue'

/** About 2 s. A page that loads its data is short at first, so its old position can be out of reach for a moment. */
const MAX_FRAMES = 120

const root = (): HTMLElement => document.documentElement

export const scrollPosition = (): number => root().scrollTop

/**
 * Scrolls the page that Vue renders next to `y`. When the page is still too short, it tries again in each frame while
 * the page grows. It stops when the user scrolls, or when `current` says that another navigation came.
 */
export async function scrollPageTo(y: number, current: () => boolean): Promise<void> {
  await nextTick()
  let last: number | undefined
  for (let frame = 0; frame < MAX_FRAMES && current(); frame++) {
    if (last !== undefined && root().scrollTop !== last) return
    root().scrollTop = y
    last = root().scrollTop
    // A screen with a scale gives fractions of a pixel.
    if (Math.abs(last - y) <= 1) return
    await new Promise((resolve) => requestAnimationFrame(resolve))
  }
}
