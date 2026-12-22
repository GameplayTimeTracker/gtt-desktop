<script setup lang="ts">
// The images of one game: the hero banner and the icon, with the ways to change them (desktop.md § Assets).
// Refresh makes or fetches an image, Choose… opens a native picker from Rust (the page sends no path, ADR 0014),
// Remove clears one, and the SteamGridDB match picker sets the game's identity. A game with a match can also take
// any of its SteamGridDB images; an image that the user picked is kept by a refresh (ADR 0100). The commands are the core's
// `assets_*`; the page learns of a change through `changed`, and the game page also reloads on `assets-changed`.
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import { computed, nextTick, onMounted, ref } from 'vue'
import { heroBackground } from '../assets'
import { commands, type ImageKind, type RefreshMode } from '../bindings'
import GameIcon from '../components/GameIcon.vue'
import { toIpcError, unwrap } from '../ipc'
import type { GameDetail } from '../models'
import AssetMenu from './AssetMenu.vue'
import { describeAssetError } from './errors'
import { refreshWords } from './refreshWords'
import SgdbChoiceDialog from './SgdbChoiceDialog.vue'
import SgdbMatchSection from './SgdbMatchSection.vue'

const props = defineProps<{ game: GameDetail }>()
const emit = defineEmits<{ changed: [] }>()

/**
 * Whether SteamGridDB can be asked: an API key is saved, or the cloud account's server has the SGDB proxy on.
 * `null` until it is known; the SGDB parts stay hidden until it is `true`.
 */
const hasSgdb = ref<boolean | null>(null)
onMounted(async () => {
  try {
    const { key, proxy } = await unwrap(commands.assetsSgdbAvailable())
    hasSgdb.value = key || proxy
  } catch {
    hasSgdb.value = false // A status that cannot be read is no source: the Settings page shows the reason.
  }
})

/** What is running now, as text for the status line. `null`: nothing, and the controls are enabled. */
const busy = ref<string | null>(null)
const error = ref<string | null>(null)
const notice = ref<string | null>(null)

interface Done {
  /** Said after the change. `null`: nothing to say (the user closed the picker). */
  notice: string | null
  changed: boolean
  /** What did not work, next to what did. */
  failed?: string
}

/** `after` follows the reason of a failure: what the failure means for the image. */
async function run(
  status: string,
  failure: string,
  work: () => Promise<Done>,
  after = '',
): Promise<void> {
  if (busy.value !== null) return
  busy.value = status
  error.value = null
  notice.value = null
  try {
    const done = await work()
    notice.value = done.notice
    error.value = done.failed || null
    if (done.changed) emit('changed')
  } catch (thrown) {
    error.value = `${describeAssetError(toIpcError(thrown), failure)} ${after}`.trim()
  } finally {
    busy.value = null
  }
}

const REFRESH: Record<RefreshMode, { status: string; failure: string }> = {
  icon_from_exe: { status: 'Reading the icon…', failure: 'The icon could not be updated.' },
  hero_from_icon: {
    status: 'Making the hero image…',
    failure: 'The hero image could not be made.',
  },
  sgdb_full: {
    status: 'Downloading from SteamGridDB…',
    failure: 'The images could not be downloaded.',
  },
}

// These two replace a picked image and count as a pick (ADR 0097 § 1), so their names say so when there is one.
const menuItems = computed(() => [
  {
    id: 'icon_from_exe',
    label: props.game.icon_origin.picked
      ? 'Icon from the program (replaces your pick)'
      : 'Icon from the program',
  },
  {
    id: 'hero_from_icon',
    label: !props.game.icon_file
      ? 'Hero image from the icon (needs an icon)'
      : props.game.hero_origin.picked
        ? 'Hero image from the icon (replaces your pick)'
        : 'Hero image from the icon',
    disabled: !props.game.icon_file,
  },
  ...(hasSgdb.value === true
    ? [{ id: 'sgdb_full', label: 'Icon and hero image from SteamGridDB' }]
    : []),
])

function refresh(id: string): Promise<void> {
  if (!(id in REFRESH)) return Promise.resolve()
  const mode = id as RefreshMode
  const { status, failure } = REFRESH[mode]
  return run(status, failure, async () => {
    const { done, failed } = refreshWords(await unwrap(commands.assetsRefresh(props.game.id, mode)))
    return { notice: done || null, failed, changed: true }
  })
}

const KIND_NAME: Record<ImageKind, string> = { icon: 'icon', hero: 'hero image' }

const choose = (kind: ImageKind) =>
  run(
    'Waiting for the file you pick…',
    `The ${KIND_NAME[kind]} could not be changed.`,
    async () => {
      // `null`: the user closed the picker (or one was open already). Nothing changed.
      const picked = await unwrap(commands.assetsSetCustomViaPicker(props.game.id, kind))
      return picked === null
        ? { notice: null, changed: false }
        : { notice: `Changed the ${KIND_NAME[kind]}.`, changed: true }
    },
  )

const clear = (kind: ImageKind) =>
  run('Removing…', `The ${KIND_NAME[kind]} could not be removed.`, async () => {
    await unwrap(commands.assetsClear(props.game.id, kind))
    return { notice: `Removed the ${KIND_NAME[kind]}.`, changed: true }
  })

/** The kind whose SteamGridDB images are shown to choose from. */
const choosing = ref<ImageKind | null>(null)
const chooseButton: Partial<Record<ImageKind, HTMLButtonElement>> = {}
const originOf = (kind: ImageKind) =>
  kind === 'icon' ? props.game.icon_origin : props.game.hero_origin

function chosen(kind: ImageKind): void {
  choosing.value = null
  error.value = null
  notice.value = `Changed the ${KIND_NAME[kind]}.`
  emit('changed')
}

async function useBest(kind: ImageKind): Promise<void> {
  let worked = false
  await run(
    'Getting the best-rated image…',
    'The best-rated image could not be used.',
    async () => {
      await unwrap(commands.assetsUseBest(props.game.id, kind))
      worked = true
      return { notice: `The ${KIND_NAME[kind]} is now the best-rated one.`, changed: true }
    },
    `The ${KIND_NAME[kind]} stays as it is.`,
  )
  // The button goes away with the pick, so the focus must not go with it.
  if (worked) {
    await nextTick()
    chooseButton[kind]?.focus()
  }
}

const heroLabel = computed(() =>
  props.game.hero_file ? `Hero image of ${props.game.name}` : 'Default hero image',
)
</script>

<template>
  <section class="panel" aria-labelledby="assets-title">
    <h2 id="assets-title">Images</h2>

    <div
      class="hero"
      role="img"
      :aria-label="heroLabel"
      :style="{ '--hero': heroBackground(game.hero_file) }"
    ></div>

    <div class="kinds">
      <div class="kind">
        <GameIcon class="kind__icon" :name="game.name" :file="game.icon_file" />
        <div class="kind__body">
          <h3>
            Icon
            <span v-if="game.icon_origin.picked" class="tag">Picked by you</span>
          </h3>
          <p class="muted">Shown on the library card and next to the name.</p>
          <div class="form-actions">
            <button
              :ref="(el) => (chooseButton.icon = el as HTMLButtonElement)"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="choose('icon')"
            >
              Choose icon…
            </button>
            <button
              v-if="hasSgdb === true && game.sgdb_id !== null"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="choosing = 'icon'"
            >
              Choose from SteamGridDB…<span class="visually-hidden"> (icon)</span>
            </button>
            <button
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null || !game.icon_file"
              @click="clear('icon')"
            >
              <TrashIcon class="icon" />
              Remove icon
            </button>
            <button
              v-if="hasSgdb === true && game.icon_origin.picked"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="useBest('icon')"
            >
              Use the best-rated image<span class="visually-hidden"> (icon)</span>
            </button>
          </div>
        </div>
      </div>
      <div class="kind kind--hero">
        <div class="kind__body">
          <h3>
            Hero image
            <span v-if="game.hero_origin.picked" class="tag">Picked by you</span>
          </h3>
          <p class="muted">
            {{
              game.hero_file
                ? 'The wide banner above.'
                : 'The wide banner above. This game has none, so the default shows.'
            }}
          </p>
          <div class="form-actions">
            <button
              :ref="(el) => (chooseButton.hero = el as HTMLButtonElement)"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="choose('hero')"
            >
              Choose hero image…
            </button>
            <button
              v-if="hasSgdb === true && game.sgdb_id !== null"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="choosing = 'hero'"
            >
              Choose from SteamGridDB…<span class="visually-hidden"> (hero image)</span>
            </button>
            <button
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null || !game.hero_file"
              @click="clear('hero')"
            >
              <TrashIcon class="icon" />
              Remove hero image
            </button>
            <button
              v-if="hasSgdb === true && game.hero_origin.picked"
              type="button"
              class="btn btn--quiet"
              :disabled="busy !== null"
              @click="useBest('hero')"
            >
              Use the best-rated image<span class="visually-hidden"> (hero image)</span>
            </button>
          </div>
        </div>
      </div>
    </div>

    <div class="form-actions">
      <AssetMenu
        label="Refresh images"
        :items="menuItems"
        :disabled="busy !== null"
        @select="refresh"
      />
    </div>
    <p v-if="hasSgdb === true" class="muted">
      SteamGridDB downloads keep images that you picked. “Icon from the program” and “Hero image
      from the icon” count as your pick.
    </p>
    <p v-if="hasSgdb === false" class="muted">
      To download images from SteamGridDB, save an API key in
      <RouterLink to="settings">Settings</RouterLink>.
    </p>

    <p v-if="busy" class="muted" role="status">{{ busy }}</p>
    <p v-if="notice" class="notice" role="status">{{ notice }}</p>
    <p v-if="error" class="alert" role="alert">{{ error }}</p>

    <SgdbMatchSection v-if="hasSgdb === true" :game="game" @changed="emit('changed')" />

    <SgdbChoiceDialog
      v-if="choosing !== null && game.sgdb_id !== null"
      :game-id="game.id"
      :sgdb-id="game.sgdb_id"
      :kind="choosing"
      :current="originOf(choosing).sgdb_asset_id"
      @close="choosing = null"
      @chosen="chosen(choosing)"
    />
  </section>
</template>

<style scoped>
/* `--hero` is the whole `background` value from `heroBackground()`: the image over the default hero. */
.hero {
  width: 100%;
  max-height: 18rem;
  aspect-ratio: 1920 / 620;
  border-radius: var(--radius-md);
  background: var(--hero);
}

/* One row for each kind, so that the buttons of an image stay on one line. */
.kinds {
  display: flex;
  flex-direction: column;
  gap: 1rem;
}

.kind {
  display: flex;
  align-items: flex-start;
  gap: 0.75rem;
}

.kind__icon {
  width: 4rem;
  height: 4rem;
}

.kind h3,
.kind p {
  margin: 0;
}

/* The hero image has no thumbnail: its text lines up with the icon's. */
.kind--hero {
  padding-left: 4.75rem;
}

.kind__body {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  min-width: 0;
}
</style>
