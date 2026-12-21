<script setup lang="ts">
import { ModalDialog } from '@gtt/ui/components'
import EyeIcon from '@gtt/ui/icons/eye.svg?component'
import type { Theme } from '@gtt/ui/theme'
import type { Layout } from '../../library/layout'
import LibraryPreview from './LibraryPreview.vue'

// The dialog behind an eye button in Appearance or Layout (ADR 0093, ADR 0095): the live library preview, and Close.
defineProps<{ title: string; layout: Layout; theme: Readonly<Theme> | null }>()
const emit = defineEmits<{ close: [] }>()
</script>

<template>
  <ModalDialog :title="title" :icon="EyeIcon" wide @close="emit('close')">
    <LibraryPreview :layout="layout" :theme="theme" />
    <template #actions>
      <button type="button" class="btn" data-autofocus @click="emit('close')">Close</button>
    </template>
  </ModalDialog>
</template>
