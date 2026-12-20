// The add-game flow. The core opens the native file picker itself and creates the game, so the webview never
// sends a file path (`games_add_via_picker`): a script in the page cannot make the core read a path it picked.
import { reactive } from 'vue'
import { commands, type UserGame_Serialize as UserGame } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import { useGames } from '../stores'
import { addGameMessage } from './errors'

export function useAddGame() {
  const games = useGames()
  const state = reactive({
    /** True while the picker is open and the game is being created. */
    busy: false,
    /** Text for the user when the last attempt failed. */
    error: null as string | null,
    /** The game that the last attempt added. */
    added: null as { id: string; name: string } | null,
    /**
     * The step "Restore saves from an existing game?" (ADR 0067 § The add-game step): the user's games on the server
     * that have snapshots. `null` when there is nothing to offer.
     */
    offer: null as { gameId: string; gameName: string; games: UserGame[] } | null,
  })

  /**
   * Asks the core for the games to offer. The core answers an empty list unless the account is active, the server has
   * save storage and cloud backups are on. A failure (offline) offers nothing: the step is only a shortcut.
   */
  async function offerRestore(gameId: string, gameName: string): Promise<void> {
    try {
      const list = await unwrap(commands.cloudRestorableUserGames())
      if (list.length > 0 && state.added?.id === gameId) {
        state.offer = { gameId, gameName, games: list }
      }
    } catch {
      // Nothing to offer.
    }
  }

  async function pick(): Promise<void> {
    if (state.busy) return
    state.busy = true
    state.error = null
    state.added = null
    state.offer = null
    try {
      const game = await unwrap(commands.gamesAddViaPicker())
      if (game === null) return // The user closed the picker.
      state.added = { id: game.id, name: game.name }
      void games.reload() // The `games-changed` event does the same, but this does not depend on it.
      void offerRestore(game.id, game.name)
    } catch (thrown) {
      state.error = addGameMessage(toIpcError(thrown), (id) => games.byId(id)?.name)
    } finally {
      state.busy = false
    }
  }

  function closeOffer(): void {
    state.offer = null
  }

  return { state, pick, closeOffer }
}
