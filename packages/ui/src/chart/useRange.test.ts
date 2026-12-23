// @vitest-environment node
import { computed, nextTick, ref } from 'vue'
import { describe, expect, it } from 'vitest'
import type { WeekStart } from './dates.ts'
import { useRange } from './useRange.ts'

function setup(date = '2026-12-22', week: WeekStart = 'monday') {
  const today = ref(date)
  const weekStart = ref<WeekStart>(week)
  return {
    today,
    weekStart,
    ...useRange(
      computed(() => today.value),
      weekStart,
    ),
  }
}

describe('useRange', () => {
  it('opens on the week that holds today, and follows the clock and the first day of the week', () => {
    const r = setup()
    expect(r.range.value).toEqual({ from: '2026-12-21', to: '2026-12-27' })
    expect([r.atToday.value, r.isNewest.value]).toEqual([true, true])
    r.today.value = '2026-12-28'
    expect(r.range.value.from).toBe('2026-12-28')
    r.weekStart.value = 'sunday'
    expect(r.range.value).toEqual({ from: '2026-12-27', to: '2027-01-02' })
  })

  it('steps to the range before and back to today', () => {
    const r = setup()
    r.setKind('month')
    r.step(-1)
    expect(r.range.value).toEqual({ from: '2026-11-01', to: '2026-11-30' })
    expect(r.atToday.value).toBe(false)
    r.showToday()
    expect(r.range.value.from).toBe('2026-12-01')
  })

  it('starts a custom range with the one on the screen, and keeps the last valid one', async () => {
    const r = setup()
    r.setKind('month')
    r.setKind('custom')
    expect([r.from.value, r.to.value]).toEqual(['2026-12-01', '2026-12-31'])
    r.from.value = '2027-01-05'
    await nextTick()
    expect(r.problem.value).toBe('The first date must not be after the last one.')
    expect(r.range.value.from).toBe('2026-12-01')
    r.from.value = ''
    await nextTick()
    expect(r.problem.value).toBe('Enter both dates.')
    r.from.value = '2000-01-01'
    await nextTick()
    expect(r.problem.value).toMatch(/at most 7320 days/)
    r.from.value = '2020-01-01'
    await nextTick()
    expect(r.problem.value).toBeNull()
    expect(r.range.value).toEqual({ from: '2020-01-01', to: '2026-12-31' })
  })

  it('moves a custom range by its own length, and Today makes it end today', async () => {
    const r = setup()
    r.setKind('custom')
    r.from.value = r.to.value = '2026-12-10'
    await nextTick()
    r.step(-1)
    expect(r.range.value).toEqual({ from: '2026-12-09', to: '2026-12-09' })
    r.showToday()
    expect(r.range.value).toEqual({ from: '2026-12-22', to: '2026-12-22' })
  })

  it('goes back to the week of the end of a changed custom range', async () => {
    const r = setup()
    r.setKind('custom')
    r.from.value = '2025-03-01'
    r.to.value = '2025-03-05'
    await nextTick()
    r.setKind('week')
    expect(r.range.value).toEqual({ from: '2025-03-03', to: '2025-03-09' })
  })
})
