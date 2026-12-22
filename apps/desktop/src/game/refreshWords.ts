// What a refresh did, in words (ADR 0100). The core answers for each kind that the refresh was about.
import type { ImageOutcome, RefreshOutcome } from '../bindings'

/** One sentence for the icon, the hero image, or both with the same outcome. */
const SENTENCES: Record<ImageOutcome, { icon: string; hero: string; both: string }> = {
  updated: {
    icon: 'Updated the icon.',
    hero: 'Updated the hero image.',
    both: 'Updated the icon and the hero image.',
  },
  unchanged: {
    icon: 'The icon is already the best one.',
    hero: 'The hero image is already the best one.',
    both: 'The icon and the hero image are already the best ones.',
  },
  kept: {
    icon: 'Kept the icon that you picked.',
    hero: 'Kept the hero image that you picked.',
    both: 'Kept the icon and the hero image that you picked.',
  },
  not_found: {
    icon: 'SteamGridDB has no icon for this game.',
    hero: 'SteamGridDB has no hero image for this game.',
    both: 'SteamGridDB has no icon and no hero image for this game.',
  },
  failed: {
    icon: 'The icon could not be loaded.',
    hero: 'The hero image could not be loaded.',
    both: 'The icon and the hero image could not be loaded.',
  },
}

/** `done` is for the status line, `failed` for the alert. Either can be empty. */
export function refreshWords(outcome: RefreshOutcome): { done: string; failed: string } {
  const { icon, hero } = outcome
  const sentences: [ImageOutcome, string][] = []
  if (icon && icon === hero) {
    sentences.push([icon, SENTENCES[icon].both])
  } else {
    if (icon) sentences.push([icon, SENTENCES[icon].icon])
    if (hero) sentences.push([hero, SENTENCES[hero].hero])
  }
  const join = (failed: boolean): string =>
    sentences
      .filter(([kind]) => (kind === 'failed') === failed)
      .map(([, sentence]) => sentence)
      .join(' ')
  return {
    done: join(false) || (sentences.length === 0 ? 'Nothing changed.' : ''),
    failed: join(true),
  }
}
