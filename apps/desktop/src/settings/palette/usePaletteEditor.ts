// The state of the palette editor: the draft colors and the debounced save (desktop.md § Chart palettes), as the theme
// editor does it.
//
// - Every change schedules a save of all ten colors with `palettes_update`. The core checks them and returns the
//   stored palette, which replaces the draft unless the user has changed it since.
// - Saves never overlap: one runs at a time, and it loops until the core has the newest draft.
// - Closing the editor (or leaving the page) saves what is still waiting.
import { onBeforeUnmount, reactive, shallowRef } from 'vue'
import { commands, type ChartPalette } from '../../bindings'
import { toIpcError, unwrap, type IpcError } from '../../ipc'

/** Quiet time after the last change before the draft is saved. */
export const SAVE_DELAY_MS = 300

/** The core stores upper case, so the case is no difference. */
const same = (a: readonly string[], b: readonly string[]): boolean =>
  a.join().toUpperCase() === b.join().toUpperCase()

export function usePaletteEditor(palette: Pick<ChartPalette, 'id' | 'colors'>) {
  const opening = [...palette.colors]
  const draft = shallowRef<string[]>([...opening])
  const state = reactive({
    /** True from a change until the core has stored it. */
    unsaved: false,
    saving: false,
    error: null as IpcError | null,
  })

  let version = 0
  let savedVersion = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  let running: Promise<void> | undefined

  function clearTimer(): void {
    if (timer !== undefined) clearTimeout(timer)
    timer = undefined
  }

  async function run(): Promise<void> {
    state.saving = true
    try {
      while (savedVersion < version) {
        const sent = version
        try {
          const stored = await unwrap(commands.palettesUpdate(palette.id, { colors: draft.value }))
          savedVersion = sent
          state.error = null
          if (version === sent && !same(stored.colors, draft.value)) draft.value = stored.colors
        } catch (thrown) {
          // The draft stays as it is, unsaved. The next change, or Done, tries again.
          state.error = toIpcError(thrown)
          return
        }
      }
    } finally {
      state.saving = false
      state.unsaved = savedVersion < version
    }
  }

  /** Saves the draft now, if it is not saved. Never rejects: a failure is in `state.error`. */
  function flush(): Promise<void> {
    clearTimer()
    if (savedVersion >= version && running === undefined) return Promise.resolve()
    running ??= run().finally(() => {
      running = undefined
    })
    return running
  }

  function change(colors: string[]): void {
    version += 1
    state.unsaved = true
    draft.value = colors
  }

  function edit(colors: string[]): void {
    change(colors)
    clearTimer()
    timer = setTimeout(() => void flush(), SAVE_DELAY_MS)
  }

  /** Puts the colors back as they were when the editor opened, and saves them at once. */
  async function revert(): Promise<void> {
    change([...opening])
    await flush()
  }

  /** Saves what is waiting. True when the core has the newest draft. */
  async function finish(): Promise<boolean> {
    await flush()
    return state.error === null && savedVersion >= version
  }

  onBeforeUnmount(() => void flush())

  return { draft, state, edit, revert, finish, flush }
}
