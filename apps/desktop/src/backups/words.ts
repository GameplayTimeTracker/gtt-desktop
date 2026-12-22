// The words of the save backup UI for the codes of the core (ADR 0028). The core sends codes, and the page owns the
// text, as `transfer/words.ts` does for the imports.
import type { SnapshotsWait } from '../bindings'
import type { SnapshotSkipReason, SnapshotTrigger } from '../models'

const TRIGGERS: Record<SnapshotTrigger, string> = {
  auto: 'Automatic',
  manual: 'Manual',
  pre_restore: 'Before restore',
  cloud_restore: 'From the cloud',
}

/** The word for what made a snapshot. A trigger that this build does not know shows as it is. */
export const triggerWord = (trigger: string): string =>
  (TRIGGERS as Record<string, string>)[trigger] ?? trigger

const SKIP_REASONS: Record<SnapshotSkipReason, string> = {
  link: 'a link, which is never followed',
  special: 'not a normal file',
  invalid_path: 'its name cannot be stored on Windows',
  case_clash: 'another file has the same name in other letter case',
  unreadable: 'it could not be read',
}

/** Why the walk skipped a file, as a short phrase. A reason that this build does not know shows as it is. */
export const skipReasonWord = (reason: string): string =>
  (SKIP_REASONS as Record<string, string>)[reason] ?? reason

/** `1 file` or `3 files`. */
export const countWord = (count: number, noun: string): string =>
  `${count} ${noun}${count === 1 ? '' : 's'}`

/** Why snapshots that the save should have deleted are still there. `kept` is the user's own choice. */
const WAIT_REASONS: Record<Exclude<SnapshotsWait, 'kept'>, string> = {
  busy: 'another operation was using the save backups',
  root_unavailable: 'the backups folder is not available',
  failed: 'the delete did not work',
}

/** What a stored change of the settings did with the snapshots that the new limits no longer keep (ADR 0097). */
export function savedWords(deleted: number, waiting: number, reason: SnapshotsWait | null): string {
  const sentences = ['The settings are saved.']
  if (deleted > 0) {
    sentences.push(`${countWord(deleted, 'snapshot')} ${deleted === 1 ? 'was' : 'were'} deleted.`)
  }
  if (waiting > 0) {
    const one = waiting === 1
    const count = countWord(waiting, 'snapshot')
    if (reason === null || reason === 'kept') {
      sentences.push(
        `${count} ${one ? 'stays' : 'stay'} until the next cleanup, which deletes ${one ? 'it' : 'them'}: ` +
          'after the next snapshot, or in the daily cleanup.',
      )
    } else {
      // A reason that this build does not know still says that the snapshots wait.
      const why = (WAIT_REASONS as Record<string, string | undefined>)[reason]
      sentences.push(
        `${count} ${one ? 'is' : 'are'} not deleted yet${why ? `, because ${why}` : ''}. ` +
          `The next cleanup deletes ${one ? 'it' : 'them'}.`,
      )
    }
  }
  return sentences.join(' ')
}
