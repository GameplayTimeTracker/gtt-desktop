<script setup lang="ts">
import { ref, useId, type Component } from 'vue'
import InfoIcon from '../icons/info.svg?component'

// An (i) icon that shows a help text (ADR 0093): on hover, on keyboard focus, and on a click or a tap for touch. The
// text is the button's description, so a screen reader reads it with the button even when it is not shown. Escape
// and leaving the button hide it.
defineProps<{
  /** The button's accessible name, such as "About Program path". */
  label: string
  /** Another mark than the (i), for a state that the text explains. */
  icon?: Component
}>()

const id = useId()
const open = ref(false)
</script>

<template>
  <span class="has-tooltip" @keydown.esc="open = false">
    <button
      type="button"
      class="info-tip"
      :aria-label="label"
      :aria-describedby="id"
      @click="open = !open"
      @blur="open = false"
    >
      <component :is="icon ?? InfoIcon" class="icon" aria-hidden="true" />
    </button>
    <span :id="id" role="tooltip" class="tooltip" :data-open="open ? 'true' : 'false'">
      <slot />
    </span>
  </span>
</template>
