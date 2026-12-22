<script setup lang="ts">
// One color of a palette: a text field (`#RRGGBB` and no other form) and a color picker. Text that is not a color is
// shown as an error and never leaves this component.
import { computed, ref, useId, watch } from 'vue'
import { isPaletteColor } from './color.ts'

const props = defineProps<{ label: string; modelValue: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

const ids = { text: useId(), error: useId() }

const text = ref(props.modelValue)
// The last color that this field showed or sent. The parent sends it back after an edit: that is no change to show.
let known = props.modelValue
const invalid = computed(() => !isPaletteColor(text.value))

watch(
  () => props.modelValue,
  (value) => {
    if (value.toUpperCase() === known.toUpperCase()) return
    known = value
    text.value = value
  },
)

function commit(value: string): void {
  known = value
  emit('update:modelValue', value)
}

function onText(event: Event): void {
  text.value = (event.target as HTMLInputElement).value
  if (isPaletteColor(text.value)) commit(text.value)
}

/** The picker takes six lower case digits. */
const swatch = computed(() => (isPaletteColor(text.value) ? text.value : known).toLowerCase())

function onSwatch(event: Event): void {
  const value = (event.target as HTMLInputElement).value
  if (!isPaletteColor(value)) return
  text.value = value.toUpperCase()
  commit(text.value)
}
</script>

<template>
  <div class="field">
    <label class="field__label" :for="ids.text">{{ label }}</label>
    <div class="color">
      <input
        type="color"
        class="color__swatch"
        :value="swatch"
        :aria-label="`${label}: choose a color`"
        @input="onSwatch"
      />
      <input
        :id="ids.text"
        :value="text"
        type="text"
        class="input color__text"
        maxlength="7"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        :aria-invalid="invalid"
        :aria-describedby="invalid ? ids.error : undefined"
        @input="onText"
      />
    </div>
    <p v-if="invalid" :id="ids.error" class="field__error" role="alert">
      Not saved. Use #RRGGBB, for example #66BDFD.
    </p>
  </div>
</template>

<style scoped>
.color {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}

.color__text {
  flex: 1;
  width: 0;
  min-width: 0;
  font-family: ui-monospace, monospace;
}

.color__swatch {
  flex: none;
  width: 2.5rem;
  height: 2.5rem;
  padding: 0.125rem;
  border: 1px solid var(--color-text-muted);
  border-radius: var(--radius-sm);
  background: var(--color-background);
  cursor: pointer;
}

.field__error {
  border-left: 4px solid var(--color-button-negative);
  padding-left: 0.5rem;
  font-size: 0.875rem;
  color: var(--color-text);
}
</style>
