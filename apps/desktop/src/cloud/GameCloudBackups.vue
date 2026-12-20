<script setup lang="ts">
import CloudBackupsPanel from './CloudBackupsPanel.vue'
import { computed } from 'vue'
import { useCloudStatus } from './useCloudStatus'

// The Cloud backups section of the game page (ADR 0067): hidden while there is no active account or the server stores
// no saves. The panel loads nothing until it shows.
defineProps<{ gameId: string; gameName: string }>()

const cloud = useCloudStatus()
const available = computed(
  () => cloud.state.status?.status === 'active' && cloud.state.status.save_storage,
)
</script>

<template>
  <CloudBackupsPanel v-if="available" :game-id="gameId" :game-name="gameName" />
</template>
