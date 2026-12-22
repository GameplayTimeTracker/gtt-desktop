// "Save as image" (ADR 0099 § 5): the chart draws itself as a PNG, and the core asks where to save it.
import { ChartPictureError } from '@gtt/ui/chart'
import { reactive } from 'vue'
import { commands } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import type { CivilDate } from './dates'

export function useChartPicture() {
  const state = reactive({
    saving: false,
    notice: null as string | null,
    error: null as string | null,
  })

  function clear(): void {
    state.notice = null
    state.error = null
  }

  /** `png` draws the chart of the range from `from` to `to`. A cancelled dialog says nothing. */
  async function save(
    png: () => Promise<Uint8Array>,
    from: CivilDate,
    to: CivilDate,
  ): Promise<void> {
    if (state.saving) return
    state.saving = true
    clear()
    try {
      const bytes = await png()
      const outcome = await unwrap(
        commands.statsChartSaveViaPicker(bytes, {
          headers: { 'gtt-chart-from': from, 'gtt-chart-to': to },
        }),
      )
      if (outcome === 'saved') state.notice = 'The picture was saved.'
    } catch (thrown) {
      if (thrown instanceof ChartPictureError) {
        console.error('Cannot draw the picture of the chart', thrown)
        state.error = 'The picture of the chart could not be made. Try again.'
      } else {
        state.error = `The picture could not be saved. ${toIpcError(thrown).message}`
      }
    } finally {
      state.saving = false
    }
  }

  return { state, save, clear }
}
