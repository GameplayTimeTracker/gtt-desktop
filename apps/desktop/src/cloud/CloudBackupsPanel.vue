<script setup lang="ts">
// The Cloud backups section of the game page (ADR 0067 § Cloud restore in the game page, ADR 0068 § Cloud restore): the game's
// cloud backups toggle (`game_backup_config.cloud_sync`) and the game's snapshots on the server, newest first, in
// pages, each with a Restore icon button; the list shows 5 until the "+" (ADR 0093). The parent shows it only while the account is active and the server stores saves. A game
// needs a save folder (a backup config) for both. A game that the server does not know yet is not linked: the
// section says so and offers Identify…. A server that does not let this device download shows a notice and no Restore.
import { IconButton, ShowMoreButton, useShortList } from '@gtt/ui/components'
import RestoreIcon from '@gtt/ui/icons/restore.svg?component'
import { computed, nextTick, onScopeDispose, ref, useId, watch } from 'vue'
import { commands, events, type CloudSnapshot_Serialize as CloudSnapshot } from '../bindings'
import { describeBackupError } from '../backups/errors'
import { useBackups } from '../backups/useBackups'
import { countWord, triggerWord } from '../backups/words'
import { formatBytes } from '../format'
import { isoText, localDateTimeFormatter } from '../game/localTime'
import { toIpcError, unwrap } from '../ipc'
import { listenAll } from '../stores/events'
import CloudRestoreDialog from './CloudRestoreDialog.vue'
import { describeCloudError } from './errors'
import IdentifyDialog from './IdentifyDialog.vue'
import { useCloudStatus } from './useCloudStatus'

const props = defineProps<{ gameId: string; gameName: string }>()

const titleId = useId()
const toggleId = useId()
const cloud = useCloudStatus()
const backups = useBackups(() => props.gameId)

const config = computed(() => backups.state.config)

type ListState = 'idle' | 'loading' | 'ready' | 'not_mapped' | 'error'
const listState = ref<ListState>('idle')
const snapshots = ref<CloudSnapshot[]>([])
const nextBefore = ref<string | null>(null)
const loadingMore = ref(false)
const listError = ref<string | null>(null)
const denied = ref(false)
let loads = 0

async function load(): Promise<void> {
  const mine = ++loads
  listState.value = 'loading'
  listError.value = null
  loadingMore.value = false
  try {
    const page = await unwrap(commands.cloudSnapshots(props.gameId, null))
    if (mine !== loads) return
    snapshots.value = page.snapshots
    nextBefore.value = page.next_before
    denied.value = false
    listState.value = 'ready'
  } catch (thrown) {
    if (mine !== loads) return
    const error = toIpcError(thrown)
    snapshots.value = []
    nextBefore.value = null
    if (error.code === 'cloud.not_mapped') {
      listState.value = 'not_mapped'
      return
    }
    denied.value = error.code === 'cloud.download_not_allowed'
    listState.value = 'error'
    // The notice of `denied` says it already.
    listError.value = denied.value
      ? null
      : describeCloudError(error, 'The cloud backups could not be listed.')
  }
}

async function loadMore(): Promise<void> {
  const before = nextBefore.value
  if (before === null || loadingMore.value) return
  const mine = ++loads
  loadingMore.value = true
  listError.value = null
  try {
    const page = await unwrap(commands.cloudSnapshots(props.gameId, before))
    if (mine !== loads) return
    snapshots.value = [...snapshots.value, ...page.snapshots]
    nextBefore.value = page.next_before
  } catch (thrown) {
    if (mine !== loads) return
    listError.value = describeCloudError(
      toIpcError(thrown),
      'More cloud backups could not be loaded.',
    )
  } finally {
    if (mine === loads) loadingMore.value = false
  }
}

const ready = computed(() => backups.state.status === 'ready' && config.value !== null)
watch(
  ready,
  (now) => {
    if (now) void load()
    else listState.value = 'idle'
  },
  { immediate: true },
)
watch(
  () => props.gameId,
  () => {
    snapshots.value = []
    nextBefore.value = null
    listState.value = 'idle'
    if (ready.value) void load()
  },
)

let stop: (() => void) | undefined
let disposed = false
void listenAll([
  // A game that waits for the server to identify it gets its mapping from a sync run.
  events.cloudSyncChanged.listen(() => {
    if (listState.value === 'not_mapped') void load()
  }),
]).then((unlisten) => {
  if (disposed) unlisten()
  else stop = unlisten
})
onScopeDispose(() => {
  disposed = true
  stop?.()
})

const rows = computed(() => {
  const format = localDateTimeFormatter()
  return snapshots.value.map((snapshot) => ({
    snapshot,
    time: format(snapshot.created_at),
    iso: isoText(snapshot.created_at),
    trigger: triggerWord(snapshot.trigger),
    files: countWord(snapshot.file_count, 'file'),
    size: formatBytes(snapshot.total_size ?? 0),
  }))
})

const toggleBusy = ref(false)
const toggleError = ref<string | null>(null)

async function setSync(event: Event): Promise<void> {
  if (toggleBusy.value || config.value === null) return
  const input = event.target as HTMLInputElement
  toggleBusy.value = true
  toggleError.value = null
  try {
    const updated = await unwrap(commands.backupsConfigSetCloudSync(props.gameId, input.checked))
    backups.setConfig(updated)
  } catch (thrown) {
    toggleError.value = describeBackupError(
      toIpcError(thrown),
      'The cloud backups switch could not be changed.',
    )
  } finally {
    toggleBusy.value = false
    // The box shows what the core stored.
    input.checked = config.value?.cloud_sync === true
  }
}

const list = ref<HTMLElement | null>(null)
const short = useShortList(rows, list)
const restoring = ref<CloudSnapshot | null>(null)
const identifying = ref(false)
const identifyButton = ref<HTMLButtonElement | null>(null)

function restoreButton(id: string): HTMLElement | null {
  for (const item of list.value?.querySelectorAll('li[data-cloud-snapshot-id]') ?? []) {
    if (item instanceof HTMLElement && item.dataset.cloudSnapshotId === id) {
      return item.querySelector('button[data-action="restore"]')
    }
  }
  return null
}

async function closeRestore(): Promise<void> {
  const id = restoring.value?.id
  restoring.value = null
  await nextTick()
  if (id !== undefined) restoreButton(id)?.focus()
}

function closeIdentify(): void {
  identifying.value = false
  setTimeout(() => identifyButton.value?.focus(), 0)
}

function onDenied(): void {
  denied.value = true
}
</script>

<template>
  <section class="panel" :aria-labelledby="titleId">
    <h2 :id="titleId">Cloud backups</h2>

    <p v-if="backups.state.status === 'loading'" class="muted">Loading…</p>
    <p v-else-if="config === null" class="muted">
      Choose a save folder in Save backups first. Cloud backups upload the snapshots of that folder,
      and a cloud backup restores into it.
    </p>

    <template v-else>
      <div class="toggle__row">
        <input
          :id="toggleId"
          type="checkbox"
          role="switch"
          class="switch"
          :checked="config.cloud_sync"
          :disabled="toggleBusy"
          @change="setSync"
        />
        <label :for="toggleId">Back up this game to the cloud</label>
      </div>
      <p v-if="cloud.state.status?.cloud_backups === 'off'" class="muted">
        Cloud backups are off in Settings → Cloud, so nothing uploads yet.
      </p>
      <p v-if="toggleError" class="alert" role="alert">{{ toggleError }}</p>

      <h3 class="part-title">On the server</h3>
      <p v-if="listState === 'loading' && rows.length === 0" class="muted">
        Loading the cloud backups…
      </p>
      <div v-else-if="listState === 'not_mapped'" class="part">
        <p>
          This game is not linked to a game on the server yet, so it has no cloud backups to show.
        </p>
        <div class="form-actions">
          <button
            ref="identifyButton"
            type="button"
            class="btn btn--quiet"
            @click="identifying = true"
          >
            Identify…
          </button>
        </div>
      </div>
      <template v-else>
        <p v-if="denied" class="notice">
          The server does not let this computer download saves, so restoring is off. Allow it in the
          web app's Devices page.
        </p>
        <p v-if="listState === 'ready' && rows.length === 0" class="notice">
          The server has no backup of this game yet.
        </p>
        <ul v-else-if="rows.length > 0" ref="list" class="rows">
          <li
            v-for="(row, index) in short.visible.value"
            :key="row.snapshot.id"
            class="row snapshot"
            :class="{ 'short-list__faded': index === short.fadedIndex.value }"
            :data-cloud-snapshot-id="row.snapshot.id"
          >
            <div class="row__main">
              <span class="snapshot__head">
                <time :datetime="row.iso ?? undefined"><strong>{{ row.time }}</strong></time>
                <span class="tag">{{ row.trigger }}</span>
              </span>
              <span>{{ row.files }}, {{ row.size }}</span>
              <span v-if="row.snapshot.device_name">
                <span class="muted">Device: </span>{{ row.snapshot.device_name }}
              </span>
            </div>
            <IconButton
              v-if="!denied"
              :label="`Restore the cloud backup from ${row.time}`"
              :icon="RestoreIcon"
              data-action="restore"
              :disabled="backups.busy"
              @click="restoring = row.snapshot"
            />
          </li>
        </ul>
        <ShowMoreButton
          v-if="short.hiddenCount.value > 0"
          :hidden="short.hiddenCount.value"
          @expand="short.expand"
        />
        <div v-if="nextBefore !== null && !short.collapsed.value" class="form-actions">
          <button type="button" class="btn btn--quiet" :disabled="loadingMore" @click="loadMore">
            Load more
          </button>
        </div>
        <p v-if="listError" class="alert" role="alert">
          {{ listError }}
          <button v-if="listState === 'error'" type="button" class="btn btn--quiet" @click="load">
            Try again
          </button>
        </p>
      </template>
    </template>

    <CloudRestoreDialog
      v-if="restoring"
      :key="restoring.id"
      :game-id="gameId"
      :snapshot="restoring"
      :backups="backups"
      @close="closeRestore"
      @denied="onDenied"
    />
    <IdentifyDialog
      v-if="identifying"
      :game-id="gameId"
      :game-name="gameName"
      @close="closeIdentify"
      @changed="load"
    />
  </section>
</template>

<style scoped>
.part-title {
  font-size: 1.125rem;
}
.part {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.toggle__row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.snapshot {
  flex-wrap: wrap;
  align-items: flex-start;
}
.snapshot__head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}
</style>
