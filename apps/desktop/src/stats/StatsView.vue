<script setup lang="ts">
import { PlaytimeChart, unitForRange, type ChartData, type ChartType } from '@gtt/ui/chart'
import { EmptyState, SegmentedControl } from '@gtt/ui/components'
import ArrowLeftIcon from '@gtt/ui/icons/arrow-left.svg?component'
import ChartIcon from '@gtt/ui/icons/chart.svg?component'
import DownloadIcon from '@gtt/ui/icons/download.svg?component'
import { computed, ref, useId, watch } from 'vue'
import { toIpcError } from '../ipc'
import { describePaletteError } from '../settings/palette/errors'
import { usePalettes } from '../settings/palette/usePalettes'
import { useGames } from '../stores'
import { useCoarseNow } from '../stores/now'
import { civilDateOf, formatRange, RANGE_KINDS } from './dates'
import { localTimeZone } from './timeZone'
import TotalsSection from './TotalsSection.vue'
import { useChartPicture } from './useChartPicture'
import { useRange, type PageRangeKind } from '@gtt/ui/chart'
import { useStats } from './useStats'
import { useWeekStart } from './weekStart'

// The stats page (frontend.md § Stats page, ADR 0022, ADR 0099): the all-time totals, and the playtime chart of one
// range, as bars or lines, split per game. The core splits the sessions at the local midnights of the webview's time
// zone and ranks the games. Nothing about the view is stored; the palette is a setting of its own.

const games = useGames()
const weekStart = useWeekStart()
const now = useCoarseNow()
const ids = { game: useId(), palette: useId(), from: useId(), to: useId(), problem: useId() }

const KIND_LABELS: Record<PageRangeKind, string> = {
  week: 'Week',
  month: 'Month',
  year: 'Year',
  custom: 'Custom',
}
const KIND_OPTIONS = ([...RANGE_KINDS, 'custom'] as const).map((value) => ({
  value,
  label: KIND_LABELS[value],
}))
const TYPE_OPTIONS = [
  { value: 'bar', label: 'Bar' },
  { value: 'line', label: 'Line' },
] as const

/** What the date is now in the user's zone. The clock ticks once a minute, so it changes soon after midnight. */
const today = computed(() => civilDateOf(now.value, localTimeZone()))
const { kind, setKind, range, from, to, problem, step, showToday, atToday, isNewest } = useRange(
  today,
  weekStart,
)
const selectedKind = computed({ get: () => kind.value, set: setKind })
const rangeText = computed(() => formatRange(range.value))
/** What the step buttons move by. */
const stepName = computed(() => (kind.value === 'custom' ? 'range' : kind.value))

const type = ref<ChartType>('bar')
const gameId = ref<string | null>(null)
const unit = computed(() => unitForRange(range.value.from, range.value.to))

const stats = useStats(() => ({
  ...range.value,
  unit: unit.value,
  weekStart: weekStart.value,
  gameId: gameId.value,
}))

// The select writes the id, and an empty text for every game.
const selectedGame = computed({
  get: () => gameId.value ?? '',
  set: (value: string) => (gameId.value = value === '' ? null : value),
})
const gameChoices = computed(() =>
  games.state.games.toSorted((a, b) => a.name.localeCompare(b.name)),
)

// A game that is gone from the library cannot stay the filter.
watch(
  () => games.state.games,
  (list) => {
    if (games.state.loaded && gameId.value !== null && !list.some((g) => g.id === gameId.value)) {
      gameId.value = null
    }
  },
)

/** The answer of the core as the chart takes it, with the names of the games from the library. */
const chartData = computed<ChartData | null>(() => {
  const daily = stats.state.daily
  if (daily === null) return null
  const { answer } = daily
  return {
    unit: answer.unit,
    buckets: answer.buckets,
    games: answer.games.map(({ game_id: id }) => ({
      id,
      name: games.byId(id)?.name ?? 'Unknown game',
    })),
    otherGames: answer.other_games,
    today: today.value,
    weekStart: daily.weekStart,
  }
})
const hasPlaytime = computed(
  () =>
    chartData.value?.buckets.some(
      (bucket) => bucket.other > 0 || bucket.values.some((ms) => ms > 0),
    ) ?? false,
)
/** The range of the answer on the screen, which can be an older one while a new one loads. */
const shownRange = computed(() =>
  stats.state.daily ? formatRange(stats.state.daily) : rangeText.value,
)

const dailyMessage = computed(() => {
  const error = stats.state.dailyError
  if (error === null) return null
  // The core's text for this code names the rule that the input broke.
  if (error.code === 'validation.invalid') return error.message
  return `The chart could not be loaded. ${error.message}`
})

// The palette of the charts, which Settings manages. `palette.ts` puts its colors on the page.
const palettes = usePalettes()
const paletteError = ref<string | null>(null)

async function choosePalette(event: Event): Promise<void> {
  const select = event.target as HTMLSelectElement
  const id = select.value
  // Controlled: the select shows what the core has stored, so a refused choice leaves it as it was.
  select.value = palettes.activeId()
  paletteError.value = null
  try {
    await palettes.select(id)
  } catch (thrown) {
    paletteError.value = describePaletteError(
      toIpcError(thrown),
      'The palette could not be changed.',
    )
  }
}

const chart = ref<InstanceType<typeof PlaytimeChart> | null>(null)
const picture = useChartPicture()

function saveImage(): void {
  const shown = stats.state.daily
  const component = chart.value
  if (shown === null || component === null) return
  void picture.save(() => component.toPng(), shown.from, shown.to)
}

// What was said about a picture is about the chart that was there.
watch([range, type, gameId], picture.clear)
</script>

<template>
  <main class="page">
    <RouterLink class="btn btn--quiet back-link" to="library">
      <ArrowLeftIcon class="icon" />
      Library
    </RouterLink>
    <h1>Stats</h1>

    <TotalsSection
      :totals="stats.state.totals"
      :error="stats.state.totalsError"
      @retry="stats.reloadTotals"
    />

    <section class="panel" aria-labelledby="stats-daily">
      <h2 id="stats-daily">Playtime per {{ chartData?.unit ?? unit }}</h2>

      <div class="controls">
        <SegmentedControl v-model="selectedKind" label="Range" :options="KIND_OPTIONS" />

        <div class="controls__move" role="group" aria-label="Move through time">
          <button type="button" class="btn btn--quiet" @click="step(-1)">
            Previous {{ stepName }}
          </button>
          <p class="controls__range" role="status">{{ rangeText }}</p>
          <button type="button" class="btn btn--quiet" :disabled="isNewest" @click="step(1)">
            Next {{ stepName }}
          </button>
          <button type="button" class="btn btn--quiet" :disabled="atToday" @click="showToday">
            Today
          </button>
        </div>
      </div>

      <div v-if="kind === 'custom'" class="dates">
        <div class="controls">
          <div class="field">
            <label class="field__label" :for="ids.from">From</label>
            <input
              :id="ids.from"
              v-model="from"
              type="date"
              class="input"
              :aria-invalid="problem !== null"
              :aria-describedby="problem ? ids.problem : undefined"
            />
          </div>
          <div class="field">
            <label class="field__label" :for="ids.to">To</label>
            <input
              :id="ids.to"
              v-model="to"
              type="date"
              class="input"
              :aria-invalid="problem !== null"
              :aria-describedby="problem ? ids.problem : undefined"
            />
          </div>
        </div>
        <p v-if="problem" :id="ids.problem" class="alert" role="alert">{{ problem }}</p>
      </div>

      <div class="controls">
        <SegmentedControl
          v-model="type"
          class="controls__type"
          label="Chart type"
          :options="TYPE_OPTIONS"
        />
        <div class="field controls__select">
          <label class="field__label" :for="ids.game">Game</label>
          <select :id="ids.game" v-model="selectedGame" class="select">
            <option value="">All games</option>
            <option v-for="game in gameChoices" :key="game.id" :value="game.id">
              {{ game.name }}
            </option>
          </select>
        </div>
        <div class="field controls__select">
          <label class="field__label" :for="ids.palette">Palette</label>
          <select
            :id="ids.palette"
            class="select"
            :value="palettes.activeId()"
            :disabled="!palettes.state.loaded"
            @change="choosePalette"
          >
            <option
              v-for="palette in palettes.state.palettes"
              :key="palette.id"
              :value="palette.id"
            >
              {{ palette.name }}
            </option>
          </select>
        </div>
        <button
          type="button"
          class="btn btn--quiet controls__save"
          :disabled="picture.state.saving || !hasPlaytime"
          @click="saveImage"
        >
          <DownloadIcon class="icon" />
          Save as image
        </button>
      </div>

      <p v-if="paletteError" class="alert" role="alert">{{ paletteError }}</p>
      <p v-else-if="palettes.state.error && !palettes.state.loaded" class="alert" role="alert">
        Your chart palettes could not be loaded. {{ palettes.state.error.message }}
        <button type="button" class="btn btn--quiet" @click="palettes.reload">Try again</button>
      </p>
      <p v-if="picture.state.error" class="alert" role="alert">{{ picture.state.error }}</p>
      <p class="muted status" role="status">{{ picture.state.notice }}</p>

      <p v-if="dailyMessage" class="alert" role="alert">
        {{ dailyMessage }}
        <button type="button" class="btn btn--quiet" @click="stats.reloadDaily">Try again</button>
      </p>
      <!-- No playtime in the range: the empty state, not an empty chart (ADR 0093). -->
      <EmptyState
        v-if="chartData && !hasPlaytime"
        :icon="ChartIcon"
        :title="`No playtime in ${shownRange}`"
      >
        Play a game, or choose another range.
      </EmptyState>
      <PlaytimeChart v-else-if="chartData" ref="chart" :data="chartData" :type="type" />
      <p v-else-if="!dailyMessage" class="muted" role="status">Loading the chart…</p>
    </section>
  </main>
</template>

<style scoped>
.controls {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  gap: 0.75rem 1.5rem;
}

/* On the line of the selects beside it, not of their labels. */
.controls__type {
  align-self: flex-end;
}

.controls__move {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.controls__range {
  min-width: 12rem;
  text-align: center;
  font-weight: 600;
}

.controls__select {
  width: 13rem;
}

.controls__save {
  margin-left: auto;
}

.dates {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

/* The status is there before it has words, so that they are announced. Empty, it takes no room of its own. */
.status:empty {
  margin-bottom: -1rem;
}
</style>
