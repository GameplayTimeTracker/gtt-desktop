import { computed, nextTick, ref, toValue, type MaybeRefOrGetter, type Ref } from 'vue'

/** How many items a long list shows before its "+" button (ADR 0093). */
export const SHORT_LIST_LIMIT = 5

/**
 * A list that shows its first `limit` items until the person asks for the rest (ADR 0093). The last item shown fades
 * out (`fadedIndex`, the class `short-list__faded`), which tells that there are more, and `ShowMoreButton` shows the
 * rest. A list of `limit` items or fewer shows in full, with no button. The list stays open once opened, also when its
 * items change.
 *
 * `list` is the list element: after `expand()` the focus moves to the first item that was hidden, because the button
 * that had it is gone.
 */
export function useShortList<T>(
  items: MaybeRefOrGetter<readonly T[]>,
  list: Ref<HTMLElement | null>,
  limit = SHORT_LIST_LIMIT,
) {
  const expanded = ref(false)
  const all = computed(() => toValue(items))
  const collapsed = computed(() => !expanded.value && all.value.length > limit)
  const visible = computed(() => (collapsed.value ? all.value.slice(0, limit) : all.value))
  const hiddenCount = computed(() => (collapsed.value ? all.value.length - limit : 0))
  /** The index of the item that fades out, or -1. */
  const fadedIndex = computed(() => (collapsed.value ? limit - 1 : -1))

  async function expand(): Promise<void> {
    expanded.value = true
    await nextTick()
    const first = list.value?.children.item(limit)
    if (first instanceof HTMLElement) {
      first.tabIndex = -1
      first.focus()
    }
  }

  return { visible, hiddenCount, fadedIndex, collapsed, expand }
}
