/**
 * Playwright `external_key` join rules — keep byte-identical to
 * `suitrun-cli` (`crates/suitrun-cli/src/playwright.rs`) and `docs/import-formats.md`.
 */

/** Join non-empty parts with ` > `, skipping a trailing title that duplicates the last part. */
export function externalKey(
  project: string,
  file: string,
  suiteTitles: string[],
  title: string,
): string {
  const parts: string[] = []
  if (project !== '') parts.push(project)
  if (file !== '') parts.push(file)
  parts.push(...suiteTitles)
  if (title !== '' && (parts.length === 0 || parts[parts.length - 1] !== title)) {
    parts.push(title)
  }
  return parts.join(' > ')
}

/** Normalize `\` → `/` before basename / key segments (Windows report parity). */
export function normalizePathSep(path: string): string {
  return path.replace(/\\/g, '/')
}

export function pathBasename(path: string): string {
  const normalized = normalizePathSep(path)
  const i = normalized.lastIndexOf('/')
  return i >= 0 ? normalized.slice(i + 1) : normalized
}
