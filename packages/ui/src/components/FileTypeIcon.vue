<script setup lang="ts">
import { computed } from 'vue'
import FileArchiveIcon from '../icons/file-archive.svg?component'
import FileConfigIcon from '../icons/file-config.svg?component'
import FileDataIcon from '../icons/file-data.svg?component'
import FileImageIcon from '../icons/file-image.svg?component'
import FileQuestionIcon from '../icons/file-question.svg?component'
import FileTextIcon from '../icons/file-text.svg?component'
import { fileKindOf, type FileKind } from './fileKind'

// The icon of a file in a list, by its extension (ADR 0093). It is decoration: the file's name says the same, so the
// icon is hidden from screen readers.
const props = defineProps<{ path: string }>()

const ICONS = {
  image: FileImageIcon,
  text: FileTextIcon,
  config: FileConfigIcon,
  archive: FileArchiveIcon,
  data: FileDataIcon,
  unknown: FileQuestionIcon,
} as const satisfies Record<FileKind, unknown>

const kind = computed(() => fileKindOf(props.path))
</script>

<template>
  <component :is="ICONS[kind]" class="icon" :data-kind="kind" aria-hidden="true" />
</template>
