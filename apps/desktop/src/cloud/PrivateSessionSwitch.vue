<script setup lang="ts">
import { onMounted, onScopeDispose, ref, useId } from 'vue'
import { commands, events, type PrivacyState_Serialize as Privacy } from '../bindings'
import { formatDateTime } from '../format'
import { toIpcError, unwrap } from '../ipc'
import { listenAll } from '../stores/events'
import { describeCloudError } from './errors'

// The **Private session** switch of Settings → Cloud (ADR 0089 § 1, ADR 0090 § Privacy). It shows only while the core
// says `available`, and reloads on `privacy-changed`. The default visibility is the web UI's to change.
const id = useId()
const state = ref<Privacy | null>(null)
const busy = ref(false)
const error = ref<string | null>(null)

async function load(): Promise<void> {
  try {
    state.value = await unwrap(commands.cloudPrivacy())
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The privacy setting could not be read.')
  }
}

async function toggle(event: Event): Promise<void> {
  if (busy.value || !state.value) return
  const input = event.target as HTMLInputElement
  const on = input.checked
  busy.value = true
  error.value = null
  try {
    state.value = await unwrap(commands.cloudSetPrivateSession(on))
  } catch (thrown) {
    error.value = describeCloudError(
      toIpcError(thrown),
      'The private session could not be changed.',
    )
  } finally {
    // The box shows what the core stored.
    if (state.value) input.checked = state.value.private_session_on
    busy.value = false
  }
}

let stop: (() => void) | undefined
let disposed = false
onMounted(async () => {
  const unlisten = await listenAll([
    events.privacyChanged.listen((event) => {
      state.value = event.payload as Privacy
    }),
  ])
  if (disposed) unlisten()
  else stop = unlisten
  await load()
})
onScopeDispose(() => {
  disposed = true
  stop?.()
})
</script>

<template>
  <div v-if="state?.available" class="private">
    <div class="private__row">
      <input
        :id="id"
        type="checkbox"
        role="switch"
        class="switch"
        :checked="state.private_session_on"
        :disabled="busy"
        :aria-describedby="`${id}-help`"
        @change="toggle"
      />
      <label :for="id">Private session</label>
    </div>
    <p :id="`${id}-help`" class="muted">
      While it is on, other users do not see what you play. Your play time still syncs, and only you
      see it.
    </p>
    <p v-if="state.until !== null && state.private_session_on" class="muted">
      Private until {{ formatDateTime(state.until) }}.
    </p>
    <p v-if="state.pending" class="muted">Waiting to sync.</p>
    <p v-if="state.default_visibility" class="muted">
      Your profile is {{ state.default_visibility }} by default; change it in the web UI.
    </p>
    <p v-if="error" class="alert" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.private {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.private p {
  margin: 0;
}
.private__row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
</style>
