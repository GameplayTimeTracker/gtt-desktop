<script setup lang="ts">
import { computed, nextTick, ref, useId, watch } from 'vue'
import { commands, type ExistingSnapshotsChoice } from '../bindings'
import { useModalKeys } from '../components/useModalKeys'
import { formatBytes } from '../format'
import { toIpcError, unwrap } from '../ipc'
import { describeCloudError } from './errors'
import { useCloudStatus } from './useCloudStatus'

// The first-connect modal of cloud backups (ADR 0067). The core says when it waits (`cloud_backups_prompt` of
// `cloud_status`, never while the backfill question waits), so the user answers one question at a time. With
// existing snapshots it asks once whether to upload the newest of each game; without, it only tells and **OK** answers
// `skip`. The answer is stored, so the modal does not come back. Escape does nothing: the answer is kept for good, so
// only a button gives it.
const cloud = useCloudStatus()
const titleId = useId()
const bodyId = useId()
const dialog = ref<HTMLElement | null>(null)

const games = ref(0)
const totalSize = ref(0)
const known = ref(false)
const busy = ref(false)
const error = ref<string | null>(null)

const shown = computed(
  () => cloud.state.status?.cloud_backups_prompt === true && cloud.state.status.save_storage,
)

async function loadExisting(): Promise<void> {
  known.value = false
  error.value = null
  try {
    const existing = await unwrap(commands.cloudExistingSnapshots())
    games.value = existing.games
    totalSize.value = existing.total_size ?? 0
    known.value = true
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The existing backups could not be read.')
  }
}

watch(
  shown,
  async (now) => {
    if (!now) return
    await loadExisting()
    await nextTick()
    dialog.value?.querySelector<HTMLButtonElement>('button')?.focus()
  },
  { immediate: true },
)

async function answer(choice: ExistingSnapshotsChoice): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    await unwrap(commands.cloudAnswerExistingSnapshots(choice))
    await cloud.reload()
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The answer could not be saved.')
  } finally {
    busy.value = false
  }
}

useModalKeys(dialog, () => {})
</script>

<template>
  <div v-if="shown" class="backdrop">
    <section
      ref="dialog"
      class="panel dialog"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="titleId"
      :aria-describedby="bodyId"
    >
      <h2 :id="titleId">Cloud backups are on</h2>
      <div :id="bodyId" class="body">
        <p>
          GTT now uploads the snapshots of your games to the server. You can turn this off in
          Settings → Cloud. Each game also has its own switch on its page.
        </p>
        <p v-if="known && games > 0">
          Upload the newest backup of {{ games }} {{ games === 1 ? 'game' : 'games' }} (about
          {{ formatBytes(totalSize) }})?
        </p>
      </div>
      <p v-if="error" class="alert" role="alert">{{ error }}</p>
      <div class="form-actions">
        <template v-if="known && games > 0">
          <button type="button" class="btn" :disabled="busy" @click="answer('upload')">
            Upload
          </button>
          <button type="button" class="btn btn--quiet" :disabled="busy" @click="answer('skip')">
            Not now
          </button>
        </template>
        <button
          v-else-if="known"
          type="button"
          class="btn"
          :disabled="busy"
          @click="answer('skip')"
        >
          OK
        </button>
        <button v-else-if="error" type="button" class="btn btn--quiet" @click="loadExisting">
          Try again
        </button>
      </div>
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
  max-width: 32rem;
  max-height: 100%;
  overflow-y: auto;
  box-shadow: var(--shadow-raised);
}

.body {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}
.body p {
  margin: 0;
}
</style>
