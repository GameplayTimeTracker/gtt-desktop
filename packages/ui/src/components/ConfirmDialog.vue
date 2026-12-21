<script setup lang="ts">
import type { Component } from 'vue'
import ModalDialog from './ModalDialog.vue'

// The one confirmation of both UIs (ADR 0093): a question, Cancel, and the action. The focus starts on Cancel, so a
// stray Enter never deletes. A negative action (delete, revoke, replace) gets the negative button.
withDefaults(
  defineProps<{
    title: string
    confirmLabel: string
    icon?: Component
    negative?: boolean
    busy?: boolean
    /** An error of the last try, shown above the buttons. */
    error?: string | null
  }>(),
  { icon: undefined, negative: false, busy: false, error: null },
)
defineEmits<{ confirm: []; cancel: [] }>()
</script>

<template>
  <ModalDialog :title="title" :icon="icon" :busy="busy" @close="$emit('cancel')">
    <slot />
    <p v-if="error" class="alert" role="alert">{{ error }}</p>
    <template #actions>
      <button
        type="button"
        class="btn btn--quiet"
        data-autofocus
        :disabled="busy"
        @click="$emit('cancel')"
      >
        Cancel
      </button>
      <button
        type="button"
        class="btn"
        :class="{ 'btn--negative': negative }"
        :disabled="busy"
        @click="$emit('confirm')"
      >
        {{ confirmLabel }}
      </button>
    </template>
  </ModalDialog>
</template>
