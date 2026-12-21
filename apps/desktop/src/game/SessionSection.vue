<script setup lang="ts">
// The sessions of a game (desktop.md § Manual sessions, ADR 0025): the form that adds a manual session, and the
// list, newest first, with the running one on top. The list shows 5 sessions until the "+" shows the rest
// (ADR 0093). An ended session can be deleted after the confirmation modal. The list loads again on the events that
// change it (`useSessions`).
import { ConfirmDialog, IconButton, ShowMoreButton, useShortList } from '@gtt/ui/components'
import TrashIcon from '@gtt/ui/icons/trash.svg?component'
import { computed, nextTick, ref } from 'vue'
import { commands } from '../bindings'
import RunningBadge from '../components/RunningBadge.vue'
import { formatDuration } from '../format'
import { toIpcError, unwrap } from '../ipc'
import type { Session } from '../models'
import { useNow } from '../stores'
import { describeError } from './errors'
import { isoText, localDateTimeFormatter } from './localTime'
import SessionForm from './SessionForm.vue'
import { useSessions } from './useSessions'

const props = defineProps<{ gameId: string }>()

const SOURCE_LABELS: Record<string, string> = {
  tracked: 'Tracked',
  manual: 'Manual',
  imported: 'Imported',
}

const list = useSessions(() => props.gameId)
const now = useNow()

const rows = computed(() => {
  const format = localDateTimeFormatter()
  return list.state.sessions.map((session: Session) => {
    const ended = session.ended_at !== null
    return {
      id: session.id,
      running: !ended,
      source: SOURCE_LABELS[session.source] ?? session.source,
      start: format(session.started_at),
      startIso: isoText(session.started_at),
      end: session.ended_at === null ? null : format(session.ended_at),
      endIso: session.ended_at === null ? null : isoText(session.ended_at),
      startedAt: session.started_at,
      /** The length of an ended session. A running one counts up with the shared clock. */
      lengthS: session.ended_at === null ? 0 : (session.ended_at - session.started_at) / 1000,
    }
  })
})
type Row = (typeof rows.value)[number]

const elapsed = (row: Row): number => Math.max(0, Math.floor((now.value - row.startedAt) / 1000))

const heading = ref<HTMLElement | null>(null)
const listElement = ref<HTMLElement | null>(null)

const short = useShortList(rows, listElement)

// Delete, after the confirmation modal.
const confirming = ref<Row | null>(null)
const deleting = ref(false)
const actionError = ref<string | null>(null)

/** The Delete button of a session, which is the way back to where the user was. */
function deleteButtonOf(id: string): HTMLElement | null {
  for (const item of listElement.value?.querySelectorAll('li[data-session-id]') ?? []) {
    if (item instanceof HTMLElement && item.dataset.sessionId === id) {
      return item.querySelector('button.icon-btn')
    }
  }
  return null
}

/** Puts the focus back on the Delete button of the session, or on the heading when that session is gone. */
async function restoreFocus(id: string): Promise<void> {
  await nextTick()
  const target = deleteButtonOf(id) ?? heading.value
  target?.focus()
}

function askDelete(row: Row): void {
  actionError.value = null
  confirming.value = row
}

async function cancelDelete(): Promise<void> {
  const row = confirming.value
  confirming.value = null
  if (row !== null) await restoreFocus(row.id)
}

async function confirmDelete(): Promise<void> {
  const row = confirming.value
  if (row === null || deleting.value) return
  deleting.value = true
  actionError.value = null
  try {
    await unwrap(commands.sessionsDelete(row.id))
    await list.reload()
  } catch (thrown) {
    const error = toIpcError(thrown)
    actionError.value = describeError(error, 'The session could not be deleted.')
    // The list was out of date: the session is gone, or it is running now.
    if (error.code === 'session.not_found' || error.code === 'session.running') await list.reload()
  } finally {
    deleting.value = false
    confirming.value = null
  }
  await restoreFocus(row.id)
}
</script>

<template>
  <section class="panel" aria-labelledby="sessions-title">
    <h2 id="sessions-title" ref="heading" tabindex="-1">Sessions</h2>
    <p>
      The playtime of a game is the total of its sessions, plus any time imported from Gameplay Time
      Tracker 2. Add time that you played while GTT was not running, or delete a session that is
      wrong. Times are in your local time zone.
    </p>

    <h3 class="part-title">Add a session</h3>
    <SessionForm :game-id="gameId" @added="list.reload" />

    <h3 class="part-title">History</h3>
    <p v-if="list.state.status === 'loading'" class="muted">Loading the sessions…</p>
    <p v-else-if="list.state.status === 'error'" class="alert" role="alert">
      {{ describeError(list.state.error!, 'The sessions could not be loaded.') }}
      <button type="button" class="btn btn--quiet" @click="list.reload">Try again</button>
    </p>
    <p v-else-if="rows.length === 0" class="notice">This game has no sessions yet.</p>
    <ul v-else ref="listElement" class="rows">
      <li
        v-for="(row, index) in short.visible.value"
        :key="row.id"
        class="row"
        :class="{ 'short-list__faded': index === short.fadedIndex.value }"
        :data-session-id="row.id"
      >
        <div class="row__main">
          <span class="session__head">
            <RunningBadge v-if="row.running" :seconds="elapsed(row)" />
            <strong v-else>{{ formatDuration(row.lengthS) }}</strong>
            <span class="tag">{{ row.source }}</span>
          </span>
          <span class="session__times">
            <span>
              <span class="muted">Start: </span>
              <time :datetime="row.startIso ?? undefined">{{ row.start }}</time>
            </span>
            <span>
              <span class="muted">End: </span>
              <time v-if="row.end !== null" :datetime="row.endIso ?? undefined">{{ row.end }}</time>
              <template v-else>Still running</template>
            </span>
          </span>
        </div>
        <IconButton
          v-if="!row.running"
          :label="`Delete session from ${row.start}`"
          :icon="TrashIcon"
          @click="askDelete(row)"
        />
      </li>
    </ul>
    <ShowMoreButton
      v-if="short.hiddenCount.value > 0"
      :hidden="short.hiddenCount.value"
      @expand="short.expand"
    />
    <p v-if="actionError" class="alert" role="alert">{{ actionError }}</p>

    <!-- Older pages load once the short list is open. -->
    <template v-if="list.state.status === 'ready' && list.state.hasMore && !short.collapsed.value">
      <p v-if="list.state.moreError" class="alert" role="alert">
        {{ describeError(list.state.moreError, 'Older sessions could not be loaded.') }}
      </p>
      <div class="form-actions">
        <button
          type="button"
          class="btn btn--quiet"
          :disabled="list.state.loadingMore"
          @click="list.loadMore"
        >
          Show older
        </button>
      </div>
    </template>

    <ConfirmDialog
      v-if="confirming"
      title="Delete this session?"
      confirm-label="Delete session"
      :icon="TrashIcon"
      negative
      :busy="deleting"
      @confirm="confirmDelete"
      @cancel="cancelDelete"
    >
      <p>
        The session from {{ confirming.start }} leaves the playtime of this game. You cannot undo
        this.
      </p>
    </ConfirmDialog>
  </section>
</template>

<style scoped>
.part-title {
  font-size: 1.125rem;
}

.session__head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem;
}

.session__times {
  display: flex;
  flex-wrap: wrap;
  gap: 0 1.5rem;
}
</style>
