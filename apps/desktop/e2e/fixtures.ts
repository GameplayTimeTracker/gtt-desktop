// The data of the screenshot tests (ADR 0092): invented games, placeholder art, sessions, save backups and a cloud
// account. Every name is made up, and the pictures are generated gradients, so no real game art is in the repository.
// The clock is fixed, so the dates and the "last played" texts never change.
import { readFileSync } from 'node:fs'
import type { FakeCore } from './fake-core'
import { pngUrl } from './png'

const read = (path: string): unknown =>
  JSON.parse(readFileSync(new URL(`../../../packages/ui/src/${path}`, import.meta.url), 'utf8'))
export const DARK_DOC = read('theme/builtin/dark.json')
export const LIGHT_DOC = read('theme/builtin/light.json')
const PALETTES = read('chart/palettes.json') as {
  default: string
  palettes: { id: string; name: string; colors: string[] }[]
}
export const DARK_ID = '5b7bcba4-f908-43cd-8d70-ce26882976ea'
export const LIGHT_ID = '9f7ec9f2-19fc-49cb-b2f2-73cadd70eea3'
const CUSTOM_ID = '0e1f8a52-7f6b-4c55-9a43-2d8f0c6f1a11'

/** Saturday 2026-12-19 18:30 in Budapest, so the week chart has six days. */
export const NOW = Date.UTC(2026, 11, 19, 17, 30)
const H = 3600 * 1000
const D = 24 * H

const palettes = PALETTES.palettes.map((palette) => ({
  ...palette,
  is_builtin: true,
  created_at: NOW - 90 * D,
  updated_at: NOW - 90 * D,
}))
/** A palette of the user. Two of its colors are alike and one is dark, so that the editor has warnings. */
const ownPalette = {
  ...palettes[0]!,
  id: '0e1f8a52-7f6b-4c55-9a43-2d8f0c6f1a12',
  name: 'Harbor',
  colors: palettes[0]!.colors.map((color, i) =>
    i === 1 ? '#69BFFD' : i === 6 ? '#2A2D3A' : color,
  ),
  is_builtin: false,
}

// name, hue for the art, hours played, has icon, has hero, days since last played (null: never)
const GAMES: readonly (readonly [string, number, number, boolean, boolean, number | null])[] = [
  ['Lantern Keep', 32, 142.5, true, true, 0],
  ['Starfall Drift', 215, 88.2, true, true, 1],
  ['Copper Hollow', 18, 61.0, true, true, 3],
  ['Neon Tidewalker', 290, 47.7, true, true, 6],
  ['The Quiet Orchard', 110, 23.4, true, false, 12],
  ['Ironvale Tactics', 0, 12.1, true, true, 30],
  ['Mosswick', 140, 5.3, false, false, 45],
  ['Echoes of Varn', 260, 0.9, true, true, 90],
  ['Paper Comet', 190, 0, false, false, null],
  // More than the ten games that a chart names, so that "Other games" shows.
  ['Salt and Signal', 340, 4.1, true, true, 50],
  ['Ferry to Nowhere', 65, 3.2, false, true, 60],
  ['Glasswing', 165, 2.4, true, false, 70],
  ['Orbit Gardeners', 235, 1.8, false, false, 80],
]

const slug = (name: string): string =>
  name
    .toLowerCase()
    .replace(/[^a-z]+/g, '-')
    .replace(/^-|-$/g, '')
interface Art {
  kind: 'icon' | 'hero' | 'avatar'
  hue: number
  name: string
}
/** The placeholder pictures by file name. */
export const art: Record<string, Art> = {}

export const games = GAMES.map(([name, hue, hours, icon, hero, days], i) => {
  const id = `00000000-0000-4000-8000-${String(i + 1).padStart(12, '0')}`
  const s = slug(name)
  const iconFile = icon ? `<data>/images/${s}/icon.${(1000 + i).toString(16)}.png` : null
  const heroFile = hero ? `<data>/images/${s}/hero.${(2000 + i).toString(16)}.png` : null
  if (iconFile) art[iconFile.split('/').pop()!] = { kind: 'icon', hue, name }
  if (heroFile) art[heroFile.split('/').pop()!] = { kind: 'hero', hue, name }
  return {
    id,
    name,
    total_seconds: Math.round(hours * 3600),
    last_played_at: days === null ? null : NOW - days * D - 2 * H,
    created_at: NOW - (200 - i * 10) * D,
    sgdb_id: icon ? 5_000_000 + i : null,
    icon_file: iconFile,
    hero_file: heroFile,
  }
})
art['avatar.3fa9c2d1.png'] = { kind: 'avatar', hue: 200, name: 'Pixel Nomad' }

const first = games[0]!
type Game = (typeof games)[number]
const exe = (g: Game): string =>
  `C:\\Games\\${g.name.replace(/ /g, '')}\\${g.name.replace(/ /g, '')}.exe`

function detailOf(g: Game, i: number) {
  const base: Record<string, unknown> & {
    launch_configs: Record<string, unknown>[]
    matchers: Record<string, unknown>[]
  } = {
    ...g,
    icon_origin: { picked: false, sgdb_asset_id: g.icon_file ? 7_000_000 : null },
    // The user picked the hero image of the first game.
    hero_origin: { picked: i === 0, sgdb_asset_id: g.hero_file ? 7_100_000 : null },
    launch_configs: [
      {
        id: `lc-${i}-1`,
        game_id: g.id,
        name: 'Default',
        kind: 'executable',
        target: exe(g),
        launch_arguments: null,
        working_directory: exe(g).replace(/\\[^\\]+$/, ''),
        is_default: true,
      },
    ],
    matchers: [
      { id: `m-${i}-1`, game_id: g.id, kind: 'exe_name', value: exe(g).split('\\').pop() },
    ],
    no_folder_reason: null,
  }
  if (i === 0) {
    base.launch_configs.push({
      id: 'lc-0-2',
      game_id: g.id,
      name: 'Through the launcher',
      kind: 'uri',
      target: 'launcher://rungame/104900',
      launch_arguments: null,
      working_directory: null,
      is_default: false,
    })
    base.matchers.push({
      id: 'm-0-2',
      game_id: g.id,
      kind: 'exe_folder',
      value: 'C:\\Games\\LanternKeep',
    })
    base.matchers.push({
      id: 'm-0-3',
      game_id: g.id,
      kind: 'cmdline_contains',
      value: '--profile=main',
    })
  }
  if (i === 6) base.no_folder_reason = 'uri_launch'
  return base
}
export const details = Object.fromEntries(games.map((g, i) => [g.id, detailOf(g, i)]))

function sessionsOf(g: Game, i: number) {
  if (g.last_played_at === null) return []
  const out = []
  const count = i === 0 ? 14 : Math.max(1, 6 - i)
  for (let k = 0; k < count; k++) {
    const start = g.last_played_at - k * 1.7 * D - (k % 3) * H
    const len = (35 + ((k * 37 + i * 11) % 160)) * 60 * 1000
    out.push({
      id: `s-${i}-${k}`,
      game_id: g.id,
      started_at: start - len,
      ended_at: start,
      last_activity_at: start,
      source: k === 4 ? 'manual' : k === 9 ? 'imported' : 'tracked',
      visibility: k === 2 ? 'private' : 'public',
    })
  }
  return out
}
export const sessions = Object.fromEntries(games.map((g, i) => [g.id, sessionsOf(g, i)]))

export const running = {
  id: 's-running',
  game_id: first.id,
  started_at: NOW - 47 * 60 * 1000,
  ended_at: null,
  last_activity_at: NOW - 60 * 1000,
  source: 'tracked',
  visibility: 'public',
}

const backupConfig = (g: Game) => ({
  game_id: g.id,
  save_path: `C:\\Users\\player\\Saved Games\\${g.name.replace(/ /g, '')}`,
  include_globs: null,
  exclude_globs: ['*.log'],
  auto_enabled: true,
  min_session_minutes: 30,
  auto_keep_last: 10,
  auto_keep_days: 30,
  auto_keep_rule: 'or',
  manual_keep_last: null,
  manual_keep_days: null,
  manual_keep_rule: 'or',
  cloud_sync: true,
  created_at: NOW - 100 * D,
  updated_at: NOW - 20 * D,
})
const snapshots = (g: Game) =>
  ['manual', 'auto', 'auto', 'pre_restore', 'auto', 'cloud_restore'].map((trigger, k) => ({
    id: `sn-${g.id.slice(-2)}-${k}`,
    game_id: g.id,
    trigger,
    created_at: NOW - k * 2.3 * D - 3 * H,
    note: k === 0 ? 'Before the final boss' : null,
    file_count: 12 + k * 3,
    total_size: (3 + k * 1.4) * 1024 * 1024,
    skipped_count: k === 2 ? 1 : 0,
    session_id: trigger === 'auto' ? `s-0-${k}` : null,
  }))

export const cloudStatus = {
  server_url: 'https://gtt.example.net',
  display_name: 'Pixel Nomad',
  status: 'active',
  session_sync: 'on',
  plain_http: false,
  token_storage: 'keyring',
  pending_changes: 0,
  last_connected_at: NOW - 3 * D,
  last_synced_at: NOW - 4 * 60 * 1000,
  reachable: true,
  last_answer_at: NOW - 60 * 1000,
  backfill_choice: 'all',
  paused_reason: null,
  last_error: null,
  save_storage: true,
  cloud_backups: 'on',
  uploads_paused: null,
  cloud_backups_prompt: false,
}

const cloudSnapshots = () => ({
  snapshots: [0, 1, 2, 3].map((k) => ({
    id: `cs-${k}`,
    created_at: new Date(NOW - k * 3 * D - 5 * H).getTime(),
    trigger: k === 0 ? 'manual' : 'auto',
    file_count: 14 + k,
    total_size: (4.2 + k) * 1024 * 1024,
    device_name: k % 2 ? 'Steam Deck' : 'Desktop PC',
  })),
  next_before: null,
})

export const themesList = [
  {
    id: DARK_ID,
    name: 'Dark',
    is_builtin: true,
    color_scheme: 'dark',
    created_at: 1_700_000_000_000,
    updated_at: null,
  },
  {
    id: LIGHT_ID,
    name: 'Light',
    is_builtin: true,
    color_scheme: 'light',
    created_at: 1_700_000_000_000,
    updated_at: null,
  },
  {
    id: CUSTOM_ID,
    name: 'Dusk',
    is_builtin: false,
    color_scheme: 'dark',
    created_at: NOW - 30 * D,
    updated_at: NOW - 2 * D,
  },
]
const profile = (t: (typeof themesList)[number], doc: unknown) => ({ ...t, document: doc })
export const themeProfiles = {
  [DARK_ID]: profile(themesList[0]!, DARK_DOC),
  [LIGHT_ID]: profile(themesList[1]!, LIGHT_DOC),
  [CUSTOM_ID]: profile(themesList[2]!, DARK_DOC),
}

export const statsTotals = {
  total_seconds: games.reduce((a, g) => a + g.total_seconds, 0),
  session_seconds: games.reduce((a, g) => a + g.total_seconds, 0) - 40 * 3600,
  imported_seconds: 40 * 3600,
  games: games
    .filter((g) => g.total_seconds > 0)
    .map((g, i) => ({
      game_id: g.id,
      total_seconds: g.total_seconds,
      session_seconds: i === 0 ? g.total_seconds - 40 * 3600 : g.total_seconds,
      imported_seconds: i === 0 ? 40 * 3600 : 0,
    })),
}

/** The fixture table for one scenario. `scheme` picks the active theme; options change the data. */
export interface Scenario {
  scheme?: 'dark' | 'light'
  layout?: 'horizontal' | 'vertical' | 'compact'
  /** No games, no sessions and no cloud account: a new install. */
  empty?: boolean
  cloud?: boolean
  legacy?: boolean
  running?: boolean
  /** The server refuses this computer: the library shows Re-pair needed. */
  reauth?: boolean
  /** The server does not answer: Settings shows the mark for it. */
  unreachable?: boolean
}

/** The fixture table for one scenario. */
export function fixturesFor({
  scheme = 'dark',
  layout = 'horizontal',
  empty = false,
  cloud = true,
  legacy = false,
  running: run = true,
  reauth = false,
  unreachable = false,
}: Scenario = {}): FakeCore {
  const themeId = scheme === 'dark' ? DARK_ID : LIGHT_ID
  const list = empty ? [] : games
  const account = cloud
    ? {
        ...cloudStatus,
        status: reauth ? 'needs_reauth' : 'active',
        reachable: !unreachable,
        last_answer_at: unreachable ? NOW - 2 * H : cloudStatus.last_answer_at,
      }
    : null
  const perGame = (fn: (g: Game) => unknown, fallback: unknown) => ({
    arg: 'gameId',
    map: Object.fromEntries(games.map((g) => [g.id, fn(g)])),
    fallback,
  })
  return {
    now: NOW,
    played: !empty,
    static: {
      games_list: list,
      sessions_active: run && !empty ? [running] : [],
      settings_get_all: {
        'ui.layout': layout,
        'assets.prefer_sgdb': true,
        'stats.week_start': 'monday',
      },
      themes_active: {
        mode: 'pinned',
        selected_id: themeId,
        resolved_id: themeId,
        name: scheme === 'dark' ? 'Dark' : 'Light',
        color_scheme: scheme,
        document: scheme === 'dark' ? DARK_DOC : LIGHT_DOC,
      },
      themes_list: themesList,
      legacy_detect: legacy
        ? {
            supported: true,
            games: 23,
            total_seconds: 512 * 3600,
            has_settings: true,
            imported_at: null,
            offer_dismissed_at: null,
            show_offer: true,
          }
        : null,
      backups_root_get: {
        path: 'C:\\Users\\player\\AppData\\Roaming\\GTT\\backups',
        is_default: true,
        available: true,
      },
      games_list_deleted: empty
        ? []
        : [
            {
              id: 'del-1',
              name: 'Glass Harbor',
              sgdb_id: null,
              icon_file: null,
              session_count: 7,
              total_seconds: 9 * 3600,
              snapshot_count: 2,
            },
          ],
      cloud_status: account,
      cloud_check_connection: account,
      cloud_default_device_name: 'Desktop PC',
      cloud_games_unidentified:
        cloud && !empty ? [{ game_id: games[8]!.id, name: games[8]!.name }] : [],
      cloud_rejections: [],
      cloud_restorable_user_games: [],
      cloud_existing_snapshots: { waits: false, games: 0, total_size: null },
      cloud_upload_history: 0,
      cloud_privacy: cloud
        ? {
            available: true,
            private_now: false,
            private_session_on: false,
            default_visibility: 'public',
            until: null,
            pending: false,
          }
        : {
            available: false,
            private_now: false,
            private_session_on: false,
            default_visibility: null,
            until: null,
            pending: false,
          },
      pictures_status: cloud
        ? {
            available: true,
            picture_file: '<data>/images/profile/avatar.3fa9c2d1.png',
            pending: false,
            updated_at: NOW - 9 * D,
          }
        : { available: false, picture_file: null, pending: false, updated_at: null },
      pictures_history: [0, 1, 2].map((k) => ({
        id: `ph-${k}`,
        created_at: NOW - (9 + k * 40) * D,
        current: k === 0,
        preview: `data:image/svg+xml,${encodeURIComponent(artSvg('avatar.3fa9c2d1.png').replace(/hsl\(200/g, `hsl(${200 + k * 70}`))}`,
      })),
      pictures_choose_via_picker: {
        token: 'tok-1',
        width: 1600,
        height: 1000,
        format: 'png',
        preview: `data:image/svg+xml,${encodeURIComponent(artSvg('hero.7d1.png'))}`,
      },
      backups_restore_preview: {
        write_count: 14,
        write_bytes: 5.2 * 1024 * 1024,
        delete_count: 2,
        delete_paths: ['profiles/slot3.sav', 'profiles/slot3.bak'],
        links_left: [],
      },
      backups_snapshot_files: [
        'profiles/slot1.sav',
        'profiles/slot2.sav',
        'profiles/settings.ini',
        'screenshots/thumb_001.png',
        'screenshots/thumb_002.png',
        'meta/achievements.dat',
      ].map((relative_path, k) => ({
        relative_path,
        sha256: 'ab'.repeat(32),
        size: 1024 * (7 + k * 113),
        mtime: NOW - k * H,
      })),
      cloud_game_candidates: {
        outcome: 'needs_decision',
        candidates: ['Paper Comet', 'Paper Comet: Remastered', 'Paper Comets'].map(
          (display_name, k) => ({
            id: `cand-${k}`,
            display_name,
            game_id: `cat-${k}`,
            sgdb_id: 6_000_000 + k,
            verified: k === 0,
            created_at: new Date(NOW - 300 * D).toISOString(),
            snapshot_count: 0,
            latest_snapshot_at: null,
          }),
        ),
      },
      secrets_sgdb_key_status: { set: true, storage: 'keyring' },
      assets_sgdb_available: { key: true, proxy: cloud },
      stats_totals: empty
        ? { total_seconds: 0, session_seconds: 0, imported_seconds: 0, games: [] }
        : statsTotals,
      stats_chart_save_via_picker: 'saved',
      transfer_export_via_picker: {
        file_name: 'gtt-export-2026-12-19-143005 (2).zip',
        running_sessions_left_out: 1,
        images: 17,
        images_left_out: 1,
      },
      transfer_import_via_picker: { outcome: 'imported', summary: importedWithImages },
      palettes_list: [...palettes, ownPalette],
      palettes_active: {
        selected_id: null,
        palette: palettes.find((p) => p.id === PALETTES.default),
      },
      palettes_set_active: null,
      palettes_duplicate: ownPalette,
      palettes_update: ownPalette,
      palettes_delete: null,
      assets_sgdb_search: [
        { id: 5000001, name: 'Lantern Keep', year: 2024, verified: true },
        { id: 5000101, name: 'Lantern Keep: Embers', year: 2025, verified: false },
        { id: 5000102, name: 'Lantern Keeper', year: 2019, verified: false },
      ],
      assets_sgdb_previews_cancel: null,
      updates_check: 'up_to_date',
      cloud_user_games: games.slice(0, 8).map((g, i) => ({
        id: `ug-${g.id.slice(-2)}`,
        display_name: g.name,
        game_id: `cg-${i}`,
        sgdb_id: g.sgdb_id,
        verified: i < 6,
        created_at: new Date(NOW - 90 * D).toISOString(),
        snapshot_count: i < 2 ? 4 : 0,
        latest_snapshot_at: i < 2 ? new Date(NOW - 5 * H).toISOString() : null,
      })),
    },
    byArg: {
      games_get: { arg: 'id', map: details },
      sessions_list: perGame((g) => sessions[g.id], []),
      launch_configs_list: perGame((g) => details[g.id]!.launch_configs, []),
      processes_list: perGame((g) => details[g.id]!.matchers, []),
      backups_config_get: perGame(
        (g) => (g === games[0] || g === games[1] ? backupConfig(g) : null),
        null,
      ),
      backups_snapshots_list: perGame(
        (g) => (g === games[0] ? snapshots(g) : g === games[1] ? snapshots(g).slice(0, 2) : []),
        [],
      ),
      cloud_game_mapping: perGame(
        (g) => (cloud && g !== games[8] ? { user_game_id: `ug-${g.id.slice(-2)}` } : null),
        null,
      ),
      cloud_snapshots: perGame(
        () => (cloud ? cloudSnapshots() : { snapshots: [], next_before: null }),
        { snapshots: [], next_before: null },
      ),
      themes_get: { arg: 'id', map: themeProfiles },
      // Some have no picture, so that a placeholder shows.
      assets_sgdb_preview: {
        arg: ['sgdbId', 'kind'],
        map: bestPictures(),
        fallback: { outcome: 'none' },
      },
      assets_sgdb_choices: {
        arg: 'kind',
        map: {
          icon: sgdbChoices.icon.map(({ id }) => ({ id, width: 512, height: 512 })),
          hero: sgdbChoices.hero.map(({ id }) => ({ id, width: 1920, height: 620 })),
        },
      },
      assets_sgdb_choice_preview: {
        arg: 'assetId',
        map: Object.fromEntries([
          ...sgdbChoices.icon.map(({ id, file }) => [id, sgdbPreview('icon', art[file]!.hue)]),
          ...sgdbChoices.hero.map(({ id, file }) => [id, sgdbPreview('hero', art[file]!.hue)]),
        ]),
        fallback: { outcome: 'none' },
      },
      assets_sgdb_choose: perGame((g) => details[g.id], null),
      assets_use_best: perGame((g) => details[g.id], null),
    },
  }
}

/** A merge of an export with images: some added, some kept, some skipped. */
const importedWithImages = {
  mode: 'merge',
  games: { new: 3, changed: 1, unchanged: 5, skipped: 1 },
  launch_configs: { new: 3, changed: 0, unchanged: 6, skipped: 1 },
  matchers: { new: 3, changed: 0, unchanged: 6, skipped: 0 },
  sessions: { new: 48, changed: 0, unchanged: 0, skipped: 212 },
  themes: { new: 1, changed: 0, unchanged: 0, skipped: 0 },
  palettes: { new: 1, changed: 1, unchanged: 0, skipped: 0 },
  backup_configs: { new: 0, changed: 0, unchanged: 2, skipped: 0 },
  backup_configs_dropped: [],
  backup_configs_dropped_total: 0,
  kept_for_backups: [],
  unconfirmed_launch_configs: 3,
  settings_changed: [],
  settings_skipped: [],
  settings_skipped_total: 0,
  skipped: [
    { kind: 'game', id: 'a', reason: 'sgdb_id_taken' },
    { kind: 'launch_config', id: 'b', reason: 'game_skipped' },
  ],
  skipped_total: 2,
  theme_repairs: [],
  theme_repairs_total: 0,
  deleted: null,
  images: {
    in_file: 17,
    written: 5,
    kept: 9,
    skipped: [
      { game_id: 'a', kind: 'icon', reason: 'game_skipped' },
      { game_id: 'a', kind: 'hero', reason: 'game_skipped' },
      { game_id: 'c', kind: 'hero', reason: 'invalid_image' },
    ],
    skipped_total: 3,
  },
}

/** The SteamGridDB images to choose from: the pictures of the invented games, by asset ID. */
const sgdbChoices = {
  icon: Object.keys(art)
    .filter((file) => file.startsWith('icon.'))
    .map((file, i) => ({ id: 7_000_000 + i, file })),
  hero: Object.keys(art)
    .filter((file) => file.startsWith('hero.'))
    .map((file, i) => ({ id: 7_100_000 + i, file })),
}

/** The answer of a preview command with a picture of this hue, in the sizes that the core makes. */
function sgdbPreview(kind: 'icon' | 'hero', hue: number) {
  const [width, height] = kind === 'hero' ? [480, 155] : [96, 96]
  return { outcome: 'ready', url: pngUrl(width, height, hue), width, height }
}

/**
 * The best pictures, by `sgdbId:kind`: both for two of the search results, and the icons of the user's games and of
 * two candidates of the identify dialog. The third result and the third candidate have none.
 */
function bestPictures(): Record<string, unknown> {
  const pictures: [number, 'icon' | 'hero', number][] = [
    [5_000_001, 'icon', 32],
    [5_000_001, 'hero', 32],
    [5_000_101, 'icon', 12],
    [6_000_000, 'icon', 190],
    [6_000_001, 'icon', 260],
    ...games.flatMap((g, i): [number, 'icon', number][] =>
      g.sgdb_id === null ? [] : [[g.sgdb_id, 'icon', GAMES[i]![1]]],
    ),
  ]
  return Object.fromEntries(
    pictures.map(([id, kind, hue]) => [`${id}:${kind}`, sgdbPreview(kind, hue)]),
  )
}

/** A placeholder picture as SVG: a gradient with soft shapes and the game's initials. */
export function artSvg(file: string): string {
  const a = art[file] ?? { kind: 'icon', hue: 0, name: '?' }
  const h = a.hue
  const initials = a.name
    .split(/\s+/)
    .filter((w) => !/^the$/i.test(w))
    .map((w) => w[0] ?? '')
    .join('')
    .slice(0, 2)
    .toUpperCase()
  if (a.kind === 'hero') {
    return `<svg xmlns="http://www.w3.org/2000/svg" width="1920" height="620" viewBox="0 0 1920 620">
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${h},55%,28%)"/><stop offset="1" stop-color="hsl(${(h + 50) % 360},60%,12%)"/></linearGradient></defs>
<rect width="1920" height="620" fill="url(#g)"/>
<circle cx="1450" cy="180" r="260" fill="hsl(${(h + 20) % 360},70%,55%)" opacity=".25"/>
<path d="M0 520 L380 300 L700 470 L1050 250 L1400 430 L1920 280 L1920 620 L0 620Z" fill="hsl(${h},40%,8%)" opacity=".7"/></svg>`
  }
  const r = a.kind === 'avatar' ? 256 : 40
  return `<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${h},70%,55%)"/><stop offset="1" stop-color="hsl(${(h + 40) % 360},65%,30%)"/></linearGradient></defs>
<rect width="512" height="512" rx="${r}" fill="url(#g)"/>
<text x="256" y="300" text-anchor="middle" font-family="sans-serif" font-size="${a.kind === 'avatar' ? 190 : 200}" font-weight="800" fill="white" opacity=".92">${a.kind === 'avatar' ? 'PN' : initials}</text></svg>`
}
