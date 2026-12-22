<script setup lang="ts">
// Whether the server answers, next to "Connected" (ADR 0097 § 3): a green dot, or an exclamation mark in a circle
// whose tooltip says when the last answer came. Before the first check of a start there is no mark, only "Checking…".
// Each state has its own shape and a text, so the color is not the only cue.
import { InfoTip } from '@gtt/ui/components'
import AlertCircleIcon from '@gtt/ui/icons/alert-circle.svg?component'

defineProps<{
  reachable: boolean | null
  lastAnswerAt: number | null
  checking: boolean
}>()
</script>

<template>
  <span class="mark" role="status">
    <template v-if="reachable === true">
      <span class="mark__dot" aria-hidden="true" />
      <span class="visually-hidden">The server answers.</span>
    </template>
    <InfoTip
      v-else-if="reachable === false"
      class="mark__alert"
      label="The server does not answer"
      :icon="AlertCircleIcon"
    >
      No answer from the server.
      <template v-if="lastAnswerAt !== null">
        Last answer: {{ new Date(lastAnswerAt).toLocaleString() }}.
      </template>
      <template v-else>The server has not answered yet.</template>
    </InfoTip>
    <span v-else-if="checking" class="muted">Checking…</span>
  </span>
</template>

<style scoped>
.mark {
  display: inline-flex;
  align-items: center;
}

/* The border draws the dot, so it stays when the system forces its own colors. */
.mark__dot {
  border: 0.375rem solid var(--color-button-positive);
  border-radius: 50%;
}

.mark__alert :deep(.info-tip) {
  color: var(--color-button-negative);
}
</style>
