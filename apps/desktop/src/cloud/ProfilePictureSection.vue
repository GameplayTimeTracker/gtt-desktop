<script setup lang="ts">
import { computed, onMounted, onScopeDispose, ref } from 'vue'
import {
  commands,
  events,
  type PictureChoice,
  type PictureCrop,
  type PictureHistoryItem,
  type PicturesStatus_Serialize as PicturesStatus,
} from '../bindings'
import { assetUrl, initialOf } from '../assets'
import { formatDateTime } from '../format'
import { toIpcError, unwrap } from '../ipc'
import { listenAll } from '../stores/events'
import { describeCloudError } from './errors'
import PictureCropper from './PictureCropper.vue'

// The profile picture of Settings → Cloud (ADR 0090 § Pictures). It shows only while the core says `available`.
// The page never gets a path except as the asset URL of `picture_file`, and never SVG markup: the crop step shows
// the PNG preview that the core makes. It reloads on `profile-changed`.
const props = defineProps<{ name: string }>()

const HISTORY_MAX = 5

const status = ref<PicturesStatus | null>(null)
const busy = ref(false)
const error = ref<string | null>(null)
const choice = ref<PictureChoice | null>(null)
const cropError = ref<string | null>(null)
const history = ref<PictureHistoryItem[] | null>(null)
const historyError = ref<string | null>(null)
const confirmingRemove = ref(false)

const pictureUrl = computed(() => assetUrl(status.value?.picture_file))
const items = computed(() => (history.value ?? []).slice(0, HISTORY_MAX))

async function loadStatus(): Promise<void> {
  try {
    status.value = await unwrap(commands.picturesStatus())
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The picture could not be read.')
  }
}

async function loadHistory(): Promise<void> {
  historyError.value = null
  try {
    history.value = await unwrap(commands.picturesHistory())
  } catch (thrown) {
    const code = toIpcError(thrown).code
    historyError.value =
      code === 'cloud.unreachable'
        ? 'The history needs a connection to the server.'
        : describeCloudError(toIpcError(thrown), 'The history could not be loaded.')
  }
}

async function changed(): Promise<void> {
  await loadStatus()
  // The history shows only after the user asked for it; then it follows the server.
  if (history.value !== null || historyError.value !== null) await loadHistory()
}

async function change(): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    const picked = await unwrap(commands.picturesChooseViaPicker())
    // `null`: the user cancelled the picker.
    if (picked) {
      cropError.value = null
      choice.value = picked
    }
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The file could not be used.')
  } finally {
    busy.value = false
  }
}

async function save(crop: PictureCrop): Promise<void> {
  const picked = choice.value
  if (!picked || busy.value) return
  busy.value = true
  cropError.value = null
  try {
    await unwrap(commands.picturesUpload(picked.token, crop))
    choice.value = null
    await changed()
  } catch (thrown) {
    const e = toIpcError(thrown)
    const sentence = describeCloudError(e, 'The picture could not be saved.')
    if (e.code === 'pictures.busy') {
      // The pick is still kept: the user can save again.
      cropError.value = sentence
    } else {
      // The core takes the pick when an upload starts: after a failure, the user picks again.
      choice.value = null
      error.value = sentence
    }
  } finally {
    busy.value = false
  }
}

async function remove(): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    await unwrap(commands.picturesRemove())
    confirmingRemove.value = false
    await changed()
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The picture could not be removed.')
  } finally {
    busy.value = false
  }
}

async function pick(item: PictureHistoryItem): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    await unwrap(commands.picturesPick(item.id))
    await changed()
  } catch (thrown) {
    error.value = describeCloudError(toIpcError(thrown), 'The picture could not be changed.')
  } finally {
    busy.value = false
  }
}

let stop: (() => void) | undefined
let disposed = false
onMounted(async () => {
  const unlisten = await listenAll([events.profileChanged.listen(() => void changed())])
  if (disposed) unlisten()
  else stop = unlisten
  await loadStatus()
})
onScopeDispose(() => {
  disposed = true
  stop?.()
})
</script>

<template>
  <div v-if="status?.available" class="picture" role="group" aria-labelledby="cloud-picture">
    <h3 id="cloud-picture">Profile picture</h3>
    <div class="picture__current">
      <img v-if="pictureUrl" class="picture__image" :src="pictureUrl" alt="Your profile picture" />
      <span v-else class="picture__image picture__initial" aria-hidden="true">{{
        initialOf(props.name)
      }}</span>
      <p class="muted">
        {{ pictureUrl ? 'This is your picture.' : 'You have no picture. Your initials show.' }}
        <template v-if="status.pending"> Waiting to sync.</template>
      </p>
    </div>
    <div class="form-actions">
      <button type="button" class="btn" :disabled="busy" @click="change">Change…</button>
      <button
        v-if="pictureUrl && !confirmingRemove"
        type="button"
        class="btn btn--quiet"
        :disabled="busy"
        @click="confirmingRemove = true"
      >
        Remove
      </button>
      <button
        v-if="history === null && historyError === null"
        type="button"
        class="btn btn--quiet"
        @click="loadHistory"
      >
        Show history
      </button>
    </div>
    <div v-if="confirmingRemove" class="form-actions" role="group" aria-label="Remove picture">
      <span>Remove your picture?</span>
      <button type="button" class="btn btn--negative" :disabled="busy" @click="remove">
        Remove picture
      </button>
      <button type="button" class="btn btn--quiet" @click="confirmingRemove = false">Cancel</button>
    </div>
    <p v-if="error" class="alert" role="alert">{{ error }}</p>

    <PictureCropper
      v-if="choice"
      :choice="choice"
      :busy="busy"
      :error="cropError"
      @save="save"
      @cancel="choice = null"
    />

    <p v-if="historyError" class="muted">{{ historyError }}</p>
    <template v-else-if="history !== null">
      <p v-if="items.length === 0" class="muted">There are no earlier pictures.</p>
      <ul v-else class="picture__history" aria-label="Picture history">
        <li v-for="(item, index) in items" :key="item.id">
          <button
            type="button"
            class="picture__thumb"
            :disabled="busy || item.current"
            :aria-label="`${item.current ? 'Current picture' : 'Use picture'} ${index + 1}, ${formatDateTime(item.created_at)}`"
            :aria-pressed="item.current"
            @click="pick(item)"
          >
            <img :src="item.preview" alt="" />
          </button>
          <span v-if="item.current" class="tag">Current</span>
        </li>
      </ul>
    </template>
  </div>
</template>

<style scoped>
.picture {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.picture p,
.picture h3 {
  margin: 0;
}
.picture__current {
  display: flex;
  align-items: center;
  gap: 1rem;
}
.picture__image {
  width: 64px;
  height: 64px;
  border-radius: 50%;
  object-fit: cover;
}
.picture__initial {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 1.5rem;
  background: var(--color-border);
}
.picture__history {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem;
  margin: 0;
  padding: 0;
  list-style: none;
}
.picture__history li {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.25rem;
}
.picture__thumb {
  padding: 0;
  border: 2px solid var(--color-border);
  border-radius: 50%;
  overflow: hidden;
  width: 56px;
  height: 56px;
  background: none;
  cursor: pointer;
}
.picture__thumb[aria-pressed='true'] {
  border-color: var(--color-focus-ring);
  cursor: default;
}
.picture__thumb img {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}
</style>
