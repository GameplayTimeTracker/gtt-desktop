// Puts the chart palette in use on the page (desktop.md § Chart palettes, ADR 0099), as `theme.ts` does for the theme.
// Every chart reads the custom properties from the root, so it has its colors on every page.
import { applyChartPalette, DEFAULT_PALETTE } from '@gtt/ui/chart'
import { commands, events } from './bindings'
import { toIpcError, unwrap } from './ipc'
import { listenAll } from './stores/events'

/**
 * Writes the default palette at once, then the palette in use when the core answers. Loads it again on
 * `palettes-changed` and `core-resync`. Returns a function that stops all of it. Call it after `startTheme`.
 *
 * If `palettes_active` fails, the page keeps the colors that it has. The error goes to the console.
 */
export function startPalette(): () => void {
  let stopApplying = applyChartPalette(DEFAULT_PALETTE.colors)
  let stopped = false
  let loads = 0
  let stopListening: (() => void) | undefined

  async function reload(): Promise<void> {
    const mine = ++loads
    try {
      const active = await unwrap(commands.palettesActive())
      if (stopped || mine !== loads) return
      stopApplying = applyChartPalette(active.palette.colors)
    } catch (thrown) {
      if (stopped || mine !== loads) return
      console.error('Cannot load the chart palette', toIpcError(thrown))
    }
  }

  // Listen first, then load, so that a change during the first load is not missed.
  void (async () => {
    const unlisten = await listenAll([
      events.palettesChanged.listen(() => void reload()),
      events.coreResync.listen(() => void reload()),
    ])
    if (stopped) {
      unlisten()
      return
    }
    stopListening = unlisten
    await reload()
  })()

  return () => {
    stopped = true
    stopApplying()
    stopListening?.()
  }
}
