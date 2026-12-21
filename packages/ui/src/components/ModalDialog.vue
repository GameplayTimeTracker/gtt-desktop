<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, useId, type Component } from 'vue'
import { useModalKeys } from './useModalKeys'

// A modal dialog (ADR 0093). The parent shows it with `v-if`; while it is shown, the page behind it is covered, Tab
// stays inside it and Escape asks to close it (`close`). It moves the focus into itself when it opens, to the element
// marked `data-autofocus` or else the first control, and gives the focus back to where it was when it closes.
const props = withDefaults(
  defineProps<{
    title: string
    /** An icon before the title, which tells this dialog from others at a glance. */
    icon?: Component
    wide?: boolean
    /** Escape does nothing while this is true: a command that runs must finish first. */
    busy?: boolean
  }>(),
  { icon: undefined, wide: false, busy: false },
)
const emit = defineEmits<{ close: [] }>()

const titleId = useId()
const root = ref<HTMLElement | null>(null)
let opener: HTMLElement | null = null

useModalKeys(root, () => {
  if (!props.busy) emit('close')
})

onMounted(async () => {
  opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
  await nextTick()
  const target =
    root.value?.querySelector<HTMLElement>('[data-autofocus]') ??
    root.value?.querySelector<HTMLElement>(
      'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href]',
    )
  target?.focus()
})

onBeforeUnmount(() => {
  if (opener?.isConnected) opener.focus()
})
</script>

<template>
  <div class="modal-backdrop">
    <section
      ref="root"
      class="modal"
      :class="{ 'modal--wide': wide }"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="titleId"
    >
      <header class="modal__header">
        <component :is="icon" v-if="icon" class="icon" aria-hidden="true" />
        <h2 :id="titleId">{{ title }}</h2>
      </header>
      <slot />
      <div v-if="$slots.actions" class="modal__actions">
        <slot name="actions" />
      </div>
    </section>
  </div>
</template>
