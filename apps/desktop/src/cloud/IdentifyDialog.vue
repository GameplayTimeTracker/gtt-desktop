<script setup lang="ts">
import GamepadIcon from '@gtt/ui/icons/gamepad.svg?component'
import XIcon from '@gtt/ui/icons/x.svg?component'
import { computed, onMounted, ref, useId } from 'vue'
import {
  commands,
  type MapChoice,
  type SgdbCandidate_Serialize as SgdbCandidate,
  type UserGame_Serialize as UserGame,
} from '../bindings'
import { useModalKeys } from '@gtt/ui/components'
import { toIpcError, unwrap } from '../ipc'
import SgdbPicture from '../sgdb/SgdbPicture.vue'
import { useSgdbPreviews } from '../sgdb/usePreviews'
import { describeCloudError } from './errors'

// The Identify game dialog (ADR 0045, ADR 0020, frontend.md § Cloud section). A modal dialog in the page: it
// changes no local data except through `cloud_game_map`, and it never opens on its own. A wrong or missing
// identification attaches the game to the wrong shared stats and save history, so the warning comes first.
const props = defineProps<{ gameId: string; gameName: string }>()
const emit = defineEmits<{
  close: []
  /** The mapping changed (or the server did it), so the page must read it again. */
  changed: []
}>()

// The icons of the rows that have an SGDB ID (ADR 0100 § 5): one request for the dialog's own lists, and one for
// each search, so that a new search drops only its own pictures. Both are cancelled when the dialog goes away.
const lists = useSgdbPreviews()
const searched = useSgdbPreviews()
const problem = computed(() => lists.problem.value ?? searched.problem.value)

const titleId = useId()
const bodyId = useId()
const ids = { filter: useId(), search: useId() }
const dialog = ref<HTMLElement | null>(null)

const loading = ref(true)
const busy = ref(false)
const error = ref<string | null>(null)
const notice = ref<string | null>(null)
const auto = ref<UserGame | null>(null)
const candidates = ref<UserGame[]>([])
const userGames = ref<UserGame[]>([])
const filter = ref('')
const query = ref(props.gameName)
const results = ref<SgdbCandidate[] | null>(null)
const searchNote = ref<string | null>(null)

const filtered = computed(() => {
  const wanted = filter.value.trim().toLowerCase()
  return wanted === ''
    ? userGames.value
    : userGames.value.filter((g) => g.display_name.toLowerCase().includes(wanted))
})

const describeSgdb = (c: SgdbCandidate): string =>
  c.year === null ? c.name : `${c.name} (${c.year})`
const describeUserGame = (g: UserGame): string =>
  g.sgdb_id === null
    ? `${g.display_name} (not identified)`
    : `${g.display_name} (SteamGridDB ${g.sgdb_id})`

function close(): void {
  if (!busy.value) emit('close')
}
useModalKeys(dialog, close)

async function loadLists(): Promise<void> {
  loading.value = true
  const [found, all] = await Promise.allSettled([
    unwrap(commands.cloudGameCandidates(props.gameId)),
    unwrap(commands.cloudUserGames()),
  ])
  if (all.status === 'fulfilled') userGames.value = all.value
  else error.value = describeCloudError(toIpcError(all.reason), 'Your games could not be loaded.')
  if (found.status === 'fulfilled') {
    const answer = found.value
    if (answer.outcome === 'mapped') {
      auto.value = answer.user_game
      emit('changed')
    } else if (answer.outcome === 'needs_decision') {
      candidates.value = answer.candidates
    } else {
      notice.value = 'The server could not suggest a game for this one. Choose one below.'
    }
  } else {
    error.value = describeCloudError(
      toIpcError(found.reason),
      'The suggestions could not be loaded.',
    )
  }
  loading.value = false
}

async function searchSgdb(): Promise<void> {
  if (busy.value) return
  busy.value = true
  searchNote.value = null
  results.value = null
  searched.reset()
  try {
    results.value = await unwrap(commands.assetsSgdbSearch(query.value))
  } catch (thrown) {
    results.value = null
    const failure = toIpcError(thrown)
    searchNote.value =
      failure.code === 'sgdb.no_key' || failure.code.startsWith('cloud.')
        ? 'SteamGridDB search is off. Save your SteamGridDB API key in Settings to use it, or pick a game above.'
        : `The search failed. ${failure.message}`
  } finally {
    busy.value = false
  }
}

async function pick(choice: MapChoice): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    const outcome = await unwrap(commands.cloudGameMap(props.gameId, choice))
    // Declined: the user kept the game's link to its server game in the native dialog. Nothing changed.
    if (outcome.outcome === 'declined') return
    emit('changed')
    emit('close')
  } catch (thrown) {
    const failure = toIpcError(thrown)
    error.value = describeCloudError(failure, 'The game could not be identified.')
    if (failure.code === 'cloud.user_game_not_found') {
      busy.value = false
      await loadLists()
    }
  } finally {
    busy.value = false
  }
}

onMounted(() => {
  void loadLists()
  dialog.value?.focus()
})
</script>

<template>
  <div class="modal-backdrop">
    <section
      ref="dialog"
      class="modal modal--wide"
      role="dialog"
      aria-modal="true"
      tabindex="-1"
      :aria-labelledby="titleId"
      :aria-describedby="bodyId"
    >
      <header class="modal__header">
        <GamepadIcon class="icon" aria-hidden="true" />
        <h2 :id="titleId">Identify “{{ gameName }}”</h2>
      </header>
      <div :id="bodyId" class="dialog__body">
        <p class="notice">
          A wrong or missing identification attaches this game to the wrong shared stats and save
          history. Check the name and the release year before you pick.
        </p>

        <p v-if="loading" class="muted" role="status">Asking the server…</p>
        <p v-if="auto" class="notice" role="status">
          Identified automatically as <strong>{{ auto.display_name }}</strong>.
        </p>
        <p v-if="notice" class="muted" role="status">{{ notice }}</p>
        <p v-if="error" class="alert" role="alert">{{ error }}</p>
        <p v-if="problem" class="notice" role="status">{{ problem }}</p>

        <template v-if="!auto && !loading">
          <section v-if="candidates.length > 0" aria-label="Suggested by the server">
            <h3>Suggested by the server</h3>
            <ul class="rows">
              <li v-for="g in candidates" :key="g.id" class="row">
                <SgdbPicture
                  v-if="g.sgdb_id !== null"
                  :previews="lists"
                  :sgdb-id="g.sgdb_id"
                  kind="icon"
                  :label="`Icon of ${g.display_name}`"
                />
                <span v-else class="no-picture" aria-hidden="true"></span>
                <span class="row__main">{{ describeUserGame(g) }}</span>
                <button
                  type="button"
                  class="btn btn--quiet"
                  :disabled="busy"
                  :aria-label="`Use ${g.display_name}, suggested by the server`"
                  @click="pick({ kind: 'user_game', user_game_id: g.id })"
                >
                  Use
                </button>
              </li>
            </ul>
          </section>

          <section aria-label="Your games on the server">
            <h3>Your games on the server</h3>
            <div class="field">
              <label class="field__label" :for="ids.filter">Filter your games</label>
              <input :id="ids.filter" v-model="filter" class="input" autocomplete="off" />
            </div>
            <p v-if="filtered.length === 0" class="muted">No game matches.</p>
            <ul v-else class="rows">
              <li v-for="g in filtered" :key="g.id" class="row">
                <SgdbPicture
                  v-if="g.sgdb_id !== null"
                  :previews="lists"
                  :sgdb-id="g.sgdb_id"
                  kind="icon"
                  :label="`Icon of ${g.display_name}`"
                />
                <span v-else class="no-picture" aria-hidden="true"></span>
                <span class="row__main">{{ describeUserGame(g) }}</span>
                <button
                  type="button"
                  class="btn btn--quiet"
                  :disabled="busy"
                  :aria-label="`Use ${g.display_name}`"
                  @click="pick({ kind: 'user_game', user_game_id: g.id })"
                >
                  Use
                </button>
              </li>
            </ul>
          </section>

          <section aria-label="SteamGridDB">
            <h3>SteamGridDB</h3>
            <form class="search" @submit.prevent="searchSgdb">
              <div class="field">
                <label class="field__label" :for="ids.search">Search SteamGridDB</label>
                <input
                  :id="ids.search"
                  v-model="query"
                  class="input"
                  autocomplete="off"
                  maxlength="100"
                />
              </div>
              <button type="submit" class="btn" :disabled="busy">Search</button>
            </form>
            <p v-if="searchNote" class="muted" role="status">{{ searchNote }}</p>
            <p v-else-if="results !== null && results.length === 0" class="muted" role="status">
              SteamGridDB found no game with this name.
            </p>
            <ul v-else-if="results !== null" class="rows">
              <li v-for="r in results" :key="r.id" class="row">
                <SgdbPicture
                  :previews="searched"
                  :sgdb-id="r.id"
                  kind="icon"
                  :label="`Icon of ${describeSgdb(r)}`"
                />
                <span class="row__main">
                  <span>{{ describeSgdb(r) }}</span>
                  <span v-if="r.verified"><span class="tag">Verified</span></span>
                </span>
                <button
                  type="button"
                  class="btn btn--quiet"
                  :disabled="busy"
                  :aria-label="`Use ${describeSgdb(r)}`"
                  @click="pick({ kind: 'sgdb', sgdb_id: r.id })"
                >
                  Use
                </button>
              </li>
            </ul>
          </section>
        </template>
      </div>

      <div class="form-actions">
        <button
          v-if="!auto"
          type="button"
          class="btn"
          :disabled="busy || loading"
          @click="pick({ kind: 'unidentified' })"
        >
          Keep as unidentified
        </button>
        <button type="button" class="btn btn--quiet" :disabled="busy" @click="close">
          <XIcon class="icon" />
          {{ auto ? 'Close' : 'Cancel' }}
        </button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.dialog__body {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}
.dialog__body p,
.dialog__body h3 {
  margin: 0;
}
.dialog__body section {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.search {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  gap: 0.75rem;
}
.search .field {
  flex: 1;
  min-width: 12rem;
}
/* A row without an SGDB ID has no picture, and its name still lines up with the others. */
.no-picture {
  flex: none;
  width: 3rem;
}
</style>
