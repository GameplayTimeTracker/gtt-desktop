<script setup lang="ts">
import type { Component } from 'vue'

// A button that shows only an icon (ADR 0093). `label` is its accessible name and the text of its tooltip, which shows
// on hover and on keyboard focus. Every other attribute and listener (`@click`, `aria-expanded`, `data-*`) goes to the
// button itself. With `href` it is a link, for a download.
defineOptions({ inheritAttrs: false })

withDefaults(
  defineProps<{
    label: string
    icon: Component
    /** `quiet` draws an edge, for an action beside other buttons. */
    variant?: 'plain' | 'quiet'
    href?: string
    download?: string
    disabled?: boolean
    type?: 'button' | 'submit'
    /** Shows the tooltip under the button, for a button at the top of the window. */
    tooltipBelow?: boolean
  }>(),
  {
    variant: 'plain',
    href: undefined,
    download: undefined,
    disabled: false,
    type: 'button',
    tooltipBelow: false,
  },
)
</script>

<template>
  <span class="has-tooltip">
    <a
      v-if="href !== undefined"
      v-bind="$attrs"
      class="icon-btn"
      :class="{ 'icon-btn--quiet': variant === 'quiet' }"
      :href="href"
      :download="download"
      :aria-label="label"
    >
      <component :is="icon" class="icon" aria-hidden="true" />
    </a>
    <button
      v-else
      v-bind="$attrs"
      class="icon-btn"
      :class="{ 'icon-btn--quiet': variant === 'quiet' }"
      :type="type"
      :disabled="disabled"
      :aria-label="label"
    >
      <component :is="icon" class="icon" aria-hidden="true" />
    </button>
    <span class="tooltip" :class="{ 'tooltip--below': tooltipBelow }" aria-hidden="true">
      {{ label }}
    </span>
  </span>
</template>
