// A fake of the generated `bindings` module, for tests: `vi.mock('../bindings', () => import('../test/core'))`.
// Commands are mocks that tests script. Events have real listeners, and `emit` plays an event to them.
import { DARK_THEME } from '@gtt/ui/theme'
import palettesFile from '../../../../packages/ui/src/chart/palettes.json'
import { vi, type Mock } from 'vitest'

type Handler = (event: { payload: unknown }) => void
type EventName =
  | 'assets-changed'
  | 'backup-progress'
  | 'backups-changed'
  | 'cloud-sync-changed'
  | 'core-resync'
  | 'games-changed'
  | 'palettes-changed'
  | 'privacy-changed'
  | 'profile-changed'
  | 'session-ended'
  | 'session-started'
  | 'settings-changed'
  | 'theme-changed'
  | 'update-status'

const handlers = new Map<EventName, Set<Handler>>()

function makeEvent(name: EventName) {
  return {
    listen: vi.fn<(handler: Handler) => Promise<() => void>>(async (handler) => {
      const set = handlers.get(name) ?? new Set<Handler>()
      handlers.set(name, set.add(handler))
      return () => void set.delete(handler)
    }),
  }
}

export const events = {
  assetsChanged: makeEvent('assets-changed'),
  backupProgress: makeEvent('backup-progress'),
  backupsChanged: makeEvent('backups-changed'),
  cloudSyncChanged: makeEvent('cloud-sync-changed'),
  coreResync: makeEvent('core-resync'),
  gamesChanged: makeEvent('games-changed'),
  palettesChanged: makeEvent('palettes-changed'),
  privacyChanged: makeEvent('privacy-changed'),
  profileChanged: makeEvent('profile-changed'),
  sessionEnded: makeEvent('session-ended'),
  sessionStarted: makeEvent('session-started'),
  settingsChanged: makeEvent('settings-changed'),
  themeChanged: makeEvent('theme-changed'),
  updateStatus: makeEvent('update-status'),
}

/** Plays an event to every listener, as the Tauri shell does. */
export function emit(name: EventName, payload: unknown = null): void {
  for (const handler of handlers.get(name) ?? []) handler({ payload })
}

export const listenerCount = (name: EventName): number => handlers.get(name)?.size ?? 0

const COMMAND_NAMES = [
  'gamesList',
  'gamesGet',
  'gamesAddViaPicker',
  'gamesUpdate',
  'gamesDelete',
  'launchConfigsList',
  'launchConfigsCreate',
  'launchConfigsUpdate',
  'launchConfigsDelete',
  'launchConfigsSetDefault',
  'processesList',
  'processesCreate',
  'processesUpdate',
  'processesDelete',
  'sessionsActive',
  'settingsGetAll',
  'settingsSet',
  'secretsSgdbKeyStatus',
  'secretsSgdbKeySet',
  'secretsSgdbKeyClear',
  'launcherLaunch',
  'themesList',
  'themesGet',
  'themesActive',
  'themesSetActive',
  'themesCreate',
  'themesUpdate',
  'themesDuplicate',
  'themesDelete',
  'launcherLocateViaPicker',
  'themesImportViaPicker',
  'themesExportViaPicker',
  'assetsRefresh',
  'assetsSetCustomViaPicker',
  'assetsClear',
  'assetsSgdbSearch',
  'assetsSetSgdbId',
  'assetsSgdbAvailable',
  'assetsSgdbPreview',
  'assetsSgdbChoices',
  'assetsSgdbChoicePreview',
  'assetsSgdbPreviewsCancel',
  'assetsSgdbChoose',
  'assetsUseBest',
  'statsPlaytime',
  'statsTotals',
  'statsChartSaveViaPicker',
  'palettesList',
  'palettesActive',
  'palettesSetActive',
  'palettesDuplicate',
  'palettesUpdate',
  'palettesDelete',
  'sessionsList',
  'sessionsAddManual',
  'sessionsDelete',
  'transferExportViaPicker',
  'transferImportViaPicker',
  'legacyDetect',
  'legacyImportDetected',
  'legacyImportViaPicker',
  'legacyOfferDismiss',
  'linksOpen',
  'updatesCheck',
  'backupsConfigGet',
  'backupsConfigSetSavePathViaPicker',
  'backupsConfigUpdate',
  'backupsConfigClear',
  'backupsRootGet',
  'backupsRootChangeViaPicker',
  'backupsSnapshotsList',
  'backupsSnapshotFiles',
  'backupsSnapshotCreate',
  'backupsSnapshotDelete',
  'backupsRestorePreview',
  'backupsRestore',
  'backupsConfigSetCloudSync',
  'gamesListDeleted',
  'gamesRestore',
  'gamesPurgeViaDialog',
  'cloudStatus',
  'cloudCheckConnection',
  'cloudDefaultDeviceName',
  'cloudConnectBegin',
  'cloudConnectReplace',
  'cloudConnectCancel',
  'cloudDisconnect',
  'cloudForget',
  'cloudAccountChangeUrl',
  'cloudSyncNow',
  'cloudBackfill',
  'cloudSetSessionSync',
  'cloudUploadHistory',
  'cloudGamesUnidentified',
  'cloudGameCandidates',
  'cloudUserGames',
  'cloudGameMap',
  'cloudGameMapping',
  'cloudRejections',
  'cloudSetCloudBackups',
  'cloudExistingSnapshots',
  'cloudAnswerExistingSnapshots',
  'cloudSnapshots',
  'cloudRestore',
  'cloudRestorableUserGames',
  'cloudPrivacy',
  'cloudSetPrivateSession',
  'picturesStatus',
  'picturesChooseViaPicker',
  'picturesUpload',
  'picturesRemove',
  'picturesHistory',
  'picturesPick',
] as const

export const commands = Object.fromEntries(
  COMMAND_NAMES.map((name) => [name, vi.fn<(...args: unknown[]) => Promise<unknown>>()]),
) as Record<(typeof COMMAND_NAMES)[number], Mock<(...args: unknown[]) => Promise<unknown>>>

export const ok = <T>(data: T) => ({ status: 'ok' as const, data })

/** The id of the built-in Dark theme in the core (`DARK_ID` in `crates/desktop-core/src/themes`). */
export const DARK_ID = '5b7bcba4-f908-43cd-8d70-ce26882976ea'
/** The id of the built-in Light theme in the core. */
export const LIGHT_ID = '9f7ec9f2-19fc-49cb-b2f2-73cadd70eea3'

/** What `themes_active` returns on a new install with an unknown OS scheme: System mode, showing Dark. */
export function systemDark() {
  return {
    mode: 'system' as const,
    selected_id: null,
    resolved_id: DARK_ID,
    name: 'Dark',
    color_scheme: 'dark' as const,
    document: structuredClone(DARK_THEME) as unknown,
  }
}

/** What `backups_config_update` returns when it stored the change. */
export const updated = <T>(config: T) => ({
  outcome: 'updated' as const,
  config,
  deleted: 0,
  waiting: 0,
  wait_reason: null,
})

export const fail = (code: string, message = code, details?: unknown) => ({
  status: 'error' as const,
  error: { code, message, ...(details === undefined ? {} : { details }) },
})

/**
 * Forgets every call, script and listener, then gives the quiet defaults: no games, no sessions, no settings, no
 * SGDB API key, no save backup config and no snapshot, the default backups root, System mode showing Dark with
 * the two built-in themes listed, and the default palette with the two built-in palettes listed.
 */
export function resetCore(): void {
  handlers.clear()
  for (const command of Object.values(commands)) command.mockReset()
  for (const event of Object.values(events)) event.listen.mockClear()
  commands.gamesList.mockResolvedValue(ok([]))
  commands.sessionsActive.mockResolvedValue(ok([]))
  commands.sessionsList.mockResolvedValue(ok([]))
  // No v2 data to offer: the library asks on every load, and on Linux the core always answers `null`.
  commands.legacyDetect.mockResolvedValue(ok(null))
  commands.settingsGetAll.mockResolvedValue(ok({}))
  commands.backupsConfigGet.mockResolvedValue(ok(null))
  commands.backupsSnapshotsList.mockResolvedValue(ok([]))
  commands.backupsRootGet.mockResolvedValue(
    ok({ path: '<data>/backups', is_default: true, available: true }),
  )
  commands.gamesListDeleted.mockResolvedValue(ok([]))
  commands.cloudStatus.mockResolvedValue(ok(null))
  // As the core: the check answers with the status.
  commands.cloudCheckConnection.mockImplementation(() => commands.cloudStatus())
  commands.cloudDefaultDeviceName.mockResolvedValue('Gaming PC')
  commands.cloudGamesUnidentified.mockResolvedValue(ok([]))
  commands.cloudRejections.mockResolvedValue(ok([]))
  commands.cloudGameMapping.mockResolvedValue(ok(null))
  commands.cloudRestorableUserGames.mockResolvedValue(ok([]))
  commands.cloudPrivacy.mockResolvedValue(
    ok({
      available: false,
      private_now: false,
      private_session_on: false,
      default_visibility: null,
      until: null,
      pending: false,
    }),
  )
  commands.picturesStatus.mockResolvedValue(
    ok({ available: false, picture_file: null, pending: false, updated_at: null }),
  )
  commands.picturesHistory.mockResolvedValue(ok([]))
  commands.cloudConnectCancel.mockResolvedValue(undefined)
  commands.secretsSgdbKeyStatus.mockResolvedValue(ok({ set: false, storage: null }))
  commands.assetsSgdbAvailable.mockResolvedValue(ok({ key: false, proxy: false }))
  commands.assetsSgdbPreview.mockResolvedValue(ok({ outcome: 'none' }))
  commands.assetsSgdbChoicePreview.mockResolvedValue(ok({ outcome: 'none' }))
  commands.assetsSgdbPreviewsCancel.mockResolvedValue(ok(null))
  commands.themesActive.mockResolvedValue(ok(systemDark()))
  commands.themesList.mockResolvedValue(ok(builtinThemes()))
  const palettes = builtinPalettes()
  commands.palettesList.mockResolvedValue(ok(palettes))
  commands.palettesActive.mockResolvedValue(ok({ selected_id: null, palette: palettes[0] }))
}

/** What `themes_list` returns on a new install: the two built-in themes. */
export function builtinThemes() {
  const builtin = { is_builtin: true, created_at: 1_700_000_000_000, updated_at: null }
  return [
    { ...builtin, id: DARK_ID, name: 'Dark', color_scheme: 'dark' as const },
    { ...builtin, id: LIGHT_ID, name: 'Light', color_scheme: 'light' as const },
  ]
}

/** What `palettes_list` returns on a new install: the built-in palettes, the default one first. */
export function builtinPalettes() {
  return palettesFile.palettes.map((palette) => ({
    ...palette,
    is_builtin: true,
    created_at: 1_700_000_000_000,
    updated_at: 1_700_000_000_000,
  }))
}
