<script setup lang="ts">
// The colors of one palette (ADR 0099 § 3): ten color fields, a preview of the chart with them, and warnings for
// colors that are hard to tell apart. It knows no command: it takes the palette and the theme, and emits the new list
// of colors after each change. The app saves it, and shows the name and its buttons around this component.
//
// The preview writes the draft colors on its own box, so the page's palette stays as it is.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import ShowMoreButton from '../components/ShowMoreButton.vue'
import SegmentedControl from '../components/SegmentedControl.vue'
import { useShortList } from '../components/useShortList'
import type { Theme } from '../theme/parse.ts'
import type { ChartType } from './data.ts'
import PaletteColorField from './PaletteColorField.vue'
import { applyChartPalette, paletteWarnings } from './palettes.ts'
import PlaytimeChart from './PlaytimeChart.vue'
import { PALETTE_SAMPLE } from './sampleData.ts'
import { warningText } from './warningText.ts'

const props = defineProps<{
  name: string
  /** Ten colors, `#RRGGBB`. */
  colors: readonly string[]
  /** The theme that the page shows, for the warnings. */
  theme: Readonly<Theme>
}>()
const emit = defineEmits<{ 'update:colors': [colors: string[]] }>()

const ids = { warnings: useId() }

function set(index: number, value: string): void {
  if (props.colors[index] === value) return
  emit(
    'update:colors',
    props.colors.map((color, i) => (i === index ? value : color)),
  )
}

const TYPES = [
  { value: 'bar', label: 'Bar' },
  { value: 'line', label: 'Line' },
] as const
const type = ref<ChartType>('bar')

const preview = ref<HTMLElement | null>(null)
let stop: (() => void) | undefined
const paint = (): void => {
  stop?.()
  if (preview.value) stop = applyChartPalette(props.colors, preview.value)
}
onMounted(paint)
// The theme is watched too: a theme may reach the page after this component knows of it.
watch(
  () => [props.colors, props.theme],
  () => void nextTick(paint),
)
onBeforeUnmount(() => stop?.())

const warnings = computed(() =>
  paletteWarnings(props.colors, props.theme).map((warning) => warningText(warning, props.colors)),
)
const list = ref<HTMLElement | null>(null)
const { visible, hiddenCount, fadedIndex, expand } = useShortList(warnings, list)
</script>

<template>
  <div class="palette-editor">
    <fieldset class="palette-editor__colors">
      <legend>Colors of “{{ name }}”</legend>
      <p class="muted">Color 1 belongs to the most played game, color 2 to the next one.</p>
      <div class="palette-editor__fields">
        <PaletteColorField
          v-for="(color, i) in colors"
          :key="i"
          :label="`Color ${i + 1}`"
          :model-value="color"
          @update:model-value="set(i, $event)"
        />
      </div>
    </fieldset>

    <section v-if="warnings.length > 0" class="notice warnings" :aria-labelledby="ids.warnings">
      <h4 :id="ids.warnings" class="warnings__title">Color warnings ({{ warnings.length }})</h4>
      <p class="muted">The palette is saved all the same.</p>
      <ul ref="list" class="warnings__list">
        <li
          v-for="(warning, i) in visible"
          :key="warning"
          :class="{ 'short-list__faded': i === fadedIndex }"
        >
          {{ warning }}
        </li>
      </ul>
      <ShowMoreButton v-if="hiddenCount > 0" :hidden="hiddenCount" @expand="expand" />
    </section>

    <div class="preview-head">
      <p class="preview-head__title">Preview with sample data</p>
      <SegmentedControl v-model="type" label="Preview chart type" :options="TYPES" />
    </div>
    <div ref="preview" class="panel preview">
      <PlaytimeChart :data="PALETTE_SAMPLE" :type="type" />
    </div>
  </div>
</template>

<style scoped>
.palette-editor {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
}

.palette-editor__colors {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
  min-width: 0;
  margin: 0;
  padding: 0.75rem 1rem 1rem;
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
}

.palette-editor__colors legend {
  padding: 0 0.5rem;
  font-weight: 600;
  overflow-wrap: anywhere;
}

/* Five colors beside each other where there is room, so the ten make two rows in the order of the ranking. */
.palette-editor__fields {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(9.5rem, 1fr));
  gap: 0.75rem 1rem;
}

.warnings {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}

.warnings__title {
  margin: 0;
  font-size: 1rem;
}

.warnings__list {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  margin: 0;
  padding-left: 1.25rem;
}

.preview-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
}

.preview-head__title {
  font-weight: 600;
}

/* The preview is a picture of a chart, so it needs no table. */
.preview :deep(.figure__table) {
  display: none;
}
</style>
