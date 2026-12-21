<script setup lang="ts">
import PlusIcon from '@gtt/ui/icons/plus.svg?component'
import { applyTheme, clearTheme, type Theme } from '@gtt/ui/theme'
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { CARDS } from '../../library/cards'
import type { Layout } from '../../library/layout'
import type { GameSummary } from '../../models'
import { useSettings } from '../../stores'

// A live preview of the library (ADR 0095): three sample games in the real card components of a layout, drawn with a
// theme of their own or with the page's theme. It is rendered by this build, so it always shows what the library
// looks like, and no picture is stored anywhere. It is `inert`: nothing in it can be pressed or focused.
const props = defineProps<{
  layout: Layout
  /** The theme to draw it with, or `null` for the page's own theme. */
  theme: Readonly<Theme> | null
}>()

const HOUR = 3600
const DAY = 86_400_000
const NOW = Date.now()

/** Invented games: no icon and no hero, so each card shows the letter tile and the default hero of the theme. */
const SAMPLES: readonly GameSummary[] = [
  sample('preview-1', 'Lantern Keep', 143 * HOUR + 17 * 60, NOW - 2 * DAY),
  sample('preview-2', 'Starfall Drift', 88 * HOUR + 12 * 60, NOW - 6 * DAY),
  sample('preview-3', 'Copper Hollow', 61 * HOUR, NOW - 40 * DAY),
]

function sample(id: string, name: string, seconds: number, lastPlayed: number): GameSummary {
  return {
    id,
    name,
    total_seconds: seconds,
    last_played_at: lastPlayed,
    created_at: 0,
    sgdb_id: null,
    icon_file: null,
    hero_file: null,
  }
}

const card = computed(() => CARDS[props.layout])
const root = ref<HTMLElement | null>(null)
const settings = useSettings()

// The theme goes on the preview's own element, through the engine like every theme; the page keeps its own.
watch(
  [root, () => props.theme, settings.reducedMotion],
  ([element, theme], _old, onCleanup) => {
    if (element === null) return
    if (theme === null) {
      clearTheme(element)
      return
    }
    onCleanup(applyTheme(theme, { reducedMotion: settings.reducedMotion.value }, element))
  },
  { immediate: true },
)
onBeforeUnmount(() => {
  if (root.value !== null) clearTheme(root.value)
})
</script>

<template>
  <div ref="root" class="library-preview" inert>
    <div class="library-preview__header">
      <span class="library-preview__title">Library</span>
      <span class="btn"><PlusIcon class="icon" aria-hidden="true" />Add game</span>
    </div>
    <ul class="library-preview__cards" :class="`library-preview__cards--${layout}`">
      <li v-for="game in SAMPLES" :key="game.id">
        <component :is="card" :game="game" :now="NOW" />
      </li>
    </ul>
  </div>
</template>

<style scoped>
/* The page of the library in small: its background, its text, its grid. */
.library-preview {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  padding: 1rem;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  background: var(--color-background);
  color: var(--color-text);
}

.library-preview__header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.library-preview__title {
  font-size: 1.5rem;
  font-weight: 700;
}

.library-preview__cards {
  display: grid;
  gap: 1rem;
  margin: 0;
  padding: 0;
  list-style: none;
}

.library-preview__cards > li {
  display: grid;
}

.library-preview__cards--vertical {
  grid-template-columns: repeat(3, minmax(0, 1fr));
}

.library-preview__cards--compact {
  gap: 0.5rem;
}
</style>
