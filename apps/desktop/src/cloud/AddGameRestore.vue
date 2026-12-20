<script setup lang="ts">
import XIcon from '@gtt/ui/icons/x.svg?component'
import { nextTick, onMounted, ref, useId } from 'vue'
import { commands, type UserGame_Serialize as UserGame } from '../bindings'
import { useModalKeys } from '../components/useModalKeys'
import { isoText, localDateTimeFormatter } from '../game/localTime'
import { toIpcError, unwrap } from '../ipc'
import { describeCloudError } from './errors'

// The add-game step "Restore saves from an existing game?" (ADR 0067 § The add-game step). It lists the user's games
// on the server that have snapshots, with the date of the newest. Picking one links the new game to it
// (`cloud_game_map` with `user_game`); the game page then offers the newest snapshot once the game has a save folder.
// **Skip** does nothing. The dialog never restores a file itself.
const props = defineProps<{ gameId: string; gameName: string; games: UserGame[] }>()
const emit = defineEmits<{ close: [] }>()

const titleId = useId()
const dialog = ref<HTMLElement | null>(null)
const busy = ref(false)
const error = ref<string | null>(null)
const linked = ref<UserGame | null>(null)
const closeButton = ref<HTMLButtonElement | null>(null)

const format = localDateTimeFormatter()
function newest(game: UserGame): { text: string; iso: string | null } | null {
  const at = game.latest_snapshot_at === null ? NaN : Date.parse(game.latest_snapshot_at)
  return Number.isNaN(at) ? null : { text: format(at), iso: isoText(at) }
}

async function pick(game: UserGame): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    const outcome = await unwrap(
      commands.cloudGameMap(props.gameId, { kind: 'user_game', user_game_id: game.id }),
    )
    // Declined: the game was linked meanwhile, and the user kept that link in the native dialog.
    if (outcome.outcome === 'declined') return
    linked.value = game
    await nextTick()
    closeButton.value?.focus()
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The game could not be linked.')
  } finally {
    busy.value = false
  }
}

function close(): void {
  if (!busy.value) emit('close')
}
useModalKeys(dialog, close)
onMounted(() => dialog.value?.querySelector<HTMLButtonElement>('button')?.focus())
</script>

<template>
  <div class="backdrop">
    <section
      ref="dialog"
      class="panel dialog"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="titleId"
    >
      <template v-if="linked === null">
        <h2 :id="titleId">Restore saves from an existing game?</h2>
        <p>
          “{{ gameName }}” was added. If it is a game that you already have on the server, link it,
          and its cloud backups can restore the saves.
        </p>
        <ul class="rows">
          <li v-for="game in games" :key="game.id" class="row">
            <div class="row__main">
              <strong>{{ game.display_name }}</strong>
              <span class="muted"
                >{{ game.snapshot_count }} {{ game.snapshot_count === 1 ? 'backup' : 'backups'
                }}<template v-if="newest(game)"
                  >, newest
                  <time :datetime="newest(game)?.iso ?? undefined">{{
                    newest(game)?.text
                  }}</time></template
                ></span
              >
            </div>
            <button type="button" class="btn" :disabled="busy" @click="pick(game)">
              Use this game<span class="visually-hidden">: {{ game.display_name }}</span>
            </button>
          </li>
        </ul>
        <p v-if="error" class="alert" role="alert">{{ error }}</p>
        <div class="form-actions">
          <button type="button" class="btn btn--quiet" :disabled="busy" @click="close">
            <XIcon class="icon" />
            Skip
          </button>
        </div>
      </template>
      <template v-else>
        <h2 :id="titleId">Game linked</h2>
        <p role="status">
          “{{ gameName }}” is linked to “{{ linked.display_name }}”. Open the game and choose its
          save folder in Save backups: its Cloud backups then offer the newest backup to restore.
        </p>
        <div class="form-actions">
          <RouterLink class="btn" to="game" :params="{ id: gameId }"> Open the game </RouterLink>
          <button ref="closeButton" type="button" class="btn btn--quiet" @click="close">
            <XIcon class="icon" />
            Close
          </button>
        </div>
      </template>
    </section>
  </div>
</template>

<style scoped>
/* A scrim made of the page's own background token, so every theme gets one that fits. */
.backdrop {
  position: fixed;
  inset: 0;
  z-index: 100;
  display: grid;
  place-items: center;
  padding: 1rem;
  background: color-mix(in srgb, var(--color-background) 70%, transparent);
}

.dialog {
  width: 100%;
  max-width: 36rem;
  max-height: 100%;
  overflow-y: auto;
  box-shadow: var(--shadow-raised);
}
</style>
