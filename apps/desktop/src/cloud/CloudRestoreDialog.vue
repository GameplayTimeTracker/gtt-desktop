<script setup lang="ts">
// The dialog of a cloud restore (ADR 0068 § Cloud restore). Like the local restore dialog it decides nothing:
// **Restore…** calls `cloud_restore`, which downloads the snapshot into a local "From the cloud" snapshot and then runs
// the normal restore, and Rust asks in its own native dialog before any file is written. The dialog lets the user
// choose a normal or an exact restore, shows the download and the restore, and says what happened. No preview of an
// exact restore exists before the download, so the native dialog lists the files that it would delete.
import XIcon from '@gtt/ui/icons/x.svg?component'
import { computed, nextTick, onMounted, ref, useId, watch } from 'vue'
import { commands, type CloudSnapshot_Serialize as CloudSnapshot } from '../bindings'
import BackupProgress from '../backups/BackupProgress.vue'
import { describeRestoreError, isStale, type RestoreFailure } from '../backups/errors'
import type { BackupsModel } from '../backups/useBackups'
import { countWord, triggerWord } from '../backups/words'
import { useModalKeys } from '../components/useModalKeys'
import { formatBytes } from '../format'
import { isoText, localDateTimeFormatter } from '../game/localTime'
import { toIpcError, unwrap } from '../ipc'
import type { RestoreSummary } from '../models'
import { describeCloudError } from './errors'

const props = defineProps<{ gameId: string; snapshot: CloudSnapshot; backups: BackupsModel }>()
const emit = defineEmits<{
  close: []
  /** The server refused the download (`cloud.download_not_allowed`): the page hides Restore. */
  denied: []
}>()

const titleId = useId()
const introId = useId()
const radioId = useId()
const dialog = ref<HTMLElement | null>(null)
const closeButton = ref<HTMLButtonElement | null>(null)

const format = localDateTimeFormatter()
const time = computed(() => format(props.snapshot.created_at))

/** `choose` (the form), `running` (the command is in flight), `done` (a summary) or `stopped` (failed half way). */
const phase = ref<'choose' | 'running' | 'done' | 'stopped'>('choose')
const exact = ref(false)
const summary = ref<RestoreSummary | null>(null)
const summaryExact = ref(false)
const failure = ref<RestoreFailure | null>(null)
const declined = ref(false)

const canRestore = computed(() => phase.value === 'choose' && !props.backups.busy)

/** The text of a failure: a cloud code in cloud words, the rest as the local restore says it. */
function describe(error: ReturnType<typeof toIpcError>): RestoreFailure {
  if (error.code === 'cloud.bad_response') {
    return {
      message:
        'The server sent a snapshot that GTT cannot use, or that fails its checks. Nothing was written.',
      halfWay: false,
      preRestoreSnapshotId: null,
    }
  }
  if (error.code.startsWith('cloud.')) {
    return {
      message: describeCloudError(error, 'The cloud backup could not be restored.'),
      halfWay: false,
      preRestoreSnapshotId: null,
    }
  }
  return describeRestoreError(error)
}

async function restore(): Promise<void> {
  if (!canRestore.value) return
  const wasExact = exact.value
  phase.value = 'running'
  failure.value = null
  declined.value = false
  try {
    const result = await props.backups.track(() =>
      unwrap(commands.cloudRestore(props.gameId, props.snapshot.id, wasExact)),
    )
    if (result.restore.outcome === 'declined') {
      // The user said no in the native dialog. Nothing was written, but the downloaded snapshot stays.
      declined.value = true
      phase.value = 'choose'
      await props.backups.reload()
      return
    }
    summary.value = result.restore.summary
    summaryExact.value = wasExact
    phase.value = 'done'
    await props.backups.reload()
  } catch (thrown) {
    const error = toIpcError(thrown)
    failure.value = describe(error)
    phase.value = failure.value.halfWay ? 'stopped' : 'choose'
    if (error.code === 'cloud.download_not_allowed') emit('denied')
    if (isStale(error) || failure.value.halfWay) await props.backups.reload()
  } finally {
    props.backups.progress.end('cloud_download')
    props.backups.progress.end('restore')
    props.backups.progress.end('snapshot')
  }
}

function close(): void {
  if (phase.value !== 'running') emit('close')
}
useModalKeys(dialog, close)

/** The main control of the step has the focus: the radio of the form, or Close when the dialog only reports. */
async function focusMain(): Promise<void> {
  await nextTick()
  if (phase.value === 'done' || phase.value === 'stopped') closeButton.value?.focus()
  else dialog.value?.querySelector<HTMLInputElement>('input[type="radio"]:checked')?.focus()
}
onMounted(focusMain)
watch(phase, (_now, before) => {
  if (before === 'running') void focusMain()
})

const afterwards = computed(() => {
  const id = summary.value?.pre_restore_snapshot_id ?? null
  const found = id === null ? undefined : props.backups.state.snapshots.find((s) => s.id === id)
  return { id, time: found === undefined ? null : format(found.created_at) }
})
const failedBefore = computed(() => {
  const id = failure.value?.preRestoreSnapshotId ?? null
  const found = id === null ? undefined : props.backups.state.snapshots.find((s) => s.id === id)
  return { id, time: found === undefined ? null : format(found.created_at) }
})
</script>

<template>
  <div class="backdrop">
    <section
      ref="dialog"
      class="panel dialog"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="titleId"
      :aria-describedby="introId"
    >
      <h2 :id="titleId">Restore a cloud backup</h2>
      <p :id="introId">
        Backup from
        <time :datetime="isoText(snapshot.created_at) ?? undefined">{{ time }}</time> ({{
          triggerWord(snapshot.trigger)
        }}, {{ countWord(snapshot.file_count, 'file') }}, {{ formatBytes(snapshot.total_size ?? 0)
        }}<template v-if="snapshot.device_name">, from {{ snapshot.device_name }}</template>).
      </p>

      <template v-if="phase === 'choose' || phase === 'running'">
        <fieldset class="modes" :disabled="phase === 'running'">
          <legend class="field__label">How to restore</legend>
          <ul class="rows">
            <li class="row">
              <input
                :id="`${radioId}-normal`"
                v-model="exact"
                type="radio"
                :name="radioId"
                :value="false"
                :aria-describedby="`${radioId}-normal-help`"
              />
              <div class="row__main">
                <label class="modes__name" :for="`${radioId}-normal`">Restore the files</label>
                <p :id="`${radioId}-normal-help`" class="muted">
                  Writes the files of this backup into the save folder. Files that are not in the
                  backup stay.
                </p>
              </div>
            </li>
            <li class="row">
              <input
                :id="`${radioId}-exact`"
                v-model="exact"
                type="radio"
                :name="radioId"
                :value="true"
                :aria-describedby="`${radioId}-exact-help`"
              />
              <div class="row__main">
                <label class="modes__name" :for="`${radioId}-exact`">Restore exactly</label>
                <p :id="`${radioId}-exact-help`" class="muted">
                  Also deletes the files in the save folder that are not in the backup. Only files
                  that your include and exclude patterns cover are deleted. A link or a folder is
                  never deleted. The system dialog lists them before anything is deleted.
                </p>
              </div>
            </li>
          </ul>
        </fieldset>

        <p class="muted">
          GTT downloads the backup first and keeps it in your local list as From the cloud. A system
          dialog then asks you to confirm. After that GTT saves the files that are in the save
          folder now, as a Before restore snapshot, so that you can undo the restore. The game must
          not be running.
        </p>

        <template v-if="phase === 'running'">
          <BackupProgress
            v-if="backups.progress.running.cloud_download !== undefined"
            label="Downloading from the cloud"
            :progress="backups.progress.running.cloud_download"
          />
          <BackupProgress
            v-else-if="backups.progress.running.restore !== undefined"
            label="Restoring"
            :progress="backups.progress.running.restore"
          />
          <BackupProgress
            v-else-if="backups.progress.running.snapshot !== undefined"
            label="Saving the files that are there now"
            :progress="backups.progress.running.snapshot"
          />
          <p v-else role="status">
            Downloading, then waiting for you to confirm in the system dialog…
          </p>
        </template>
        <p v-if="declined && phase === 'choose'" class="notice" role="status">
          Nothing was restored. The downloaded backup stays in your list of snapshots as From the
          cloud.
        </p>
        <p v-if="failure && phase === 'choose'" class="alert" role="alert">{{ failure.message }}</p>

        <div class="form-actions">
          <button type="button" class="btn" :disabled="!canRestore" @click="restore">
            Restore…
          </button>
          <button
            type="button"
            class="btn btn--quiet"
            :disabled="phase === 'running'"
            @click="close"
          >
            <XIcon class="icon" />
            Cancel
          </button>
        </div>
      </template>

      <template v-else-if="phase === 'done' && summary">
        <div role="status" class="notice">
          <p>
            Restored: {{ countWord(summary.files_written, 'file') }} written<template
              v-if="summaryExact || summary.files_deleted > 0"
              >, {{ countWord(summary.files_deleted, 'file') }} deleted</template
            >.
          </p>
        </div>
        <p v-if="afterwards.id !== null">
          The files as they were before are in the snapshot Before restore<template
            v-if="afterwards.time"
          >
            from {{ afterwards.time }}</template
          >. You can restore that snapshot to undo this restore.
        </p>
        <p v-else class="muted">The save folder had no files, so no snapshot was made first.</p>
        <template v-if="summary.links_left.length > 0">
          <p>
            {{ countWord(summary.links_left.length, 'link') }} in the save folder
            {{ summary.links_left.length === 1 ? 'was' : 'were' }} left as
            {{ summary.links_left.length === 1 ? 'it is' : 'they are' }}.
          </p>
        </template>
        <template v-if="summary.not_deleted.length > 0">
          <p>
            {{ countWord(summary.not_deleted.length, 'file') }} that an exact restore would delete
            {{ summary.not_deleted.length === 1 ? 'was' : 'were' }} kept, because the snapshot made
            before the restore could not hold
            {{ summary.not_deleted.length === 1 ? 'it' : 'them' }}.
          </p>
        </template>
        <div class="form-actions">
          <button ref="closeButton" type="button" class="btn" @click="close">
            <XIcon class="icon" />
            Close
          </button>
        </div>
      </template>

      <template v-else-if="phase === 'stopped' && failure">
        <p class="alert" role="alert">
          {{ failure.message }} The restore stopped half way, and the files that it had written
          stay.
        </p>
        <p v-if="failedBefore.id !== null">
          The snapshot Before restore<template v-if="failedBefore.time">
            from {{ failedBefore.time }}</template
          >
          holds the files as they were. Restore it to go back.
        </p>
        <p v-else>
          The save folder had no files before the restore, so no snapshot was made first.
        </p>
        <div class="form-actions">
          <button ref="closeButton" type="button" class="btn" @click="close">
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
  max-width: 40rem;
  max-height: 100%;
  overflow-y: auto;
  box-shadow: var(--shadow-raised);
}

.modes {
  min-width: 0;
  margin: 0;
  padding: 0;
  border: 0;
}

.modes legend {
  margin-bottom: 0.5rem;
  padding: 0;
}

.modes__name {
  font-weight: 600;
}
</style>
