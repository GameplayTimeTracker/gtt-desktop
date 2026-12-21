<script setup lang="ts">
import { ref, useId } from 'vue'
import { commands, type CloudStatus_Serialize as CloudStatus } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import { describeCloudError } from './errors'

// The global **Cloud backups** switch of Settings → Cloud (ADR 0067) and the notices of a pause of the uploads
// (ADR 0068). The parent shows it only while the server stores saves and the account is active. On a plain http
// server it says that save files go unencrypted (ADR 0069 § Hardening; the session warning of ADR 0003 is above).
const props = defineProps<{ status: CloudStatus }>()
const emit = defineEmits<{ changed: [] }>()

const id = useId()
const busy = ref(false)
const error = ref<string | null>(null)

async function toggle(event: Event): Promise<void> {
  if (busy.value) return
  const input = event.target as HTMLInputElement
  const on = input.checked
  busy.value = true
  error.value = null
  try {
    await unwrap(commands.cloudSetCloudBackups(on))
    emit('changed')
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'Cloud backups could not be changed.')
    // The box shows what the core stored.
    input.checked = props.status.cloud_backups === 'on'
  } finally {
    busy.value = false
  }
}
</script>

<template>
  <div class="backups">
    <div class="toggle__row">
      <input
        :id="id"
        type="checkbox"
        role="switch"
        class="switch"
        :checked="status.cloud_backups === 'on'"
        :disabled="busy"
        :aria-describedby="`${id}-help`"
        @change="toggle"
      />
      <label :for="id">Cloud backups</label>
    </div>
    <p :id="`${id}-help`" class="muted">
      GTT uploads the snapshots of your games to the server, so you can restore them on another
      computer. Each game has its own switch on its page.
    </p>
    <p v-if="status.plain_http" class="notice">
      This server uses plain http: save files go to it unencrypted.
    </p>
    <p v-if="status.uploads_paused === 'quota_exceeded'" class="notice">
      Cloud storage is full: the quota covers stored files, uploads in progress and snapshot
      entries. Free space in the web app or ask an admin.
    </p>
    <p v-else-if="status.uploads_paused === 'upload_not_allowed'" class="notice">
      This device may not upload saves. Allow it in the web app's Devices page.
    </p>
    <p v-if="error" class="alert" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.backups {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.backups p {
  margin: 0;
}
.toggle__row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
</style>
