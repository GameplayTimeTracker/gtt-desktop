<script setup lang="ts">
import PlusIcon from '../icons/plus.svg?component'
import IconButton from './IconButton.vue'

// The "+" under a short list (useShortList, ADR 0093). Its name says how many items it shows.
defineProps<{ hidden: number }>()
const emit = defineEmits<{ expand: [] }>()
</script>

<template>
  <div class="short-list__more">
    <IconButton
      :label="`Show ${hidden} more`"
      :icon="PlusIcon"
      variant="quiet"
      aria-expanded="false"
      @click="emit('expand')"
    />
  </div>
</template>
