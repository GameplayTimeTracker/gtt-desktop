<script setup lang="ts">
import { PaletteStrip } from '@gtt/ui/chart'
import { ConfirmDialog, IconButton } from '@gtt/ui/components'
import CheckIcon from '@gtt/ui/icons/check.svg?component'
import CopyIcon from '@gtt/ui/icons/copy.svg?component'
import PaletteIcon from '@gtt/ui/icons/palette.svg?component'
import PencilIcon from '@gtt/ui/icons/pencil.svg?component'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import XIcon from '@gtt/ui/icons/x.svg?component'
import { nextTick, ref, useId } from 'vue'
import type { ChartPalette } from '../../bindings'
import { toIpcError, type IpcError } from '../../ipc'
import { describePaletteError } from './errors'
import type { PalettesApi } from './usePalettes'

// One palette in Settings: the radio that makes it the palette of the charts, its colors, and what can be done with
// it. Built-in palettes are read-only: they can be picked and duplicated, nothing else.

const props = defineProps<{
  palette: ChartPalette
  selected: boolean
  /** The palette that the editor has open. */
  editing: boolean
  palettes: PalettesApi
}>()
const emit = defineEmits<{ edit: [id: string] }>()

const ids = { radio: useId(), tag: useId(), rename: useId(), error: useId() }

const busy = ref(false)
const error = ref<IpcError | null>(null)
const message = ref<string | null>(null)
const renaming = ref(false)
const confirming = ref(false)

function fail(thrown: unknown, failure: string): void {
  const failed = toIpcError(thrown)
  message.value = describePaletteError(failed, failure)
  error.value = failed
  // The palette may be gone: show what is there now.
  if (failed.code === 'palette.not_found') void props.palettes.reload()
}

function clear(): void {
  error.value = null
  message.value = null
}

async function run(action: () => Promise<unknown>, failure: string): Promise<void> {
  if (busy.value) return
  busy.value = true
  clear()
  try {
    await action()
  } catch (thrown) {
    fail(thrown, failure)
  } finally {
    busy.value = false
  }
}

// The radio is controlled: a click does not check it. It shows the core's choice, so a refused choice leaves it as it
// was, and the new choice shows when the core has stored it.
function pick(event: Event): void {
  event.preventDefault()
  if (props.selected) return
  void run(() => props.palettes.select(props.palette.id), 'The palette could not be changed.')
}

const duplicate = (): Promise<void> =>
  run(() => props.palettes.duplicate(props.palette.id), 'The palette could not be duplicated.')

// Rename
const draft = ref('')
const nameInput = ref<HTMLInputElement | null>(null)
const root = ref<HTMLElement | null>(null)

async function startRename(): Promise<void> {
  clear()
  draft.value = props.palette.name
  renaming.value = true
  await nextTick()
  nameInput.value?.focus()
  nameInput.value?.select()
}

async function stopRename(): Promise<void> {
  renaming.value = false
  clear()
  await nextTick()
  root.value?.querySelector<HTMLElement>('[data-action="rename"]')?.focus()
}

async function saveRename(): Promise<void> {
  if (draft.value.trim() === props.palette.name) return stopRename()
  await run(async () => {
    await props.palettes.rename(props.palette.id, draft.value)
    await stopRename()
  }, 'The palette could not be renamed.')
}

// Delete, after the confirmation modal (ADR 0093).
function askDelete(): void {
  clear()
  renaming.value = false
  confirming.value = true
}

async function confirmDelete(): Promise<void> {
  await run(() => props.palettes.remove(props.palette.id), 'The palette could not be deleted.')
  confirming.value = false
}
</script>

<template>
  <li ref="root" class="palette row">
    <div class="palette__line">
      <input
        :id="ids.radio"
        type="radio"
        name="gtt-palette"
        :checked="selected"
        :disabled="busy"
        :aria-describedby="palette.is_builtin ? ids.tag : undefined"
        @click="pick"
      />
      <label class="palette__name" :for="ids.radio">{{ palette.name }}</label>
      <span v-if="palette.is_builtin" :id="ids.tag" class="tag">Built-in</span>
      <span v-if="selected" class="tag">In use</span>
      <div class="palette__actions">
        <IconButton
          v-if="!palette.is_builtin"
          :label="`Edit “${palette.name}”`"
          :icon="PaletteIcon"
          :data-edit="palette.id"
          :disabled="editing"
          @click="emit('edit', palette.id)"
        />
        <IconButton
          :label="`Duplicate “${palette.name}”`"
          :icon="CopyIcon"
          :disabled="busy"
          @click="duplicate"
        />
        <IconButton
          v-if="!palette.is_builtin"
          :label="`Rename “${palette.name}”`"
          :icon="PencilIcon"
          data-action="rename"
          :disabled="busy"
          @click="startRename"
        />
        <IconButton
          v-if="!palette.is_builtin"
          :label="`Delete “${palette.name}”`"
          :icon="TrashIcon"
          :disabled="busy"
          @click="askDelete"
        />
      </div>
    </div>
    <PaletteStrip class="palette__strip" :colors="palette.colors" />

    <form
      v-if="renaming"
      class="palette__form"
      @submit.prevent="saveRename"
      @keydown.esc="stopRename"
    >
      <label class="visually-hidden" :for="ids.rename">New name of “{{ palette.name }}”</label>
      <input
        :id="ids.rename"
        ref="nameInput"
        v-model="draft"
        class="input palette__input"
        autocomplete="off"
        :aria-invalid="error !== null && error.code !== 'palette.not_found'"
        :aria-describedby="message ? ids.error : undefined"
      />
      <button type="submit" class="btn btn--positive" :disabled="busy">
        <CheckIcon class="icon" />
        Save
      </button>
      <button type="button" class="btn btn--quiet" @click="stopRename">
        <XIcon class="icon" />
        Cancel
      </button>
    </form>

    <ConfirmDialog
      v-if="confirming"
      :title="`Delete “${palette.name}”?`"
      confirm-label="Delete palette"
      :icon="TrashIcon"
      negative
      :busy="busy"
      @confirm="confirmDelete"
      @cancel="confirming = false"
    >
      <p>
        You cannot undo this.
        <template v-if="selected">
          It is the palette in use. The charts then use the default palette, Pastel.
        </template>
      </p>
    </ConfirmDialog>

    <p v-if="message" :id="ids.error" class="alert palette__alert" role="alert">{{ message }}</p>
  </li>
</template>

<style scoped>
.palette {
  flex-direction: column;
  align-items: stretch;
  gap: 0.25rem;
}

.palette__line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem 0.75rem;
}

.palette__name {
  min-width: 0;
  font-weight: 600;
  overflow-wrap: anywhere;
}

.palette__actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.125rem;
  margin-left: auto;
}

/* Under the name, past the radio. */
.palette__strip {
  margin: 0 0 0.25rem 1.75rem;
}

.palette__form {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.palette__input {
  flex: 1;
  min-width: 14rem;
}

.palette__alert {
  margin: 0;
}
</style>
