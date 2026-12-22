<script setup lang="ts">
import {
  applyChartPalette,
  BUILTIN_PALETTES,
  DEFAULT_PALETTE,
  PaletteEditor,
  PaletteStrip,
  PlaytimeChart,
} from '@gtt/ui/chart'
import { BUILTIN_THEMES } from '@gtt/ui/theme'
import {
  ConfirmDialog,
  EmptyState,
  FileTypeIcon,
  IconButton,
  InfoTip,
  ModalDialog,
  SegmentedControl,
} from '@gtt/ui/components'
import ChartIcon from '@gtt/ui/icons/chart.svg?component'
import CloudDownloadIcon from '@gtt/ui/icons/cloud-download.svg?component'
import DownloadIcon from '@gtt/ui/icons/download.svg?component'
import EyeIcon from '@gtt/ui/icons/eye.svg?component'
import GamepadIcon from '@gtt/ui/icons/gamepad.svg?component'
import LogoIcon from '@gtt/ui/icons/logo.svg?component'
import PencilIcon from '@gtt/ui/icons/pencil.svg?component'
import PlusIcon from '@gtt/ui/icons/plus.svg?component'
import RestoreIcon from '@gtt/ui/icons/restore.svg?component'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import { onMounted, ref, type Component } from 'vue'
import { chartSamples, type ChartSample } from './chartData'

// See main.ts. Static examples only: nothing here talks to the core.
const icons = Object.entries(
  import.meta.glob<Component>('../../../../packages/ui/src/icons/*.svg', {
    query: '?component',
    import: 'default',
    eager: true,
  }),
).map(([path, component]) => ({ name: path.split('/').pop()!.replace('.svg', ''), component }))

const range = ref<'week' | 'month' | 'year'>('month')
const on = ref(true)
const off = ref(false)
const choice = ref('merge')
const dialog = ref<'none' | 'confirm' | 'modal'>('none')

// The chart with each built-in palette, as bars and as lines. `?sample=year` opens it with another range. The palette
// goes on the box of its charts here; the apps put it on the root, next to the theme.
const samples = Object.keys(chartSamples) as ChartSample[]
const asked = new URLSearchParams(window.location.search).get('sample')
const sample = ref<ChartSample>(samples.find((name) => name === asked) ?? 'month')
const paletteBoxes = ref<HTMLElement[]>([])
onMounted(() => {
  paletteBoxes.value.forEach((box, i) => applyChartPalette(BUILTIN_PALETTES[i]!.colors, box))
})
// The palette editor, with two colors alike so that the warnings show.
const theme =
  BUILTIN_THEMES[
    new URLSearchParams(window.location.search).get('scheme') === 'light' ? 'light' : 'dark'
  ]
const colors = ref([
  DEFAULT_PALETTE.colors[0]!,
  DEFAULT_PALETTE.colors[0]!,
  ...DEFAULT_PALETTE.colors.slice(2),
])
const files = [
  'profiles/slot1.sav',
  'screens/shot_001.png',
  'settings.ini',
  'logs/output.log',
  'backup.zip',
  'mystery.xyz',
]
</script>

<template>
  <main class="page gallery">
    <header class="page-header">
      <h1><LogoIcon class="icon logo" aria-hidden="true" /> Component gallery</h1>
      <div class="form-actions">
        <a class="btn btn--quiet" href="?scheme=dark">Dark</a>
        <a class="btn btn--quiet" href="?scheme=light">Light</a>
      </div>
    </header>

    <section class="panel">
      <h2>Type</h2>
      <h1>Heading 1</h1>
      <h2>Heading 2</h2>
      <h3>Heading 3</h3>
      <p>
        Body text with a <a href="#links">link inside a sentence</a> and <code>code</code>.
        <span class="muted">Muted text.</span>
      </p>
      <p class="field__hint">A hint under a field.</p>
    </section>

    <section class="panel">
      <h2>Buttons</h2>
      <div class="form-actions">
        <button type="button" class="btn">
          <PlusIcon class="icon" aria-hidden="true" />Primary
        </button>
        <button type="button" class="btn btn--quiet">Quiet</button>
        <button type="button" class="btn btn--positive">Positive</button>
        <button type="button" class="btn btn--negative">Negative</button>
        <a class="btn btn--quiet" href="#links">A link as a button</a>
      </div>
      <div class="form-actions">
        <button type="button" class="btn" disabled>Primary, disabled</button>
        <button type="button" class="btn btn--quiet" disabled>Quiet, disabled</button>
        <button type="button" class="btn btn--negative" disabled>Negative, disabled</button>
      </div>
      <div class="form-actions">
        <IconButton label="Download zip" :icon="DownloadIcon" href="#download" download="x.zip" />
        <IconButton label="Rename" :icon="PencilIcon" />
        <IconButton label="Restore" :icon="RestoreIcon" variant="quiet" />
        <IconButton label="Delete" :icon="TrashIcon" variant="quiet" />
        <IconButton label="Preview" :icon="EyeIcon" disabled />
      </div>
      <SegmentedControl
        v-model="range"
        label="Range"
        :options="[
          { value: 'week', label: 'Week' },
          { value: 'month', label: 'Month' },
          { value: 'year', label: 'Year' },
        ]"
      />
    </section>

    <section class="panel">
      <h2>Fields</h2>
      <div class="form-row">
        <label class="field">
          <span class="field__label">
            Program path
            <InfoTip label="About Program path"
              >The full path of the program that starts the game.</InfoTip
            >
          </span>
          <input class="input" value="C:\Games\LanternKeep\LanternKeep.exe" />
          <span class="field__hint">A hint under the field.</span>
        </label>
        <label class="field">
          <span class="field__label">Empty, with a placeholder</span>
          <input class="input" placeholder="Game.exe" />
        </label>
        <label class="field">
          <span class="field__label">Select</span>
          <select class="select">
            <option>Program name</option>
          </select>
        </label>
        <label class="field">
          <span class="field__label">Invalid</span>
          <input class="input" aria-invalid="true" value="not a number" />
        </label>
      </div>
      <label class="switch-row">
        <input v-model="on" type="checkbox" role="switch" class="switch" />
        <span>Upload my sessions</span>
        <span class="switch-row__hint">An on/off setting is a switch.</span>
      </label>
      <label class="switch-row">
        <input v-model="off" type="checkbox" role="switch" class="switch" />
        <span>Check for updates when GTT starts</span>
      </label>
      <label class="switch-row">
        <input type="checkbox" role="switch" class="switch" disabled />
        <span>A disabled switch</span>
      </label>
      <div class="form-actions">
        <label><input v-model="choice" type="radio" value="merge" /> Merge into my data</label>
        <label><input v-model="choice" type="radio" value="replace" /> Replace all my data</label>
      </div>
    </section>

    <section class="panel">
      <h2>Messages, rows and tags</h2>
      <p class="notice" role="status">A notice: something happened.</p>
      <p class="alert" role="alert">An alert: something failed.</p>
      <ul class="rows">
        <li v-for="file in files" :key="file" class="row">
          <FileTypeIcon :path="file" />
          <span class="row__main">{{ file }}</span>
          <span class="tag">Kept</span>
          <IconButton label="Download" :icon="DownloadIcon" />
        </li>
      </ul>
      <p>
        A name <span class="tag">In use</span> <span class="tag">Built-in</span> <span class="tag"
          >You</span
        >
      </p>
    </section>

    <section class="panel">
      <h2>Empty state</h2>
      <EmptyState :icon="GamepadIcon" title="No games yet">
        Add the program that starts a game.
        <template #action>
          <button type="button" class="btn">
            <PlusIcon class="icon" aria-hidden="true" />Add game
          </button>
        </template>
      </EmptyState>
      <EmptyState :icon="ChartIcon" title="No playtime in this range" />
    </section>

    <section class="panel">
      <h2>Stats chart</h2>
      <SegmentedControl
        v-model="sample"
        label="Range"
        :options="samples.map((name) => ({ value: name, label: name }))"
      />
      <div v-for="palette in BUILTIN_PALETTES" :key="palette.id" ref="paletteBoxes" class="charts">
        <h3>{{ palette.name }}</h3>
        <PlaytimeChart
          v-for="type in ['bar', 'line'] as const"
          :key="type"
          :data="chartSamples[sample]"
          :type="type"
          :data-testid="`chart-${palette.name}-${type}`"
        />
      </div>
    </section>

    <section class="panel">
      <h2>Chart palettes</h2>
      <PaletteStrip
        v-for="palette in BUILTIN_PALETTES"
        :key="palette.id"
        :colors="palette.colors"
      />
      <PaletteEditor name="Mine" :colors="colors" :theme="theme" @update:colors="colors = $event" />
    </section>

    <section class="panel">
      <h2>Dialogs</h2>
      <div class="form-actions">
        <button type="button" class="btn btn--quiet" @click="dialog = 'confirm'">
          Confirmation
        </button>
        <button type="button" class="btn btn--quiet" @click="dialog = 'modal'">
          Dialog with an icon
        </button>
      </div>
    </section>

    <section class="panel">
      <h2>Icons</h2>
      <ul class="icons">
        <li v-for="icon in icons" :key="icon.name">
          <component :is="icon.component" class="icon" aria-hidden="true" />
          <span>{{ icon.name }}</span>
        </li>
      </ul>
    </section>

    <ConfirmDialog
      v-if="dialog === 'confirm'"
      title="Delete “Starfall Drift”?"
      confirm-label="Delete"
      :icon="TrashIcon"
      negative
      @confirm="dialog = 'none'"
      @cancel="dialog = 'none'"
    >
      <p>GTT stops tracking it. Its past sessions stay in your history.</p>
    </ConfirmDialog>
    <ModalDialog
      v-if="dialog === 'modal'"
      title="Restore a cloud snapshot"
      :icon="CloudDownloadIcon"
      @close="dialog = 'none'"
    >
      <p>Snapshot from 19 Dec 2026, 15:30, from Steam Deck.</p>
      <template #actions>
        <button type="button" class="btn btn--quiet" @click="dialog = 'none'">Cancel</button>
        <button type="button" class="btn" @click="dialog = 'none'">Restore…</button>
      </template>
    </ModalDialog>
  </main>
</template>

<style scoped>
.charts {
  display: flex;
  flex-direction: column;
  gap: 1.5rem;
  min-width: 0;
}

.logo {
  --icon-size: 2rem;
  vertical-align: -0.3rem;
  color: var(--color-link);
}

.icons {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(7.5rem, 1fr));
  gap: 0.75rem;
  margin: 0;
  padding: 0;
  list-style: none;
}

.icons li {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.375rem;
  font-size: 0.8125rem;
  color: var(--color-text-muted);
  --icon-size: 1.75rem;
}

.icons .icon {
  color: var(--color-text);
}
</style>
