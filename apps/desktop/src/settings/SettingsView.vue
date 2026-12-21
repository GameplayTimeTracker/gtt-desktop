<script setup lang="ts">
import { SectionNav, type NavSection } from '@gtt/ui/components'
import ArrowLeftIcon from '@gtt/ui/icons/arrow-left.svg?component'
import AppearanceSection from './AppearanceSection.vue'
import GeneralSection from './GeneralSection.vue'
import LayoutSection from './LayoutSection.vue'
import SgdbKeySection from './SgdbKeySection.vue'
import AssetsSection from './AssetsSection.vue'
import BackupRootSection from './BackupRootSection.vue'
import CloudSection from '../cloud/CloudSection.vue'
import DataSection from './DataSection.vue'
import StatsSection from './StatsSection.vue'
import UpdatesSection from './UpdatesSection.vue'

// The section navigation (ADR 0093): one link per section, in the order of the page.
const SECTIONS: readonly NavSection[] = [
  { id: 'settings-general', label: 'General' },
  { id: 'settings-appearance', label: 'Appearance' },
  { id: 'settings-layout', label: 'Layout' },
  { id: 'settings-sgdb', label: 'SteamGridDB' },
  { id: 'settings-images', label: 'Game images' },
  { id: 'settings-stats', label: 'Stats' },
  { id: 'settings-data', label: 'Data' },
  { id: 'settings-cloud', label: 'Cloud' },
  { id: 'settings-backups', label: 'Save backups' },
  { id: 'settings-updates', label: 'Updates' },
]
</script>

<!--
  The settings page. Each feature adds its own section component here, in this order: General, Appearance
  (themes), Layout, SteamGridDB, Game images, Stats, Data, Cloud, Save backups, Updates, and a link in SECTIONS. A
  section reads and writes settings through `useSettings()`.
-->
<template>
  <main class="page">
    <RouterLink class="back-link" to="library">
      <ArrowLeftIcon class="icon" />
      Library
    </RouterLink>
    <h1>Settings</h1>
    <SectionNav :sections="SECTIONS" label="Sections of Settings" />
    <div id="settings-general" class="nav-section"><GeneralSection /></div>
    <div id="settings-appearance" class="nav-section"><AppearanceSection /></div>
    <div id="settings-layout" class="nav-section"><LayoutSection /></div>
    <div id="settings-sgdb" class="nav-section"><SgdbKeySection /></div>
    <div id="settings-images" class="nav-section"><AssetsSection /></div>
    <div id="settings-stats" class="nav-section"><StatsSection /></div>
    <div id="settings-data" class="nav-section"><DataSection /></div>
    <div id="settings-cloud" class="nav-section"><CloudSection /></div>
    <div id="settings-backups" class="nav-section"><BackupRootSection /></div>
    <div id="settings-updates" class="nav-section"><UpdatesSection /></div>
  </main>
</template>

<style scoped>
.nav-section {
  display: flex;
  flex-direction: column;
}
</style>
