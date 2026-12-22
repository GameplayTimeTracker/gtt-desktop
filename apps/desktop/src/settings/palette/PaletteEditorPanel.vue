<script setup lang="ts">
import { PaletteEditor } from '@gtt/ui/chart'
import CheckIcon from '@gtt/ui/icons/check.svg?component'
import { computed, nextTick, onMounted, ref, useId } from 'vue'
import type { ChartPalette } from '../../bindings'
import { shownTheme } from '../../theme'
import { describePaletteError } from './errors'
import { usePaletteEditor } from './usePaletteEditor'

// The editor of an own palette in Settings: the shared `PaletteEditor`, with the saving, Done and Revert.

const props = defineProps<{ palette: ChartPalette; name: string }>()
const emit = defineEmits<{ close: [] }>()

const { draft, state, edit, revert, finish } = usePaletteEditor(props.palette)
const headingId = useId()
const heading = ref<HTMLElement | null>(null)
/** A new number makes the fields anew, so that text that was not a color goes away with a revert. */
const reverts = ref(0)

const status = computed(() => {
  if (state.error) return 'Not saved.'
  if (state.saving) return 'Saving…'
  return state.unsaved ? 'Saving soon…' : 'All changes are saved.'
})

async function revertChanges(): Promise<void> {
  reverts.value += 1
  await revert()
}

async function done(): Promise<void> {
  if (await finish()) emit('close')
}

onMounted(async () => {
  await nextTick()
  heading.value?.focus()
})
</script>

<template>
  <section class="panel editor" :aria-labelledby="headingId">
    <header class="editor__header">
      <h3 :id="headingId" ref="heading" tabindex="-1">Edit “{{ name }}”</h3>
      <div class="form-actions">
        <button type="button" class="btn btn--positive" @click="done">
          <CheckIcon class="icon" />
          Done
        </button>
        <button type="button" class="btn btn--quiet" @click="revertChanges">Revert changes</button>
      </div>
    </header>
    <p class="muted" role="status">{{ status }}</p>
    <p v-if="state.error" class="alert" role="alert">
      {{ describePaletteError(state.error, 'The changes could not be saved.') }}
    </p>
    <PaletteEditor
      :key="reverts"
      :name="name"
      :colors="draft"
      :theme="shownTheme"
      @update:colors="edit"
    />
  </section>
</template>

<style scoped>
.editor {
  background: var(--color-background);
}

.editor__header {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
}
</style>
