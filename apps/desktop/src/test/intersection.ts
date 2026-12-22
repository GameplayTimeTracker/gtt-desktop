// jsdom has no IntersectionObserver. This fake reports nothing by itself: a test says what can be seen with `see`.
const observers = new Set<FakeIntersectionObserver>()

class FakeIntersectionObserver {
  readonly targets = new Set<Element>()
  constructor(
    readonly callback: (entries: { target: Element; isIntersecting: boolean }[]) => void,
  ) {
    observers.add(this)
  }
  observe(target: Element): void {
    this.targets.add(target)
  }
  unobserve(target: Element): void {
    this.targets.delete(target)
  }
  disconnect(): void {
    this.targets.clear()
    observers.delete(this)
  }
}

globalThis.IntersectionObserver = FakeIntersectionObserver as unknown as typeof IntersectionObserver

/**
 * Brings the observed elements that `wanted` picks into view, each observer in one batch, as a browser does. The
 * batch is in reverse page order, so that a test also checks that the order comes from the page.
 */
export function see(wanted: (element: Element) => boolean = () => true): void {
  for (const observer of observers) {
    const entries = [...observer.targets]
      .filter(wanted)
      .toReversed()
      .map((target) => ({ target, isIntersecting: true }))
    if (entries.length > 0) observer.callback(entries)
  }
}

/** The elements that are observed now. */
export const observed = (): Element[] => [...observers].flatMap((o) => [...o.targets])
