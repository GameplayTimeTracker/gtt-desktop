<script setup lang="ts">
import { ConfirmDialog } from '@gtt/ui/components'
import { computed, ref, useId } from 'vue'
import { commands, type CloudStatus_Serialize as CloudStatus } from '../bindings'
import { formatRelative } from '../format'
import { toIpcError, unwrap } from '../ipc'
import { useCoarseNow } from '../stores/now'
import ConnectForm from './ConnectForm.vue'
import ConnectionMark from './ConnectionMark.vue'
import { describeCloudError, describeSyncCode } from './errors'

// The connected account (frontend.md § Cloud section). The page never sees a token. Disconnect keeps every change,
// so it asks in the page; Forget server drops the waiting changes, so Rust asks in a native dialog (ADR 0044).
const props = defineProps<{
  status: CloudStatus
  /** While the page's own check of the server runs. */
  checking: boolean
}>()
const emit = defineEmits<{ changed: [] }>()

const now = useCoarseNow()
const ids = { sync: useId() }
const busy = ref(false)
const error = ref<string | null>(null)
const notice = ref<string | null>(null)
const confirmingDisconnect = ref(false)
const changingUrl = ref(false)

const statusText = computed(
  () =>
    ({
      active: 'Connected',
      needs_reauth: 'Needs re-pairing',
      disconnected: 'Disconnected',
    })[props.status.status],
)
const waiting = computed(() => {
  const n = props.status.pending_changes
  return `${n} ${n === 1 ? 'change' : 'changes'} waiting`
})
const canSync = computed(() => props.status.status === 'active')
const canForget = computed(() => props.status.status !== 'active')

async function run(action: () => Promise<void>, failure: string): Promise<boolean> {
  if (busy.value) return false
  busy.value = true
  error.value = null
  notice.value = null
  try {
    await action()
    return true
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), failure)
    return false
  } finally {
    busy.value = false
  }
}

async function syncNow(): Promise<void> {
  await run(() => unwrap(commands.cloudSyncNow()).then(() => emit('changed')), 'The sync failed.')
}

async function setSessionSync(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const on = input.checked
  const done = await run(
    () => unwrap(commands.cloudSetSessionSync(on)).then(() => emit('changed')),
    'Session sync could not be changed.',
  )
  // The box shows what the core stored.
  if (!done) input.checked = props.status.session_sync === 'on'
}

async function uploadHistory(): Promise<void> {
  await run(async () => {
    const count = await unwrap(commands.cloudUploadHistory())
    notice.value = `${count} ${count === 1 ? 'session' : 'sessions'} queued for upload.`
    emit('changed')
  }, 'The history could not be queued.')
}

function urlChanged(): void {
  changingUrl.value = false
  error.value = null
  notice.value = 'The server address was changed.'
  emit('changed')
}

async function disconnect(): Promise<void> {
  const done = await run(
    () => unwrap(commands.cloudDisconnect()).then(() => emit('changed')),
    'Disconnecting failed.',
  )
  if (done) confirmingDisconnect.value = false
}

async function forget(): Promise<void> {
  confirmingDisconnect.value = false
  await run(async () => {
    const outcome = await unwrap(commands.cloudForget())
    if (outcome === 'declined') notice.value = 'Nothing was changed.'
    else emit('changed')
  }, 'Forgetting the server failed.')
}
</script>

<template>
  <div class="account">
    <dl class="facts">
      <div>
        <dt>Server</dt>
        <dd>{{ status.server_url }}</dd>
      </div>
      <div>
        <dt>Account</dt>
        <dd>{{ status.display_name }}</dd>
      </div>
      <div>
        <dt>Status</dt>
        <dd class="state">
          {{ statusText }}
          <ConnectionMark
            v-if="status.status === 'active'"
            :reachable="status.reachable ?? null"
            :last-answer-at="status.last_answer_at ?? null"
            :checking="checking"
          />
        </dd>
      </div>
      <div>
        <dt>Changes</dt>
        <dd>{{ waiting }}</dd>
      </div>
      <div>
        <dt>Last synced</dt>
        <dd>{{ formatRelative(status.last_synced_at, now) }}</dd>
      </div>
    </dl>

    <p v-if="status.plain_http" class="notice">
      This server uses plain http. Anyone on the network path can read what GTT sends. Use https
      when you can.
    </p>
    <template v-if="status.token_storage === 'file'">
      <p class="notice">
        No Secret Service (such as GNOME Keyring or KWallet) is running, so the token that connects
        this computer is stored in a file that only file permissions protect. Other programs that
        run as you can read it. Start a Secret Service and connect again to move it into the
        keyring.
      </p>
    </template>
    <p v-if="status.paused_reason" class="alert" role="alert">
      Sync is paused. {{ describeSyncCode(status.paused_reason) }}
    </p>
    <p v-else-if="status.last_error" class="alert" role="alert">
      The last sync failed. {{ describeSyncCode(status.last_error) }}
    </p>

    <div v-if="status.status !== 'active'" class="banner" role="group" aria-label="Pair again">
      <p>
        {{
          status.status === 'needs_reauth'
            ? 'The server no longer accepts this computer. Pair it again to continue the sync. Your changes stay in the queue.'
            : 'GTT is disconnected from the server. Your new sessions are not uploaded.'
        }}
      </p>
      <ConnectForm
        :stored-url="status.server_url"
        :label="status.status === 'needs_reauth' ? 'Re-pair' : 'Connect again'"
        @done="emit('changed')"
      />
    </div>

    <div class="toggle">
      <div class="toggle__row">
        <input
          :id="ids.sync"
          type="checkbox"
          role="switch"
          class="switch"
          :checked="status.session_sync === 'on'"
          :disabled="busy"
          @change="setSessionSync"
        />
        <label :for="ids.sync">Upload my sessions</label>
      </div>
    </div>

    <div class="form-actions">
      <button type="button" class="btn" :disabled="busy || !canSync" @click="syncNow">
        Sync now
      </button>
      <button type="button" class="btn" :disabled="busy || !canSync" @click="uploadHistory">
        Upload all history
      </button>
      <button
        type="button"
        class="btn btn--quiet"
        :disabled="busy"
        @click="changingUrl = !changingUrl"
      >
        Change address
      </button>
      <button
        v-if="status.status === 'active'"
        type="button"
        class="btn btn--quiet"
        :disabled="busy"
        @click="confirmingDisconnect = true"
      >
        Disconnect
      </button>
      <button
        v-if="canForget"
        type="button"
        class="btn btn--quiet"
        :disabled="busy"
        @click="forget"
      >
        Forget server
      </button>
    </div>

    <div v-if="changingUrl" class="banner" role="group" aria-label="Change address">
      <ConnectForm change-address label="Sign in at the new address" @done="urlChanged" />
    </div>

    <ConfirmDialog
      v-if="confirmingDisconnect"
      :title="`Disconnect from ${status.server_url}?`"
      confirm-label="Disconnect"
      negative
      :busy="busy"
      :error="error"
      @confirm="disconnect"
      @cancel="confirmingDisconnect = false"
    >
      <p>
        GTT stops uploading sessions. Your sessions, the game mappings and the {{ waiting }} stay on
        this computer.
      </p>
    </ConfirmDialog>

    <p v-if="notice" class="notice" role="status">{{ notice }}</p>
    <p v-if="error && !confirmingDisconnect" class="alert" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.account {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}
.account p {
  margin: 0;
}
.facts {
  display: grid;
  gap: 0.25rem;
  margin: 0;
}
.facts div {
  display: flex;
  gap: 0.75rem;
}
.facts dt {
  min-width: 8rem;
  font-weight: 600;
}
.facts dd {
  margin: 0;
  overflow-wrap: anywhere;
}
.state {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.banner,
.toggle__row {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
</style>
