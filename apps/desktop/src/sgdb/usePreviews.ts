// The small pictures of SteamGridDB images (ADR 0100 § 1). The page has no remote images, so the core makes each
// picture and answers with a `data:` URL. One `useSgdbPreviews()` stands for one search or one dialog: it asks only
// for the pictures that can be seen, asks for each one once, and cancels what still waits when the search changes or
// the component goes away.
//
// The core loads what was asked for last first. So the pictures that come into view together are asked for in
// reverse order: the icon of the top row goes last, and therefore loads first; the heroes come after all the icons.
import { onScopeDispose, ref, shallowReactive } from 'vue'
import { commands, type ImageKind } from '../bindings'
import { describeAssetError } from '../game/errors'
import { toIpcError, unwrap } from '../ipc'

export interface PreviewSpec {
  sgdbId: number
  kind: ImageKind
  /** One of the images to choose from. Without it, the best image of the kind. */
  assetId?: number
}

export type PreviewPicture =
  | { status: 'waiting' }
  | { status: 'ready'; url: string; width: number; height: number }
  /** SteamGridDB has no such image. */
  | { status: 'none' }
  /** It could not be loaded. A new search asks again. */
  | { status: 'failed' }

/** The only failures that the user can do something about. Every other one is just a missing picture. */
const SHOWN_ERRORS = new Set(['sgdb.no_key', 'sgdb.unauthorized'])

// A request number is never used twice, also not after a reload of the page: the core remembers cancelled ones.
let lastRequest = Date.now()

const keyOf = ({ sgdbId, kind, assetId }: PreviewSpec): string =>
  `${kind}:${sgdbId}:${assetId ?? 'best'}`

const inPageOrder = (a: Element, b: Element): number =>
  a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1

export function useSgdbPreviews() {
  const pictures = shallowReactive(new Map<string, PreviewPicture>())
  /** What to tell the user, for a missing or a refused API key. */
  const problem = ref<string | null>(null)
  const targets = new Map<Element, PreviewSpec>()
  /** The number of this search or dialog; `null` while nothing was asked for. */
  let request: number | null = null
  let disposed = false

  async function ask(spec: PreviewSpec): Promise<void> {
    const key = keyOf(spec)
    if (disposed || pictures.has(key)) return
    request ??= ++lastRequest
    const waiting: PreviewPicture = { status: 'waiting' }
    pictures.set(key, waiting)
    const { sgdbId, kind, assetId } = spec
    try {
      const answer = await unwrap(
        assetId === undefined
          ? commands.assetsSgdbPreview(request, sgdbId, kind)
          : commands.assetsSgdbChoicePreview(request, sgdbId, assetId, kind),
      )
      // A late answer of a search or a component that is gone.
      if (disposed || pictures.get(key) !== waiting) return
      if (answer.outcome === 'ready') {
        const { url, width, height } = answer
        pictures.set(key, { status: 'ready', url, width, height })
      } else if (answer.outcome === 'none') {
        pictures.set(key, { status: 'none' })
      } else {
        // The core dropped it, so it may be asked for again when it comes into view.
        pictures.delete(key)
      }
    } catch (thrown) {
      if (disposed || pictures.get(key) !== waiting) return
      pictures.set(key, { status: 'failed' })
      const error = toIpcError(thrown)
      if (SHOWN_ERRORS.has(error.code)) problem.value = describeAssetError(error, '')
    }
  }

  const observer = new IntersectionObserver((entries) => {
    const seen = entries
      .filter((entry) => entry.isIntersecting && targets.has(entry.target))
      .map((entry) => entry.target)
      .toSorted(inPageOrder)
      .map((element) => targets.get(element)!)
    const first = [
      ...seen.filter((spec) => spec.kind === 'icon'),
      ...seen.filter((spec) => spec.kind === 'hero'),
    ]
    for (const spec of first.toReversed()) void ask(spec)
  })

  /** Asks for the picture of `spec` as soon as `element` can be seen. Returns how to stop. */
  function observe(element: Element, spec: PreviewSpec): () => void {
    targets.set(element, spec)
    observer.observe(element)
    return () => {
      targets.delete(element)
      observer.unobserve(element)
    }
  }

  function cancel(): void {
    if (request === null) return
    const gone = request
    request = null
    // A cancel that fails only means that the core loads pictures that nobody shows.
    void unwrap(commands.assetsSgdbPreviewsCancel(gone)).catch(() => {})
  }

  /** For a new search: cancels what waits. The pictures that are here stay. */
  function reset(): void {
    cancel()
    problem.value = null
    for (const [key, picture] of pictures) {
      if (picture.status === 'waiting' || picture.status === 'failed') pictures.delete(key)
    }
    // An element that stays on the page is looked at again, because the observer reports only changes.
    for (const element of targets.keys()) {
      observer.unobserve(element)
      observer.observe(element)
    }
  }

  onScopeDispose(() => {
    disposed = true
    observer.disconnect()
    targets.clear()
    cancel()
  })

  return {
    problem,
    observe,
    reset,
    picture: (spec: PreviewSpec): PreviewPicture | undefined => pictures.get(keyOf(spec)),
  }
}

export type SgdbPreviews = ReturnType<typeof useSgdbPreviews>
