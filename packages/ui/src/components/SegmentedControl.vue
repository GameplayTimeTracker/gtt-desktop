<script setup lang="ts" generic="T extends string">
// A choice of one among a few, such as Week / Month / Year (ADR 0093): a group of toggle buttons where the chosen one
// is pressed. It is not a row of action buttons, so it looks different from them.
defineProps<{
  /** The group's accessible name, such as "Range". */
  label: string
  options: readonly { value: T; label: string }[]
}>()
const model = defineModel<T>({ required: true })
</script>

<template>
  <div class="segmented" role="group" :aria-label="label">
    <button
      v-for="option in options"
      :key="option.value"
      type="button"
      class="segmented__item"
      :aria-pressed="model === option.value"
      @click="model = option.value"
    >
      {{ option.label }}
    </button>
  </div>
</template>
