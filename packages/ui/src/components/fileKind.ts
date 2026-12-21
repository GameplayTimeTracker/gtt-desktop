// The kind of a file by its extension, for the file type icons of snapshot file lists (ADR 0093). Only the name's
// last extension counts, case ignored; a name with no extension, or one not listed, is `unknown`.

export type FileKind = 'image' | 'text' | 'config' | 'archive' | 'data' | 'unknown'

const KINDS: Readonly<Record<Exclude<FileKind, 'unknown'>, readonly string[]>> = {
  image: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'tga', 'dds', 'svg', 'ico'],
  text: ['txt', 'log', 'md', 'csv'],
  config: ['ini', 'cfg', 'conf', 'json', 'xml', 'yaml', 'yml', 'toml', 'vdf', 'lua'],
  archive: ['zip', '7z', 'rar', 'gz', 'tar', 'bz2', 'xz', 'zst'],
  data: ['sav', 'save', 'dat', 'bin', 'db', 'sqlite', 'bak', 'es3', 'slot', 'profile', 'sl2'],
}

const BY_EXTENSION = new Map<string, FileKind>(
  Object.entries(KINDS).flatMap(([kind, extensions]) =>
    extensions.map((extension) => [extension, kind as FileKind] as const),
  ),
)

/** The kind of the file at `path`, a relative path with `/` or `\` separators. */
export function fileKindOf(path: string): FileKind {
  const name = path.split(/[\\/]/).pop() ?? ''
  const dot = name.lastIndexOf('.')
  if (dot <= 0 || dot === name.length - 1) return 'unknown'
  return BY_EXTENSION.get(name.slice(dot + 1).toLowerCase()) ?? 'unknown'
}
