<script setup lang="ts">
import { IconButton, InfoTip } from '@gtt/ui/components'
import PencilIcon from '@gtt/ui/icons/pencil.svg?component'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import { ref } from 'vue'
import { commands } from '../bindings'
import { toIpcError, unwrap } from '../ipc'
import type { Matcher, NoFolderReason } from '../models'
import { describeError } from './errors'
import MatcherForm from './MatcherForm.vue'
import { MATCHER_KINDS, NO_FOLDER_MESSAGES, matcherKindLabel } from './matcherKinds'

defineProps<{ gameId: string; matchers: Matcher[]; noFolderReason: NoFolderReason | null }>()
const emit = defineEmits<{ changed: [] }>()

const editingId = ref<string | null>(null)
const actionError = ref<string | null>(null)

function finishEdit(): void {
  editingId.value = null
  emit('changed')
}

async function remove(matcher: Matcher): Promise<void> {
  actionError.value = null
  try {
    await unwrap(commands.processesDelete(matcher.id))
    emit('changed')
  } catch (thrown) {
    actionError.value = describeError(
      toIpcError(thrown),
      'The process matcher could not be deleted.',
    )
  }
}
</script>

<template>
  <section class="panel" aria-labelledby="matchers-title">
    <h2 id="matchers-title">Process matchers</h2>
    <!-- Short help, with the details behind the (i) icons (ADR 0093). -->
    <p class="intro">
      GTT tracks the game while a program on your PC matches one of these rules.
      <InfoTip label="Which rule wins">
        The most exact rule wins. If a program matches a Program path rule, only those games count
        it. If not, the game with the deepest matching Program folder counts it. Only a program that
        matches neither is counted by name or command line. On Linux, Windows games that run through
        Wine or Proton match by their .exe file, as on Windows.
      </InfoTip>
    </p>
    <p v-if="noFolderReason" class="notice">{{ NO_FOLDER_MESSAGES[noFolderReason] }}</p>

    <p v-if="matchers.length === 0" class="notice">
      This game has no process matcher, so GTT does not track it. Add one below.
    </p>
    <ul v-else class="rows">
      <li v-for="matcher in matchers" :key="matcher.id" class="row">
        <MatcherForm
          v-if="editingId === matcher.id"
          class="row__edit"
          :game-id="gameId"
          :matcher="matcher"
          @done="finishEdit"
          @cancel="editingId = null"
        />
        <template v-else>
          <div class="matcher">
            <span class="matcher__kind">
              <span class="tag">{{ matcherKindLabel(matcher.kind) }}</span>
              <InfoTip :label="`About ${matcherKindLabel(matcher.kind)}`">
                {{ MATCHER_KINDS[matcher.kind].help }}
              </InfoTip>
            </span>
            <code class="matcher__value">{{ matcher.value }}</code>
          </div>
          <IconButton
            :label="`Edit matcher ${matcher.value}`"
            :icon="PencilIcon"
            @click="editingId = matcher.id"
          />
          <IconButton
            :label="`Delete matcher ${matcher.value}`"
            :icon="TrashIcon"
            @click="remove(matcher)"
          />
        </template>
      </li>
    </ul>
    <p v-if="actionError" class="alert" role="alert">{{ actionError }}</p>

    <h3 class="form-title">Add a matcher</h3>
    <MatcherForm :game-id="gameId" @done="emit('changed')" />
  </section>
</template>

<style scoped>
.intro {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.25rem;
}

/* The kind, its (i) and the value on one line; the value wraps under them when it is long. */
.matcher {
  display: flex;
  flex: 1;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.25rem 0.75rem;
  min-width: 0;
}

.matcher__kind {
  display: inline-flex;
  align-items: center;
  gap: 0.125rem;
}

.matcher__value {
  overflow-wrap: anywhere;
}

.form-title {
  font-size: 1.125rem;
}
</style>
