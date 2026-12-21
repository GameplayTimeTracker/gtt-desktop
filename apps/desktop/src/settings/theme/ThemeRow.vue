<script setup lang="ts">
import { ConfirmDialog, IconButton } from '@gtt/ui/components'
import CheckIcon from '@gtt/ui/icons/check.svg?component'
import CopyIcon from '@gtt/ui/icons/copy.svg?component'
import DownloadIcon from '@gtt/ui/icons/download.svg?component'
import EyeIcon from '@gtt/ui/icons/eye.svg?component'
import PaletteIcon from '@gtt/ui/icons/palette.svg?component'
import PencilIcon from '@gtt/ui/icons/pencil.svg?component'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import XIcon from '@gtt/ui/icons/x.svg?component'
import { parseTheme, type Theme } from '@gtt/ui/theme'
import { nextTick, ref, shallowRef, useId } from 'vue'
import { commands, type ThemeSummary_Serialize as ThemeSummary } from '../../bindings'
import { toIpcError, unwrap, type IpcError } from '../../ipc'
import { useLayout } from '../../library/layout'
import PreviewDialog from '../preview/PreviewDialog.vue'
import { describeThemeError } from './errors'
import type { ThemesApi } from './useThemes'

// One theme in the picker: the radio that makes it the active theme, and what can be done with it, as icon buttons
// (ADR 0093). Built-in themes are read-only: they can be previewed, picked, duplicated and exported, nothing else
// (ADR 0017).

const props = defineProps<{
  theme: ThemeSummary
  /** The pinned theme. */
  selected: boolean
  /** The theme the editor has open. */
  editing: boolean
  themes: ThemesApi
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
  message.value = describeThemeError(failed, failure)
  error.value = failed
  // The theme may be gone: show what is there now.
  if (failed.code === 'theme.not_found') void props.themes.reload()
}

function clear(): void {
  error.value = null
  message.value = null
}

// The radio is controlled: a click does not check it. It shows the core's choice, so a refused choice leaves it as it
// was, and the new choice shows when the core has stored it.
async function pick(event: Event): Promise<void> {
  event.preventDefault()
  if (props.selected || busy.value) return
  busy.value = true
  clear()
  try {
    await props.themes.select(props.theme.id)
  } catch (thrown) {
    fail(thrown, 'The theme could not be changed.')
  } finally {
    busy.value = false
  }
}

async function duplicate(): Promise<void> {
  if (busy.value) return
  busy.value = true
  clear()
  try {
    await props.themes.duplicate(props.theme.id)
  } catch (thrown) {
    fail(thrown, 'The theme could not be duplicated.')
  } finally {
    busy.value = false
  }
}

// Rename
const draft = ref('')
const nameInput = ref<HTMLInputElement | null>(null)
const root = ref<HTMLElement | null>(null)
const renameButton = (): HTMLElement | null =>
  root.value?.querySelector<HTMLElement>('[data-action="rename"]') ?? null

async function startRename(): Promise<void> {
  clear()
  confirming.value = false
  draft.value = props.theme.name
  renaming.value = true
  await nextTick()
  nameInput.value?.focus()
  nameInput.value?.select()
}

async function stopRename(): Promise<void> {
  renaming.value = false
  clear()
  await nextTick()
  renameButton()?.focus()
}

async function saveRename(): Promise<void> {
  if (busy.value) return
  if (draft.value.trim() === props.theme.name) return stopRename()
  busy.value = true
  clear()
  try {
    await props.themes.rename(props.theme.id, draft.value)
    await stopRename()
  } catch (thrown) {
    fail(thrown, 'The theme could not be renamed.')
  } finally {
    busy.value = false
  }
}

// Delete, after the confirmation modal (ADR 0093). The modal gives the focus back to Delete when it closes.
function askDelete(): void {
  clear()
  renaming.value = false
  confirming.value = true
}

async function confirmDelete(): Promise<void> {
  if (busy.value) return
  busy.value = true
  clear()
  try {
    await props.themes.remove(props.theme.id)
  } catch (thrown) {
    fail(thrown, 'The theme could not be deleted.')
  } finally {
    busy.value = false
    confirming.value = false
  }
}

// Preview: the library drawn with this theme, in the chosen layout (ADR 0095).
const layout = useLayout()
const previewTheme = shallowRef<Readonly<Theme> | null>(null)

async function preview(): Promise<void> {
  clear()
  try {
    const profile = await unwrap(commands.themesGet(props.theme.id))
    previewTheme.value = parseTheme(profile.document).theme
  } catch (thrown) {
    fail(thrown, 'The theme could not be opened.')
  }
}
</script>

<template>
  <li ref="root" class="theme row">
    <div class="theme__line">
      <input
        :id="ids.radio"
        type="radio"
        name="gtt-theme"
        :checked="selected"
        :disabled="busy"
        :aria-describedby="theme.is_builtin ? ids.tag : undefined"
        @click="pick"
      />
      <label class="theme__name" :for="ids.radio">{{ theme.name }}</label>
      <span v-if="theme.is_builtin" :id="ids.tag" class="tag">Built-in</span>
      <span v-if="selected" class="tag">In use</span>
      <div class="theme__actions">
        <IconButton :label="`Preview “${theme.name}”`" :icon="EyeIcon" @click="preview" />
        <IconButton
          v-if="!theme.is_builtin"
          :label="`Edit “${theme.name}”`"
          :icon="PaletteIcon"
          :data-edit="theme.id"
          :disabled="editing"
          @click="emit('edit', theme.id)"
        />
        <IconButton
          :label="`Duplicate “${theme.name}”`"
          :icon="CopyIcon"
          :disabled="busy"
          @click="duplicate"
        />
        <IconButton
          v-if="!theme.is_builtin"
          :label="`Rename “${theme.name}”`"
          :icon="PencilIcon"
          data-action="rename"
          :disabled="busy"
          @click="startRename"
        />
        <IconButton
          :label="`Export “${theme.name}”`"
          :icon="DownloadIcon"
          :disabled="themes.files.busy"
          @click="themes.exportTheme(theme)"
        />
        <IconButton
          v-if="!theme.is_builtin"
          :label="`Delete “${theme.name}”`"
          :icon="TrashIcon"
          :disabled="busy"
          @click="askDelete"
        />
      </div>
    </div>

    <form
      v-if="renaming"
      class="theme__form"
      @submit.prevent="saveRename"
      @keydown.esc="stopRename"
    >
      <label class="visually-hidden" :for="ids.rename">New name of “{{ theme.name }}”</label>
      <input
        :id="ids.rename"
        ref="nameInput"
        v-model="draft"
        class="input theme__input"
        autocomplete="off"
        :aria-invalid="error !== null && error.code !== 'theme.not_found'"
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
      :title="`Delete “${theme.name}”?`"
      confirm-label="Delete theme"
      :icon="TrashIcon"
      negative
      :busy="busy"
      @confirm="confirmDelete"
      @cancel="confirming = false"
    >
      <p>
        You cannot undo this.
        <template v-if="selected">GTT then follows your system's light or dark setting.</template>
      </p>
    </ConfirmDialog>
    <PreviewDialog
      v-if="previewTheme"
      :title="`Preview of “${theme.name}”`"
      :layout="layout"
      :theme="previewTheme"
      @close="previewTheme = null"
    />

    <p v-if="message" :id="ids.error" class="alert theme__alert" role="alert">{{ message }}</p>
  </li>
</template>

<style scoped>
.theme {
  flex-direction: column;
  align-items: stretch;
}

.theme__line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem 0.75rem;
}

.theme__name {
  min-width: 0;
  font-weight: 600;
  overflow-wrap: anywhere;
}

.theme__actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.125rem;
  margin-left: auto;
}

.theme__form {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.theme__input {
  flex: 1;
  min-width: 14rem;
}

.theme__alert {
  margin: 0;
}
</style>
