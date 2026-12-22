<script setup lang="ts">
// The colors of a palette as a row of squares. It is a picture beside the palette's name, not information of its own,
// so assistive technology does not see it. A color that is not `#RRGGBB` leaves its square empty.
import { computed } from 'vue'
import { isPaletteColor } from './color.ts'

const props = defineProps<{ colors: readonly string[] }>()

const SIZE = 16
const STEP = 19
const fills = computed(() => props.colors.map((color) => (isPaletteColor(color) ? color : 'none')))
</script>

<template>
  <svg
    class="strip"
    aria-hidden="true"
    :width="fills.length * STEP - (STEP - SIZE)"
    :height="SIZE"
    :viewBox="`0 0 ${fills.length * STEP - (STEP - SIZE)} ${SIZE}`"
  >
    <rect
      v-for="(fill, i) in fills"
      :key="i"
      class="strip__color"
      :x="i * STEP + 0.5"
      y="0.5"
      :width="SIZE - 1"
      :height="SIZE - 1"
      rx="3"
      :fill="fill"
    />
  </svg>
</template>

<style scoped>
.strip {
  display: block;
  max-width: 100%;
  height: auto;
}

/* The edge, so that a color like the panel's still shows as a square. */
.strip__color {
  stroke: var(--color-text-muted);
  stroke-width: 1;
}
</style>
