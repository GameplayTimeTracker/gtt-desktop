<script setup lang="ts">
// The playtime chart of both apps (ADR 0099, ADR 0023): bars split per game, or a line for each game. An SVG that this
// template draws from the scene of scene.ts. The numbers go into SVG attributes and the colors come from the classes of
// the style block: theme tokens, and the palette's custom properties (`applyChartPalette`). There is no chart library,
// no `style` attribute and no HTML built from text.
//
// The text alternative is the caption and the table under the chart. The chart sits on a `.panel`.
import { computed, onBeforeUnmount, onMounted, ref, useId } from 'vue'
import {
  captionOf,
  formatBucket,
  formatPlaytime,
  rangeText,
  type ChartData,
  type ChartType,
} from './data.ts'
import { renderChartPng } from './png.ts'
import {
  chartScene,
  columnTitle,
  KEY_HEIGHT,
  KEY_WIDTH,
  legendKey,
  markTitle,
  type SceneMark,
} from './scene.ts'
import type { SeriesName } from './palettes.ts'
import { pathData } from './shapes.ts'

const props = defineProps<{ data: ChartData; type: ChartType }>()

const captionId = useId()
const tableCaptionId = useId()

// The chart is drawn in the width that it has on the page, so its text keeps its size on a phone.
const figure = ref<HTMLElement | null>(null)
const width = ref(720)
let observer: ResizeObserver | null = null
const follow = (found: number): void => {
  if (Math.round(found) > 0) width.value = Math.round(found)
}
onMounted(() => {
  if (!figure.value) return
  follow(figure.value.clientWidth)
  if (typeof ResizeObserver !== 'function') return
  observer = new ResizeObserver(([entry]) => follow(entry?.contentRect.width ?? 0))
  observer.observe(figure.value)
})
onBeforeUnmount(() => observer?.disconnect())

const scene = computed(() => chartScene(props.data, { type: props.type, width: width.value }))
const caption = computed(() => captionOf(props.data, scene.value.series))
const total = computed(() => scene.value.series.reduce((sum, s) => sum + s.total, 0))
const dates = computed(() => props.data.buckets.map((b) => formatBucket(b, props.data.unit)))
const bucketTotal = (bucket: number): number =>
  scene.value.series.reduce((sum, s) => sum + s.values[bucket]!, 0)

type Mark<K extends SceneMark['kind']> = Extract<SceneMark, { kind: K }>
const marksOf = <K extends SceneMark['kind']>(kind: K): Mark<K>[] =>
  scene.value.marks.filter((mark): mark is Mark<K> => mark.kind === kind)
const bars = computed(() => {
  const byBucket: Mark<'bar'>[][] = props.data.buckets.map(() => [])
  for (const bar of marksOf('bar')) byBucket[bar.bucket]!.push(bar)
  return byBucket
})
const lines = computed(() => marksOf('line'))
const markers = computed(() => marksOf('marker'))
const rules = computed(() => marksOf('rule'))
const texts = computed(() => marksOf('text'))

const seriesByName = computed(() => new Map(scene.value.series.map((s) => [s.name, s])))
const titleOf = (series: SeriesName, bucket: number): string =>
  markTitle(seriesByName.value.get(series)!, bucket, dates.value[bucket]!)

const legend = computed(() =>
  scene.value.series.map((series) => ({
    ...series,
    marks: legendKey(props.type, series.name) as Mark<'bar' | 'line' | 'marker'>[],
  })),
)
const otherNote = computed(() =>
  props.data.otherGames > 0
    ? `${props.data.otherGames} other ${props.data.otherGames === 1 ? 'game' : 'games'}`
    : 'Other games',
)

const unitHeading = computed(() => ({ day: 'Date', week: 'Week', month: 'Month' })[props.data.unit])

defineExpose({
  /** The chart as it is on the page now, as the bytes of a PNG. */
  toPng: () =>
    renderChartPng(props.data, {
      type: props.type,
      width: width.value,
      element: figure.value ?? undefined,
    }),
})
</script>

<template>
  <figure ref="figure" class="figure">
    <figcaption :id="captionId" class="figure__caption">{{ caption }}</figcaption>
    <svg
      class="chart"
      role="img"
      :aria-labelledby="captionId"
      :viewBox="`0 0 ${scene.width} ${scene.height}`"
    >
      <line
        v-for="(rule, i) in rules"
        :key="i"
        :class="rule.role"
        :x1="rule.x1"
        :y1="rule.y1"
        :x2="rule.x2"
        :y2="rule.y2"
      />

      <!-- A column for each bucket. Its tooltip is on the whole column, so a day of a few minutes can be pointed at. -->
      <g v-for="column in scene.columns" :key="column.bucket" class="column">
        <title>{{ columnTitle(scene.series, column.bucket, dates[column.bucket]!) }}</title>
        <rect
          class="hit"
          :x="column.x"
          :y="scene.plot.top"
          :width="column.width"
          :height="scene.plot.bottom - scene.plot.top"
        />
        <path
          v-for="bar in bars[column.bucket]"
          :key="bar.series"
          :class="['bar', `series-${bar.series}`, { 'bar--solid': bar.solid }]"
          :d="pathData(bar.outline)"
        >
          <title>{{ titleOf(bar.series, bar.bucket) }}</title>
        </path>
      </g>

      <path
        v-for="line in lines"
        :key="line.series"
        :class="['line', `series-${line.series}`]"
        :stroke-width="line.width"
        :d="pathData(line.outline)"
      />
      <g
        v-for="marker in markers"
        :key="`${marker.series} ${marker.bucket}`"
        :class="['marker', `series-${marker.series}`]"
      >
        <path class="marker__halo" :d="pathData(marker.outline)" />
        <path class="marker__shape" fill-rule="evenodd" :d="pathData(marker.outline)" />
      </g>
      <circle
        v-for="point in scene.points"
        :key="`${point.series} ${point.bucket}`"
        class="hit"
        :cx="point.x"
        :cy="point.y"
        :r="point.radius"
      >
        <title>{{ titleOf(point.series, point.bucket) }}</title>
      </circle>

      <text
        v-for="(text, i) in texts"
        :key="i"
        :class="['label', { 'label--today': text.role === 'today' }]"
        :x="text.x"
        :y="text.y"
        :text-anchor="text.anchor"
      >
        {{ text.text }}
      </text>
    </svg>

    <ul v-if="legend.length > 0" class="legend" aria-label="Games in the chart">
      <li v-for="entry in legend" :key="entry.name" class="legend__entry">
        <svg
          :class="['legend__key', `series-${entry.name}`]"
          :viewBox="`0 0 ${KEY_WIDTH} ${KEY_HEIGHT}`"
          aria-hidden="true"
        >
          <template v-for="mark in entry.marks" :key="mark.kind">
            <path v-if="mark.kind === 'bar'" class="bar" :d="pathData(mark.outline)" />
            <path
              v-else-if="mark.kind === 'line'"
              class="line"
              :stroke-width="mark.width"
              :d="pathData(mark.outline)"
            />
            <g v-else class="marker">
              <path class="marker__halo" :d="pathData(mark.outline)" />
              <path class="marker__shape" fill-rule="evenodd" :d="pathData(mark.outline)" />
            </g>
          </template>
        </svg>
        <span class="legend__name" :title="entry.name === 'other' ? otherNote : entry.label">{{
          entry.label
        }}</span>
        <span class="legend__time">{{ formatPlaytime(entry.total) }}</span>
      </li>
    </ul>

    <details class="figure__table">
      <summary>Show as table</summary>
      <!-- A wide table scrolls in its own box. The box takes the focus, so the keyboard can scroll it. -->
      <div class="table-scroll" role="region" :aria-labelledby="tableCaptionId" tabindex="0">
        <table class="table">
          <caption :id="tableCaptionId">
            Playtime per
            {{ data.unit
            }},
            {{ rangeText(data) }}
          </caption>
          <thead>
            <tr>
              <th scope="col">{{ unitHeading }}</th>
              <th v-for="series in scene.series" :key="series.name" scope="col">
                {{ series.label }}
              </th>
              <th scope="col">Total</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(date, bucket) in dates" :key="bucket">
              <th scope="row">{{ date }}</th>
              <td
                v-for="series in scene.series"
                :key="series.name"
                :class="{ zero: series.values[bucket] === 0 }"
              >
                {{ formatPlaytime(series.values[bucket]!) }}
              </td>
              <td :class="{ zero: bucketTotal(bucket) === 0 }">
                {{ formatPlaytime(bucketTotal(bucket)) }}
              </td>
            </tr>
          </tbody>
          <tfoot>
            <tr>
              <th scope="row">Total</th>
              <td v-for="series in scene.series" :key="series.name">
                {{ formatPlaytime(series.total) }}
              </td>
              <td>{{ formatPlaytime(total) }}</td>
            </tr>
          </tfoot>
        </table>
      </div>
    </details>
  </figure>
</template>

<style scoped>
/* The sizes and the widths here are also in scene.ts, paint.ts and png.ts, which draw the picture. chart.test.ts
   compares them. */
.figure {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
  margin: 0;
}

.figure__caption {
  font-size: 16px;
  font-weight: 600;
  line-height: 24px;
}

.chart {
  display: block;
  width: 100%;
  height: auto;
}

/* The color of each series (palettes.ts): the fill is the palette's, the edge is derived for the theme. */
.series-1 {
  --series-fill: var(--chart-1);
  --series-edge: var(--chart-edge-1);
}
.series-2 {
  --series-fill: var(--chart-2);
  --series-edge: var(--chart-edge-2);
}
.series-3 {
  --series-fill: var(--chart-3);
  --series-edge: var(--chart-edge-3);
}
.series-4 {
  --series-fill: var(--chart-4);
  --series-edge: var(--chart-edge-4);
}
.series-5 {
  --series-fill: var(--chart-5);
  --series-edge: var(--chart-edge-5);
}
.series-6 {
  --series-fill: var(--chart-6);
  --series-edge: var(--chart-edge-6);
}
.series-7 {
  --series-fill: var(--chart-7);
  --series-edge: var(--chart-edge-7);
}
.series-8 {
  --series-fill: var(--chart-8);
  --series-edge: var(--chart-edge-8);
}
.series-9 {
  --series-fill: var(--chart-9);
  --series-edge: var(--chart-edge-9);
}
.series-10 {
  --series-fill: var(--chart-10);
  --series-edge: var(--chart-edge-10);
}
.series-other {
  --series-fill: var(--chart-other);
  --series-edge: var(--chart-edge-other);
}

/* Decoration, like the border of the panel: the hours are read from the labels. */
.grid {
  stroke: var(--color-border);
  stroke-width: 1;
}

.axis {
  stroke: var(--color-text-muted);
  stroke-width: 1;
}

.bar {
  fill: var(--series-fill);
  stroke: var(--series-edge);
  stroke-width: 1;
}

.bar--solid {
  fill: var(--series-edge);
  stroke: none;
}

.line {
  fill: none;
  stroke: var(--series-edge);
  stroke-linecap: round;
  stroke-linejoin: round;
  pointer-events: none;
}

.marker {
  stroke-linejoin: round;
  pointer-events: none;
}

.marker__halo {
  fill: var(--color-surface);
  stroke: var(--color-surface);
  stroke-width: 4.5;
}

.marker__shape {
  fill: var(--series-fill);
  stroke: var(--series-edge);
  stroke-width: 1.25;
}

/* No fill, so it draws nothing, but it still takes the pointer, and the tooltip shows. */
.hit {
  fill: none;
  pointer-events: all;
}

.label {
  fill: var(--color-text-muted);
  font-size: 12px;
}

.label--today {
  fill: var(--color-text);
  font-weight: 600;
}

.legend {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(210px, 100%), 1fr));
  column-gap: 16px;
  margin: 0;
  padding: 0;
  list-style: none;
  font-size: 13px;
  line-height: 24px;
}

.legend__entry {
  display: flex;
  align-items: center;
  min-width: 0;
}

.legend__key {
  flex: none;
  width: 20px;
  height: 14px;
  margin-right: 8px;
  overflow: visible;
}

.legend__name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.legend__time {
  flex: none;
  margin-left: 8px;
  color: var(--color-text-muted);
}

.figure__table summary {
  width: fit-content;
  cursor: pointer;
}

.table-scroll {
  margin-top: 0.5rem;
  overflow-x: auto;
}

.table {
  width: 100%;
  border-collapse: collapse;
  font-size: 0.875rem;
}

.table caption {
  padding-bottom: 0.5rem;
  text-align: left;
  color: var(--color-text-muted);
}

.table th,
.table td {
  padding: 0.25rem 0.75rem;
  text-align: right;
  font-weight: 400;
}

.table td {
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

/* The names of the dates stay in sight while a wide table scrolls. */
.table th:first-child {
  position: sticky;
  left: 0;
  padding-left: 0;
  background: var(--color-surface);
  text-align: left;
  white-space: nowrap;
}

.table thead th {
  max-width: 11rem;
  border-bottom: 1px solid var(--color-text-muted);
  font-weight: 600;
  overflow-wrap: break-word;
  vertical-align: bottom;
}

.table tfoot th,
.table tfoot td {
  border-top: 1px solid var(--color-text-muted);
  font-weight: 600;
}

.table .zero {
  color: var(--color-text-muted);
}
</style>
