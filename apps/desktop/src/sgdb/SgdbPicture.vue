<script setup lang="ts">
// One small picture of a SteamGridDB image (ADR 0100 § 1). Its box has a fixed size, so a picture that arrives
// moves nothing. Until it is there, and when there is none, a placeholder shows. It asks for its picture through
// `previews`, once the box can be seen.
import GamepadIcon from '@gtt/ui/icons/gamepad.svg?component'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { ImageKind } from '../bindings'
import type { PreviewSpec, SgdbPreviews } from './usePreviews'

const props = defineProps<{
  previews: SgdbPreviews
  sgdbId: number
  kind: ImageKind
  assetId?: number
  /** What the picture shows, such as "Icon of Hades". Empty where the text around it says it. */
  label: string
  /** A tile of the image choice, which is larger than the picture in a row. */
  tile?: boolean
}>()

const spec = computed<PreviewSpec>(() => ({
  sgdbId: props.sgdbId,
  kind: props.kind,
  assetId: props.assetId,
}))
const picture = computed(() => props.previews.picture(spec.value))
const missing = computed(() =>
  picture.value?.status === 'none' || picture.value?.status === 'failed'
    ? 'no picture'
    : 'picture not loaded yet',
)

const box = ref<HTMLElement | null>(null)
let stop: (() => void) | undefined
function start(): void {
  stop?.()
  if (box.value) stop = props.previews.observe(box.value, spec.value)
}
onMounted(start)
watch(() => [props.sgdbId, props.kind, props.assetId], start)
onBeforeUnmount(() => stop?.())
</script>

<template>
  <span
    ref="box"
    class="sgdb-picture"
    :class="[`sgdb-picture--${kind}`, { 'sgdb-picture--tile': tile }]"
  >
    <img v-if="picture?.status === 'ready'" :src="picture.url" :alt="label" />
    <span
      v-else
      class="sgdb-picture__placeholder"
      :class="{ 'sgdb-picture__placeholder--none': missing === 'no picture' }"
      :role="label === '' ? undefined : 'img'"
      :aria-label="label === '' ? undefined : `${label}: ${missing}`"
    >
      <GamepadIcon class="icon" aria-hidden="true" />
    </span>
  </span>
</template>

<style scoped>
.sgdb-picture {
  display: block;
  flex: none;
  overflow: hidden;
  border-radius: var(--radius-sm);
}

.sgdb-picture--icon {
  width: 3rem;
  height: 3rem;
}

/* The banner's shape, as high as the icon. */
.sgdb-picture--hero {
  width: 9.25rem;
  height: 3rem;
}

.sgdb-picture--icon.sgdb-picture--tile {
  width: 5rem;
  height: 5rem;
}

.sgdb-picture--hero.sgdb-picture--tile {
  width: 100%;
  height: auto;
  aspect-ratio: 1920 / 620;
}

.sgdb-picture img {
  display: block;
  width: 100%;
  height: 100%;
}

.sgdb-picture--icon img {
  object-fit: contain;
}

.sgdb-picture--hero img {
  object-fit: cover;
}

/* A dashed edge while the picture may still come, a plain box with the sign when there is none. */
.sgdb-picture__placeholder {
  display: grid;
  place-items: center;
  box-sizing: border-box;
  width: 100%;
  height: 100%;
  border: 1px dashed var(--color-text-muted);
  border-radius: var(--radius-sm);
  color: var(--color-text-muted);
}

.sgdb-picture__placeholder--none {
  border-style: solid;
}
</style>
