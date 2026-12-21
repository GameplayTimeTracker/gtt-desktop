<script setup lang="ts">
import type { Component } from 'vue'

// What a list or a chart shows when it has nothing (ADR 0093): an icon, one line, an optional hint and, in the
// `action` slot, the action that fills it, if there is one.
defineProps<{ icon: Component; title: string }>()
</script>

<template>
  <div class="empty-state">
    <component :is="icon" class="icon" aria-hidden="true" />
    <p class="empty-state__title">{{ title }}</p>
    <p v-if="$slots.default"><slot /></p>
    <div v-if="$slots.action"><slot name="action" /></div>
  </div>
</template>
