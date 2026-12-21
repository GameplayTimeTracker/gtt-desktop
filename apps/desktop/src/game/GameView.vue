<script setup lang="ts">
import { SectionNav, type NavSection } from '@gtt/ui/components'
import ArrowLeftIcon from '@gtt/ui/icons/arrow-left.svg?component'
import { useRoute } from '@gtt/ui/router'
import { computed } from 'vue'
import GameCloudBackups from '../cloud/GameCloudBackups.vue'
import GameCloudLine from '../cloud/GameCloudLine.vue'
import { useCloudStatus } from '../cloud/useCloudStatus'
import BackupSection from '../backups/BackupSection.vue'
import type { routes } from '../routes'
import AssetSection from './AssetSection.vue'
import GameHeader from './GameHeader.vue'
import LaunchConfigSection from './LaunchConfigSection.vue'
import MatcherSection from './MatcherSection.vue'
import SessionSection from './SessionSection.vue'
import { useGameDetail } from './useGameDetail'

const route = useRoute<typeof routes>()
const id = computed(() => (route.name === 'game' ? route.params.id : ''))
const detail = useGameDetail(() => id.value)

// The section navigation (ADR 0093). Cloud backups shows only while GameCloudBackups shows its panel.
const cloud = useCloudStatus()
const sections = computed<NavSection[]>(() => [
  { id: 'nav-game-images', label: 'Images' },
  { id: 'nav-game-sessions', label: 'Sessions' },
  { id: 'nav-game-backups', label: 'Save backups' },
  ...(cloud.state.status?.status === 'active' && cloud.state.status.save_storage
    ? [{ id: 'nav-game-cloud', label: 'Cloud backups' }]
    : []),
  { id: 'nav-game-matchers', label: 'Process matchers' },
  { id: 'nav-game-launch', label: 'Launch configs' },
])
</script>

<template>
  <main class="page">
    <RouterLink class="btn btn--quiet back-link" to="library">
      <ArrowLeftIcon class="icon" />
      Library
    </RouterLink>

    <p v-if="detail.state.status === 'loading'" class="muted">Loading the game…</p>
    <section v-else-if="detail.state.status === 'missing'" class="panel">
      <h1>Game not found</h1>
      <p>This game does not exist any more. It may have been deleted.</p>
    </section>
    <p v-else-if="detail.state.game === null" class="alert" role="alert">
      The game could not be loaded. {{ detail.state.error?.message }}
      <button type="button" class="btn btn--quiet" @click="detail.reload">Try again</button>
    </p>
    <template v-else>
      <GameHeader :key="detail.state.game.id" :game="detail.state.game" @changed="detail.reload" />
      <SectionNav :sections="sections" label="Sections of the game page" />
      <div id="nav-game-images" class="nav-section">
        <AssetSection
          :key="`assets-${detail.state.game.id}`"
          :game="detail.state.game"
          @changed="detail.reload"
        />
      </div>
      <div id="nav-game-sessions" class="nav-section">
        <SessionSection :key="`sessions-${detail.state.game.id}`" :game-id="detail.state.game.id" />
      </div>
      <div id="nav-game-backups" class="nav-section">
        <BackupSection :key="`backups-${detail.state.game.id}`" :game-id="detail.state.game.id" />
      </div>
      <div id="nav-game-cloud" class="nav-section">
        <GameCloudBackups
          :key="`cloud-backups-${detail.state.game.id}`"
          :game-id="detail.state.game.id"
          :game-name="detail.state.game.name"
        />
        <GameCloudLine
          :key="`cloud-${detail.state.game.id}`"
          :game-id="detail.state.game.id"
          :game-name="detail.state.game.name"
        />
      </div>
      <div id="nav-game-matchers" class="nav-section">
        <MatcherSection
          :key="`matchers-${detail.state.game.id}`"
          :game-id="detail.state.game.id"
          :matchers="detail.state.game.matchers"
          :no-folder-reason="detail.state.game.no_folder_reason"
          @changed="detail.reload"
        />
      </div>
      <div id="nav-game-launch" class="nav-section">
        <LaunchConfigSection
          :key="`configs-${detail.state.game.id}`"
          :game-id="detail.state.game.id"
          :configs="detail.state.game.launch_configs"
          @changed="detail.reload"
        />
      </div>
    </template>
  </main>
</template>

<style scoped>
/* A wrapper holds its section and the cloud line under it; the page's gap stays between them. */
.nav-section {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
}

/* The cloud wrapper is empty while neither part shows. */
.nav-section:empty {
  display: none;
}
</style>
