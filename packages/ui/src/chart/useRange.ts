// The range of a stats page (frontend.md § Stats page): a week, a month or a year that the buttons step through, or a
// range of the user's own with two dates. All of it is arithmetic on civil dates. Both apps use it.
import { computed, ref, toValue, watch, type ComputedRef, type MaybeRefOrGetter } from 'vue'
import { rangeProblem } from './data.ts'
import {
  addDays,
  countDays,
  rangeOf,
  stepAnchor,
  type CivilDate,
  type DateRange,
  type RangeKind,
  type WeekStart,
} from './dates.ts'

export type PageRangeKind = RangeKind | 'custom'

const PROBLEMS = {
  'no-date': 'Enter both dates.',
  order: 'The first date must not be after the last one.',
  'too-long': 'A range can have at most 7320 days (20 years).',
} as const

export function useRange(today: ComputedRef<CivilDate>, weekStart: MaybeRefOrGetter<WeekStart>) {
  const kind = ref<PageRangeKind>('week')
  /** A date inside the range, or `null` for the range that holds today, which follows the clock past midnight. */
  const anchor = ref<CivilDate | null>(null)
  /** The texts of the two date fields of a custom range. */
  const from = ref('')
  const to = ref('')
  /** The last custom range that the fields held and that was valid: the one on the screen. */
  const custom = ref<DateRange>({ from: today.value, to: today.value })
  /** The range that the custom fields started with. */
  let started = custom.value

  const range = computed<DateRange>(() =>
    kind.value === 'custom'
      ? custom.value
      : rangeOf(kind.value, anchor.value ?? today.value, toValue(weekStart)),
  )
  /** Why the fields give no range, as a sentence, or `null`. The chart then stays as it is. */
  const problem = computed(() => {
    const found = kind.value === 'custom' ? rangeProblem(from.value, to.value) : null
    return found === null ? null : PROBLEMS[found]
  })

  watch([from, to], () => {
    if (rangeProblem(from.value, to.value) === null) {
      custom.value = { from: from.value, to: to.value }
    }
  })

  function fill(next: DateRange): void {
    from.value = next.from
    to.value = next.to
    custom.value = next
  }

  function setKind(next: PageRangeKind): void {
    if (next === kind.value) return
    if (next === 'custom') {
      started = { ...range.value }
      fill(started)
    } else if (kind.value === 'custom') {
      // A range that was changed takes the page to its end. An unchanged one leaves the place in time as it was.
      const end = custom.value.to
      if (end !== started.to || custom.value.from !== started.from) {
        anchor.value = end >= today.value ? null : end
      }
    }
    kind.value = next
  }

  const length = (): number => countDays(range.value.from, range.value.to)

  /** A custom range moves by its own length. A step that leaves the calendar is ignored. */
  function move(days: number): void {
    const next = { from: addDays(range.value.from, days), to: addDays(range.value.to, days) }
    if (rangeProblem(next.from, next.to) === null) fill(next)
  }

  function step(direction: -1 | 1): void {
    if (kind.value === 'custom') move(direction * length())
    else anchor.value = stepAnchor(range.value, direction)
  }

  /** The range that holds today; a custom range then ends today. */
  function showToday(): void {
    if (kind.value === 'custom') fill({ from: addDays(today.value, 1 - length()), to: today.value })
    else anchor.value = null
  }

  /** There is nothing for the Today button to do. */
  const atToday = computed(() =>
    kind.value === 'custom'
      ? range.value.to === today.value
      : range.value.from <= today.value && today.value <= range.value.to,
  )
  /** The range ends today or later: there is nothing after it to step to. */
  const isNewest = computed(() => range.value.to >= today.value)

  return { kind, setKind, range, from, to, problem, step, showToday, atToday, isNewest }
}
