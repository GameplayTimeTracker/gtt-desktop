<script setup lang="ts">
import AlertCircleIcon from '@gtt/ui/icons/alert-circle.svg?component'
import CloudIcon from '@gtt/ui/icons/cloud.svg?component'
import { computed } from 'vue'
import { useCloudStatus } from './useCloudStatus'

// The header indicator (frontend.md § Cloud section): "N changes waiting" while the outbox is not empty, and
// "Re-pair needed" while the server refuses this computer. Both are icon links to Settings → Cloud (ADR 0093): the
// text is their accessible name and their tooltip. Re-pair needed is a warning, so its icon has the negative color.
const cloud = useCloudStatus()
const state = computed(() => {
  const status = cloud.state.status
  if (status === null) return null
  if (status.status === 'needs_reauth') return { label: 'Re-pair needed', warning: true }
  if (status.pending_changes > 0) {
    const changes = status.pending_changes === 1 ? 'change' : 'changes'
    return { label: `${status.pending_changes} ${changes} waiting`, warning: false }
  }
  return null
})
</script>

<template>
  <span v-if="state" class="has-tooltip">
    <RouterLink
      class="icon-btn cloud-indicator"
      :class="{ 'cloud-indicator--warning': state.warning }"
      to="settings"
      :aria-label="state.label"
    >
      <AlertCircleIcon v-if="state.warning" class="icon" aria-hidden="true" />
      <CloudIcon v-else class="icon" aria-hidden="true" />
    </RouterLink>
    <span class="tooltip tooltip--below" aria-hidden="true">{{ state.label }}</span>
  </span>
</template>

<style scoped>
/* A mark on the page background: `buttonNegative` on `background` is in the contrast table (3:1). */
.cloud-indicator--warning {
  color: var(--color-button-negative);
}
</style>
