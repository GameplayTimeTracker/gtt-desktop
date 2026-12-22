<script setup lang="ts">
import { SectionNav, type NavSection } from '@gtt/ui/components'
import ArrowLeftIcon from '@gtt/ui/icons/arrow-left.svg?component'
import AppearanceSection from './AppearanceSection.vue'
import GeneralSection from './GeneralSection.vue'
import LayoutSection from './LayoutSection.vue'
import PalettesSection from './PalettesSection.vue'
import SgdbKeySection from './SgdbKeySection.vue'
import AssetsSection from './AssetsSection.vue'
import BackupRootSection from './BackupRootSection.vue'
import CloudSection from '../cloud/CloudSection.vue'
import DataSection from './DataSection.vue'
import StatsSection from './StatsSection.vue'
import UpdatesSection from './UpdatesSection.vue'

// The section navigation (ADR 0093): one link per section, in the order of the page.
const SECTIONS: readonly NavSection[] = [
  { id: 'nav-settings-general', label: 'General' },
  { id: 'nav-settings-appearance', label: 'Appearance' },
  { id: 'nav-settings-palettes', label: 'Chart palettes' },
  { id: 'nav-settings-layout', label: 'Layout' },
  { id: 'nav-settings-sgdb', label: 'SteamGridDB' },
  { id: 'nav-settings-images', label: 'Game images' },
  { id: 'nav-settings-stats', label: 'Stats' },
  { id: 'nav-settings-data', label: 'Data' },
  { id: 'nav-settings-cloud', label: 'Cloud' },
  { id: 'nav-settings-backups', label: 'Save backups' },
  { id: 'nav-settings-updates', label: 'Updates' },
]
</script>

<!--
  The settings page. Each feature adds its own section component here, in this order: General, Appearance
  (themes), Chart palettes, Layout, SteamGridDB, Game images, Stats, Data, Cloud, Save backups, Updates, and a link in SECTIONS. A
  section reads and writes settings through `useSettings()`.
-->
<template>
  <main class="page">
    <RouterLink class="btn btn--quiet back-link" to="library">
      <ArrowLeftIcon class="icon" />
      Library
    </RouterLink>
    <h1>Settings</h1>
    <SectionNav :sections="SECTIONS" label="Sections of Settings" />
    <div id="nav-settings-general" class="nav-section"><GeneralSection /></div>
    <div id="nav-settings-appearance" class="nav-section"><AppearanceSection /></div>
    <div id="nav-settings-palettes" class="nav-section"><PalettesSection /></div>
    <div id="nav-settings-layout" class="nav-section"><LayoutSection /></div>
    <div id="nav-settings-sgdb" class="nav-section"><SgdbKeySection /></div>
    <div id="nav-settings-images" class="nav-section"><AssetsSection /></div>
    <div id="nav-settings-stats" class="nav-section"><StatsSection /></div>
    <div id="nav-settings-data" class="nav-section"><DataSection /></div>
    <div id="nav-settings-cloud" class="nav-section"><CloudSection /></div>
    <div id="nav-settings-backups" class="nav-section"><BackupRootSection /></div>
    <div id="nav-settings-updates" class="nav-section"><UpdatesSection /></div>
  </main>
</template>

<style scoped>
/* Eleven links: with less room around each, all of them show in the width of the page. */
.page :deep(.section-nav__list) {
  gap: 0.125rem;
}

.page :deep(.section-nav__link) {
  padding: 0 0.5rem;
}

.nav-section {
  display: flex;
  flex-direction: column;
}
</style>
