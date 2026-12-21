<script setup lang="ts">
import { IconButton, InfoTip } from '@gtt/ui/components'
import PencilIcon from '@gtt/ui/icons/pencil.svg?component'
import StarIcon from '@gtt/ui/icons/star.svg?component'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import { ref } from 'vue'
import { commands } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import type { LaunchConfig } from '../models'
import { describeError } from './errors'
import LaunchConfigForm from './LaunchConfigForm.vue'

defineProps<{ gameId: string; configs: LaunchConfig[] }>()
const emit = defineEmits<{ changed: [] }>()

const editingId = ref<string | null>(null)
const actionError = ref<string | null>(null)

function finishEdit(): void {
  editingId.value = null
  emit('changed')
}

async function run(action: () => Promise<unknown>, failure: string): Promise<void> {
  actionError.value = null
  try {
    await action()
    emit('changed')
  } catch (thrown) {
    actionError.value = describeError(toIpcError(thrown), failure)
  }
}

const makeDefault = (config: LaunchConfig) =>
  run(
    () => unwrap(commands.launchConfigsSetDefault(config.id)),
    'The default launch config could not be changed.',
  )
const remove = (config: LaunchConfig) =>
  run(
    () => unwrap(commands.launchConfigsDelete(config.id)),
    'The launch config could not be deleted.',
  )
</script>

<template>
  <section class="panel" aria-labelledby="configs-title">
    <h2 id="configs-title">Launch configs</h2>
    <p class="intro">
      Play starts the game with the default launch config.
      <InfoTip label="About launch configs">
        A launch config is a program with its arguments, or a link that a game launcher opens. A
        program you typed here, and a link to something other than a known game launcher, start only
        after you confirm them in a system dialog.
      </InfoTip>
    </p>

    <p v-if="configs.length === 0" class="notice">This game has no launch config yet.</p>
    <ul v-else class="rows">
      <li v-for="config in configs" :key="config.id" class="row">
        <LaunchConfigForm
          v-if="editingId === config.id"
          class="row__edit"
          :game-id="gameId"
          :config="config"
          @done="finishEdit"
          @cancel="editingId = null"
        />
        <template v-else>
          <div class="row__main">
            <span class="name">
              <strong>{{ config.name }}</strong>
              <span v-if="config.is_default" class="tag default-tag">
                <StarIcon class="icon star" />
                Default
              </span>
            </span>
            <span>
              <span class="muted">{{ config.kind === 'uri' ? 'URI' : 'Program' }}: </span>
              <code>{{ config.target }}</code>
            </span>
            <span v-if="config.launch_arguments">
              <span class="muted">Arguments: </span><code>{{ config.launch_arguments }}</code>
            </span>
            <span v-if="config.working_directory">
              <span class="muted">Working directory: </span>
              <code>{{ config.working_directory }}</code>
            </span>
          </div>
          <IconButton
            v-if="!config.is_default"
            :label="`Make ${config.name} the default`"
            :icon="StarIcon"
            @click="makeDefault(config)"
          />
          <IconButton
            :label="`Edit launch config ${config.name}`"
            :icon="PencilIcon"
            @click="editingId = config.id"
          />
          <IconButton
            :label="`Delete launch config ${config.name}`"
            :icon="TrashIcon"
            @click="remove(config)"
          />
        </template>
      </li>
    </ul>
    <p v-if="actionError" class="alert" role="alert">{{ actionError }}</p>

    <h3 class="form-title">Add a launch config</h3>
    <LaunchConfigForm :game-id="gameId" @done="emit('changed')" />
  </section>
</template>

<style scoped>
.intro {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.25rem;
}

.name {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.default-tag {
  display: inline-flex;
  align-items: center;
  gap: 0.25rem;
  --icon-size: 1rem;
}

/* A filled star marks the default, so it does not rely on color. */
.star {
  fill: currentColor;
}

.form-title {
  font-size: 1.125rem;
}
</style>
