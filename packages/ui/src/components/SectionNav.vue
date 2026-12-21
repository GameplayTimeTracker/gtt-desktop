<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

// The section navigation of a long page (ADR 0093): a bar of links that stays at the top of the window while the page
// scrolls. A link scrolls to its section and moves the focus to the section's first heading; the page stays one page,
// and the address does not change. The link of the section at the top of the window is marked (`aria-current`).
// Each section is an element with the given id: a wrapper of the section, whose first heading gets the focus.
export interface NavSection {
  id: string
  label: string
}

const props = defineProps<{ sections: readonly NavSection[]; label: string }>()

const current = ref<string | null>(props.sections[0]?.id ?? null)
let observer: IntersectionObserver | null = null
const visible = new Map<string, boolean>()

function observe(): void {
  observer?.disconnect()
  visible.clear()
  // jsdom and old engines have no IntersectionObserver: the links still work, only the mark stays on the first one.
  if (typeof IntersectionObserver === 'undefined') return
  // A section counts as current while it crosses the top quarter of the window, under the bar.
  observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) visible.set(entry.target.id, entry.isIntersecting)
      const first = props.sections.find((section) => visible.get(section.id))
      if (first) current.value = first.id
    },
    { rootMargin: '-10% 0px -75% 0px' },
  )
  for (const section of props.sections) {
    const element = document.getElementById(section.id)
    if (element) observer.observe(element)
  }
}

onMounted(observe)
watch(() => props.sections.map((section) => section.id).join(' '), observe, { flush: 'post' })
onBeforeUnmount(() => observer?.disconnect())

function go(id: string): void {
  const target = document.getElementById(id)
  if (!target) return
  current.value = id
  const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? true
  target.scrollIntoView?.({ behavior: reduced ? 'auto' : 'smooth', block: 'start' })
  const heading = target.querySelector<HTMLElement>('h2, h3') ?? target
  if (!heading.hasAttribute('tabindex')) heading.tabIndex = -1
  heading.focus({ preventScroll: true })
}
</script>

<template>
  <nav class="section-nav" :aria-label="label">
    <ul class="section-nav__list">
      <li v-for="section in sections" :key="section.id">
        <a
          class="section-nav__link"
          :href="`#${section.id}`"
          :aria-current="current === section.id ? 'true' : undefined"
          @click.prevent="go(section.id)"
        >
          {{ section.label }}
        </a>
      </li>
    </ul>
  </nav>
</template>
