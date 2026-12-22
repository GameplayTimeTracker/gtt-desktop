<script setup lang="ts">
// The choice among the icons or hero images of a game's SteamGridDB match (ADR 0100). The page names an image only
// by its asset ID; a click gives it to the game, where it counts as picked, and closes the dialog.
import { ModalDialog } from '@gtt/ui/components'
import CheckIcon from '@gtt/ui/icons/check.svg?component'
import XIcon from '@gtt/ui/icons/x.svg?component'
import { computed, nextTick, onMounted, ref, useId } from 'vue'
import { commands, type ImageKind, type SgdbChoice } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import SgdbPicture from '../sgdb/SgdbPicture.vue'
import { useSgdbPreviews } from '../sgdb/usePreviews'
import { describeAssetError } from './errors'

const props = defineProps<{
  gameId: string
  sgdbId: number
  kind: ImageKind
  /** The asset that the game shows now, or `null`. */
  current: number | null
}>()
const emit = defineEmits<{ close: []; chosen: [] }>()

const WORDS = {
  icon: { title: 'Choose an icon', one: 'Icon', many: 'icons', name: 'icon' },
  hero: {
    title: 'Choose a hero image',
    one: 'Hero image',
    many: 'hero images',
    name: 'hero image',
  },
} as const
const words = computed(() => WORDS[props.kind])

const previews = useSgdbPreviews()
const bodyId = useId()
const grid = ref<HTMLElement | null>(null)
/** `null` while the list loads, and after it failed. */
const choices = ref<SgdbChoice[] | null>(null)
const loadError = ref<string | null>(null)
const busy = ref(false)
const error = ref<string | null>(null)

async function load(): Promise<void> {
  loadError.value = null
  try {
    choices.value = await unwrap(commands.assetsSgdbChoices(props.sgdbId, props.kind))
  } catch (thrown) {
    loadError.value = describeAssetError(
      toIpcError(thrown),
      `The ${words.value.many} could not be loaded.`,
    )
    return
  }
  await nextTick()
  const tile =
    grid.value?.querySelector<HTMLElement>('[data-autofocus]') ??
    grid.value?.querySelector<HTMLElement>('button')
  tile?.focus()
}
onMounted(load)

async function choose(assetId: number): Promise<void> {
  if (busy.value) return
  busy.value = true
  error.value = null
  try {
    await unwrap(commands.assetsSgdbChoose(props.gameId, props.kind, assetId))
  } catch (thrown) {
    // The dialog stays, so the user can pick another one.
    error.value = describeAssetError(
      toIpcError(thrown),
      `The ${words.value.name} could not be changed.`,
    )
    busy.value = false
    return
  }
  emit('chosen')
}

function close(): void {
  if (!busy.value) emit('close')
}
</script>

<template>
  <ModalDialog :title="words.title" wide :busy="busy" @close="close">
    <div :id="bodyId" class="choice">
      <p v-if="choices === null && !loadError" class="muted" role="status">
        Loading the {{ words.many }}…
      </p>
      <div v-if="loadError" class="choice__failed">
        <p class="alert" role="alert">{{ loadError }}</p>
        <button type="button" class="btn btn--quiet" @click="load">Try again</button>
      </div>
      <p v-if="choices?.length === 0" class="muted" role="status">
        SteamGridDB has no {{ words.many }} for this game.
      </p>
      <p v-if="previews.problem.value" class="notice" role="status">{{ previews.problem.value }}</p>
      <ul v-if="choices?.length" ref="grid" class="choice__grid" :class="`choice__grid--${kind}`">
        <li v-for="(choice, i) in choices" :key="choice.id">
          <button
            type="button"
            class="choice__tile"
            :aria-pressed="choice.id === current"
            :aria-disabled="busy"
            :aria-label="`${words.one} ${i + 1} of ${choices.length}, ${choice.width} × ${choice.height}`"
            :data-autofocus="choice.id === current ? '' : undefined"
            @click="choose(choice.id)"
          >
            <SgdbPicture
              :previews="previews"
              :sgdb-id="sgdbId"
              :kind="kind"
              :asset-id="choice.id"
              label=""
              tile
            />
            <span class="choice__size">{{ choice.width }} × {{ choice.height }}</span>
            <span
              v-if="choice.id === current"
              class="picture-thumb__tick choice__tick"
              aria-hidden="true"
            >
              <CheckIcon class="icon" />
            </span>
          </button>
        </li>
      </ul>
      <p v-if="busy" class="muted" role="status">Setting the {{ words.name }}…</p>
      <p v-if="error" class="alert" role="alert">{{ error }}</p>
    </div>
    <template #actions>
      <button type="button" class="btn btn--quiet" :disabled="busy" @click="close">
        <XIcon class="icon" />
        Cancel
      </button>
    </template>
  </ModalDialog>
</template>

<style scoped>
.choice {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

.choice p {
  margin: 0;
}

.choice__failed {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.5rem;
}

/* The list scrolls, so that the title and Cancel stay in view. The padding leaves room for the focus ring. */
.choice__grid {
  display: grid;
  gap: 0.75rem;
  max-height: 60vh;
  margin: 0;
  padding: 0.375rem;
  overflow: auto;
  list-style: none;
}

.choice__grid--icon {
  grid-template-columns: repeat(auto-fill, minmax(7rem, 1fr));
}

.choice__grid--hero {
  grid-template-columns: repeat(auto-fill, minmax(16rem, 1fr));
}

.choice__tile {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.375rem;
  box-sizing: border-box;
  width: 100%;
  padding: 0.5rem;
  border: 2px solid var(--color-border);
  border-radius: var(--radius-md);
  background: var(--color-background);
  color: var(--color-text);
  cursor: pointer;
}

.choice__tile[aria-disabled='true'] {
  cursor: progress;
}

/* The current one: an outline and a tick, as in the picture history. */
.choice__tile[aria-pressed='true'] {
  border-color: var(--color-button-positive);
}

.choice__size {
  font-size: 0.8125rem;
}

/* The tick is the one of the picture history, at the top corner of the tile. */
.choice__tick {
  top: -0.375rem;
  right: -0.375rem;
  bottom: auto;
}
</style>
