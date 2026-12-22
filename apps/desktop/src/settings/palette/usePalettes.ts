// The chart palettes and the one in use, for the Settings section and the stats page (desktop.md § Chart palettes).
// The core is the only source of truth: every action goes through a command and then loads the list again. The page's
// colors are written by `palette.ts`, not here.
import { DEFAULT_PALETTE } from '@gtt/ui/chart'
import { onScopeDispose, shallowReactive } from 'vue'
import {
  commands,
  events,
  type ActivePalette_Serialize as ActivePalette,
  type ChartPalette,
} from '../../bindings'
import { toIpcError, unwrap, type IpcError } from '../../ipc'
import { listenAll } from '../../stores/events'

/** Call it from a component's `setup`: it loads at once, and stops listening when the component goes away. */
export function usePalettes() {
  // Shallow: the lists are replaced as a whole.
  const state = shallowReactive({
    /** The built-in palettes first, then the user's own by name (`palettes_list`). */
    palettes: [] as ChartPalette[],
    active: null as ActivePalette | null,
    loaded: false,
    error: null as IpcError | null,
  })

  let loads = 0
  let disposed = false
  let stopListening: (() => void) | undefined

  async function reload(): Promise<void> {
    const mine = ++loads
    try {
      const [palettes, active] = await Promise.all([
        unwrap(commands.palettesList()),
        unwrap(commands.palettesActive()),
      ])
      if (mine !== loads || disposed) return
      state.palettes = palettes
      state.active = active
      state.loaded = true
      state.error = null
    } catch (thrown) {
      if (mine === loads && !disposed) state.error = toIpcError(thrown)
    }
  }

  /** The id of the palette that the charts use. */
  const activeId = (): string => state.active?.palette.id ?? DEFAULT_PALETTE.id

  /** Uses a palette. The default one is stored as "no choice". Throws an `IpcError` when refused. */
  async function select(id: string): Promise<void> {
    await unwrap(commands.palettesSetActive(id === DEFAULT_PALETTE.id ? null : id))
    await reload()
  }

  /** Throws an `IpcError` when refused. */
  async function duplicate(id: string): Promise<ChartPalette> {
    const copy = await unwrap(commands.palettesDuplicate(id, null))
    await reload()
    return copy
  }

  /** Throws an `IpcError` when refused, for example `palette.conflict`. */
  async function rename(id: string, name: string): Promise<void> {
    await unwrap(commands.palettesUpdate(id, { name }))
    await reload()
  }

  /** Throws an `IpcError` when refused. Deleting the palette in use goes back to the default one in the core. */
  async function remove(id: string): Promise<void> {
    await unwrap(commands.palettesDelete(id))
    await reload()
  }

  async function start(): Promise<void> {
    const unlisten = await listenAll([
      events.palettesChanged.listen(() => void reload()),
      events.coreResync.listen(() => void reload()),
    ])
    if (disposed) {
      unlisten()
      return
    }
    stopListening = unlisten
    await reload()
  }

  onScopeDispose(() => {
    disposed = true
    stopListening?.()
  })
  void start()

  return { state, reload, activeId, select, duplicate, rename, remove }
}

export type PalettesApi = ReturnType<typeof usePalettes>
