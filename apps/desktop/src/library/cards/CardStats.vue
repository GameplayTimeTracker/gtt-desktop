<script setup lang="ts">
defineProps<{ playtime: string; lastPlayed: string }>()
</script>

<!--
  Two columns of a fixed width, each a label over its value, so that they line up from card to card whatever the
  length of the values (ADR 0093). The widths fit the longest value GTT writes ("12345 h 59 m", "11 months ago").
-->
<template>
  <span class="stats">
    <span class="stats__item stats__item--playtime">
      <span class="stats__label">Playtime<span class="visually-hidden">: </span></span>
      <strong class="stats__value">{{ playtime }}</strong>
    </span>
    <span class="stats__item stats__item--last">
      <span class="stats__label">Last played<span class="visually-hidden">: </span></span>
      <strong class="stats__value">{{ lastPlayed }}</strong>
    </span>
  </span>
</template>

<style scoped>
.stats {
  display: flex;
  gap: 1rem;
}

.stats__item {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.stats__item--playtime {
  width: 7.5rem;
}

.stats__item--last {
  width: 8.5rem;
}

/* Muted text on the card gradient: its pair is in the contrast table (ADR 0017). */
.stats__label {
  color: var(--color-text-muted);
  font-size: 0.8125rem;
}

.stats__value {
  overflow: hidden;
  font-variant-numeric: tabular-nums;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
