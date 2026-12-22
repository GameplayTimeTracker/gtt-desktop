<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import type { ChartPalette } from '../bindings'
import PaletteEditorPanel from './palette/PaletteEditorPanel.vue'
import PaletteRow from './palette/PaletteRow.vue'
import { usePalettes } from './palette/usePalettes'

// Chart palettes (desktop.md § Chart palettes, ADR 0099): pick the palette of the charts, and make and change own
// ones. A palette is a setting of its own: a change of the theme does not change it.

const palettes = usePalettes()
const root = ref<HTMLElement | null>(null)
const editing = ref<ChartPalette | null>(null)

/** The name that the list has now, so a rename shows in the editor's title. */
const editingName = computed(
  () => palettes.state.palettes.find((p) => p.id === editing.value?.id)?.name ?? '',
)

function edit(id: string): void {
  editing.value = palettes.state.palettes.find((p) => p.id === id) ?? null
}

async function closeEditor(): Promise<void> {
  const id = editing.value?.id
  editing.value = null
  await nextTick()
  const button = [...(root.value?.querySelectorAll<HTMLElement>('[data-edit]') ?? [])].find(
    (element) => element.dataset['edit'] === id,
  )
  button?.focus()
}

// A palette that is deleted while it is open cannot be edited any more.
watch(
  () => palettes.state.palettes,
  (list) => {
    const open = editing.value
    if (open !== null && palettes.state.loaded && !list.some((p) => p.id === open.id)) {
      editing.value = null
    }
  },
)
</script>

<template>
  <section ref="root" class="panel" aria-labelledby="settings-palettes">
    <h2 id="settings-palettes">Chart palettes</h2>

    <p v-if="palettes.state.error && !palettes.state.loaded" class="alert" role="alert">
      Your chart palettes could not be loaded. {{ palettes.state.error.message }}
      <button type="button" class="btn btn--quiet" @click="palettes.reload">Try again</button>
    </p>
    <p v-else-if="!palettes.state.loaded" class="muted">Loading your chart palettes…</p>
    <template v-else>
      <p class="muted">
        The colors of the games in the playtime chart. Built-in palettes cannot be changed.
        Duplicate one to make your own.
      </p>
      <ul class="rows" aria-label="Chart palettes">
        <PaletteRow
          v-for="palette in palettes.state.palettes"
          :key="palette.id"
          :palette="palette"
          :selected="palettes.activeId() === palette.id"
          :editing="editing?.id === palette.id"
          :palettes="palettes"
          @edit="edit"
        />
      </ul>
      <PaletteEditorPanel
        v-if="editing"
        :key="editing.id"
        :palette="editing"
        :name="editingName"
        @close="closeEditor"
      />
    </template>
  </section>
</template>
