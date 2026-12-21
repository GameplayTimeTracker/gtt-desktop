<script setup lang="ts">
// The crop step of the profile picture (ADR 0087, ADR 0090 § Pictures). The core sends a PNG preview as a `data:` URL
// (never SVG markup, never a path) and the image's own size. The preview can be smaller than the image, so the frame
// lives in preview pixels and Save scales it to image pixels. The user drags the frame (mouse, touch, pen), drags its
// corner to resize it, scrolls the wheel over it, or uses the keyboard: the arrow keys move it, Shift with the arrow
// keys and + and - resize it.
import { computed, onMounted, ref } from 'vue'
import type { PictureChoice, PictureCrop } from '../bindings'
import {
  dragCorner,
  initialSquare,
  moveSquare,
  resizeSquare,
  toImageSquare,
  type Square,
} from './cropGeometry'

const props = defineProps<{ choice: PictureChoice; busy: boolean; error: string | null }>()
const emit = defineEmits<{ save: [crop: PictureCrop]; cancel: [] }>()

const ROUND = 96

const image = ref<HTMLImageElement | null>(null)
const frame = ref<HTMLElement | null>(null)
const natural = ref<{ width: number; height: number } | null>(null)
const square = ref<Square | null>(null)
const unreadable = ref(false)

function onLoad(): void {
  const el = image.value
  const width = el?.naturalWidth ?? 0
  const height = el?.naturalHeight ?? 0
  if (width < 1 || height < 1) {
    unreadable.value = true
    return
  }
  natural.value = { width, height }
  square.value = initialSquare(width, height)
  frame.value?.focus()
}

/** The step of the keyboard: about 2 % of the short side of the preview, at least one pixel. */
const step = computed(() =>
  natural.value
    ? Math.max(1, Math.round(Math.min(natural.value.width, natural.value.height) / 50))
    : 1,
)

function update(next: (s: Square, width: number, height: number) => Square): void {
  if (!natural.value || !square.value) return
  square.value = next(square.value, natural.value.width, natural.value.height)
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === '+' || event.key === '=' || event.key === '-') {
    event.preventDefault()
    event.stopPropagation()
    const sign = event.key === '-' ? -1 : 1
    update((s, w, h) => resizeSquare(s, sign * step.value, w, h))
    return
  }
  const direction: Record<string, [number, number]> = {
    ArrowLeft: [-1, 0],
    ArrowRight: [1, 0],
    ArrowUp: [0, -1],
    ArrowDown: [0, 1],
  }
  const d = direction[event.key]
  if (!d) return
  event.preventDefault()
  event.stopPropagation()
  if (event.shiftKey) {
    // Right and up grow, left and down shrink.
    update((s, w, h) => resizeSquare(s, (d[0] - d[1]) * step.value, w, h))
  } else {
    update((s, w, h) => moveSquare(s, d[0] * step.value, d[1] * step.value, w, h))
  }
}

function onWheel(event: WheelEvent): void {
  event.preventDefault()
  // Scrolling up grows the frame.
  const sign = event.deltaY < 0 ? 1 : -1
  update((s, w, h) => resizeSquare(s, sign * step.value, w, h))
}

// Dragging. The pointer moves in screen pixels; the square is in preview pixels.
let drag: { mode: 'move' | 'resize'; x: number; y: number; start: Square } | null = null

function begin(event: PointerEvent, mode: 'move' | 'resize'): void {
  if (!square.value || event.button > 0) return
  event.preventDefault()
  event.stopPropagation()
  frame.value?.focus()
  ;(event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId)
  drag = { mode, x: event.clientX, y: event.clientY, start: square.value }
}

function onMove(event: PointerEvent): void {
  if (!drag || !natural.value) return
  const shown = image.value?.getBoundingClientRect().width || natural.value.width
  const scale = natural.value.width / shown
  const dx = (event.clientX - drag.x) * scale
  const dy = (event.clientY - drag.y) * scale
  const start = drag.start
  if (drag.mode === 'move') update((_s, w, h) => moveSquare(start, dx, dy, w, h))
  // The corner follows the pointer on the longer of the two axes.
  else update((_s, w, h) => dragCorner(start, Math.max(dx, dy), w, h))
}

function end(): void {
  drag = null
}

function save(): void {
  if (!natural.value || !square.value) return
  const crop = toImageSquare(square.value, natural.value, props.choice)
  emit('save', { x: crop.x, y: crop.y, size: crop.size })
}

const percent = (value: number, whole: number): string => `${(value / whole) * 100}%`
const frameStyle = computed(() => {
  const n = natural.value
  const s = square.value
  if (!n || !s) return { display: 'none' }
  return {
    left: percent(s.x, n.width),
    top: percent(s.y, n.height),
    width: percent(s.size, n.width),
    height: percent(s.size, n.height),
  }
})
const roundStyle = computed(() => {
  const n = natural.value
  const s = square.value
  if (!n || !s) return {}
  const k = ROUND / s.size
  return {
    width: `${n.width * k}px`,
    height: `${n.height * k}px`,
    left: `${-s.x * k}px`,
    top: `${-s.y * k}px`,
  }
})
const summary = computed(() => {
  if (!natural.value || !square.value) return ''
  const crop = toImageSquare(square.value, natural.value, props.choice)
  return `Square of ${crop.size} by ${crop.size} pixels at ${crop.x}, ${crop.y}.`
})

onMounted(() => {
  // A cached image can be complete before the listener is there.
  if (image.value?.complete && image.value.naturalWidth > 0) onLoad()
})
</script>

<template>
  <section
    class="dialog crop"
    role="dialog"
    aria-labelledby="crop-title"
    aria-describedby="crop-help"
    @keydown.esc="emit('cancel')"
  >
    <h3 id="crop-title">Crop your picture</h3>
    <p id="crop-help" class="muted">
      Move the square with the mouse, your finger or the arrow keys. Make it bigger or smaller by
      dragging its corner, with the mouse wheel, with + and -, or with Shift and the arrow keys.
    </p>
    <p v-if="unreadable" class="alert" role="alert">GTT cannot show this picture.</p>
    <div class="crop__body">
      <div class="crop__stage">
        <img
          ref="image"
          class="crop__image"
          :src="choice.preview"
          alt="The picture you chose"
          draggable="false"
          @load="onLoad"
          @error="unreadable = true"
        />
        <div
          ref="frame"
          class="crop__frame crop-shade"
          :style="frameStyle"
          tabindex="0"
          role="group"
          aria-label="Crop square. The arrow keys move it. Shift and the arrow keys, or plus and minus, resize it."
          @keydown="onKeydown"
          @wheel="onWheel"
          @pointerdown="begin($event, 'move')"
          @pointermove="onMove"
          @pointerup="end"
          @pointercancel="end"
        >
          <span
            class="crop__handle"
            aria-hidden="true"
            @pointerdown="begin($event, 'resize')"
            @pointermove="onMove"
            @pointerup="end"
            @pointercancel="end"
          ></span>
        </div>
      </div>
      <div class="crop__side">
        <div class="crop__round" aria-hidden="true">
          <img
            v-if="square"
            class="crop__round-image"
            :src="choice.preview"
            alt=""
            :style="roundStyle"
          />
        </div>
        <p class="muted" role="status">{{ summary }}</p>
      </div>
    </div>
    <p v-if="error" class="alert" role="alert">{{ error }}</p>
    <div class="form-actions">
      <button type="button" class="btn" :disabled="busy || !square" @click="save">Save</button>
      <button type="button" class="btn btn--quiet" :disabled="busy" @click="emit('cancel')">
        Cancel
      </button>
    </div>
  </section>
</template>

<style scoped>
.dialog {
  padding: 1rem;
  border: 2px solid var(--color-border);
  border-radius: var(--radius-md);
}
.crop h3,
.crop p {
  margin: 0;
}
.crop__body {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  gap: 1rem;
  margin: 0.75rem 0;
}
.crop__stage {
  position: relative;
  display: inline-block;
  max-width: 100%;
  overflow: hidden;
  line-height: 0;
}
.crop__image {
  display: block;
  max-width: 100%;
  max-height: 60vh;
  user-select: none;
}
.crop__frame {
  --crop-shade-edge: 3px;
  position: absolute;
  box-sizing: border-box;
  border: 3px solid var(--color-focus-ring);
  outline: 1px solid var(--color-background);
  outline-offset: -3px;
  cursor: move;
  touch-action: none;
}
.crop__frame:focus-visible {
  outline: 3px solid var(--color-background);
  outline-offset: 1px;
}
.crop__handle {
  position: absolute;
  right: -3px;
  bottom: -3px;
  width: 1.25rem;
  height: 1.25rem;
  border: 2px solid var(--color-background);
  background: var(--color-focus-ring);
  cursor: nwse-resize;
  touch-action: none;
}
.crop__side {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}
.crop__round {
  position: relative;
  width: 96px;
  height: 96px;
  overflow: hidden;
  border: 1px solid var(--color-text-muted);
  border-radius: 50%;
}
.crop__round-image {
  position: absolute;
  max-width: none;
}
</style>
