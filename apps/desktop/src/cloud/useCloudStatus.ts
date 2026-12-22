// The cloud account for the UI: `cloud_status`, read again on every `cloud-sync-changed`. Call it from a
// component's `setup`: it stops listening when the component goes away.
import { onScopeDispose, reactive } from 'vue'
import { commands, events, type CloudStatus_Serialize as CloudStatus } from '../bindings'
import { toIpcError, unwrap, type IpcError } from '../ipc'
import { listenAll } from '../stores/events'

export function useCloudStatus() {
  const state = reactive({
    /** `null` when there is no account (or before the first answer). */
    status: null as CloudStatus | null,
    loaded: false,
    error: null as IpcError | null,
    /** While `check` runs. */
    checking: false,
  })
  let reloads = 0
  let disposed = false
  let stopListening: (() => void) | undefined

  async function reload(): Promise<void> {
    const mine = ++reloads
    try {
      const status = await unwrap(commands.cloudStatus())
      if (mine !== reloads || disposed) return
      state.status = status
      state.error = null
      state.loaded = true
    } catch (thrown) {
      if (mine === reloads && !disposed) state.error = toIpcError(thrown)
    }
  }

  /**
   * `cloud_check_connection`: the core asks the server when its newest check is old, and answers with the status. A
   * reload that started after the call is newer than its answer, so the answer is dropped then. A failure changes
   * nothing: the status that is shown stays.
   */
  async function check(): Promise<void> {
    const mine = reloads
    state.checking = true
    try {
      const status = await unwrap(commands.cloudCheckConnection())
      if (mine !== reloads || disposed) return
      // An older reload that is still on its way must not put the answer before the check back.
      reloads += 1
      state.status = status
      state.error = null
      state.loaded = true
    } catch {
      // Nothing to tell: a server that does not answer is no error, and `reachable` says it.
    } finally {
      state.checking = false
    }
  }

  void (async () => {
    const unlisten = await listenAll([
      events.cloudSyncChanged.listen(() => void reload()),
      events.coreResync.listen(() => void reload()),
    ])
    if (disposed) unlisten()
    else stopListening = unlisten
    await reload()
  })()
  onScopeDispose(() => {
    disposed = true
    stopListening?.()
  })

  return { state, reload, check }
}
