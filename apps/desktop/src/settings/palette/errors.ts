import type { IpcError } from '../../ipc'

/**
 * What to tell the user when a palette action failed. The code decides the text. Any other error gets `failure` and
 * the core's message, which for `validation.invalid` names the rule that the name or a color broke.
 */
export function describePaletteError(error: IpcError, failure: string): string {
  switch (error.code) {
    case 'palette.conflict':
      return 'A palette with this name exists already. Choose another name.'
    case 'palette.read_only':
      return 'Built-in palettes cannot be changed. Duplicate it to make a copy that you can change.'
    case 'palette.not_found':
      return 'This palette no longer exists. It may have been deleted.'
    default:
      return `${failure} ${error.message}`
  }
}
