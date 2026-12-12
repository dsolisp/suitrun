import path from 'node:path'
import type { Suite, TestCase } from '@playwright/test/reporter'
import {
  externalKey,
  normalizePathSep,
  pathBasename,
} from './external-key.js'

/**
 * Derive project / file / suite titles / title from the live Playwright suite
 * tree so keys match `import-playwright` JSON rules.
 */
export function keyPartsFromTest(
  test: TestCase,
  rootDir: string,
): { project: string; file: string; suiteTitles: string[]; title: string } {
  const chain: Suite[] = []
  let suite: Suite | undefined = test.parent
  while (suite) {
    chain.push(suite)
    suite = suite.parent
  }
  chain.reverse()

  let project = ''
  let file = ''
  const suiteTitles: string[] = []

  for (const s of chain) {
    if (s.type === 'project') {
      // Prefer FullProject.name; empty projectName in JSON → no project segment.
      project = (s.project()?.name ?? '').trim()
      continue
    }
    if (s.type === 'file') {
      const raw = (s.location?.file ?? s.title ?? '').trim()
      file = relativize(raw, rootDir)
      // File-suite title that duplicates the path/basename is omitted (JSON parity).
      const title = s.title.trim()
      if (
        title !== '' &&
        suiteTitles.length === 0 &&
        title !== file &&
        title !== pathBasename(file)
      ) {
        suiteTitles.push(title)
      }
      continue
    }
    if (s.type === 'describe') {
      const title = s.title.trim()
      if (title === '') continue
      const duplicatesFile =
        suiteTitles.length === 0 &&
        (title === pathBasename(file) || title === file)
      if (!duplicatesFile) {
        suiteTitles.push(title)
      }
    }
  }

  if (!file) {
    file = relativize((test.location.file ?? '').trim(), rootDir)
  }

  const title = test.title.trim() || file
  return { project, file, suiteTitles, title }
}

export function externalKeyForTest(test: TestCase, rootDir: string): string {
  const { project, file, suiteTitles, title } = keyPartsFromTest(test, rootDir)
  return externalKey(project, file, suiteTitles, title)
}

/**
 * Prefer a path relative to `rootDir` with `/` separators.
 * Never emit OS-absolute / drive-letter paths into `external_key`.
 */
export function relativize(filePath: string, rootDir: string): string {
  if (!filePath) return ''
  const asPosix = normalizePathSep(filePath)
  const abs = path.isAbsolute(filePath)
    ? filePath
    : path.resolve(rootDir, filePath)
  const rel = path.relative(rootDir, abs)
  if (
    rel &&
    rel !== '..' &&
    !rel.startsWith(`..${path.sep}`) &&
    !path.isAbsolute(rel)
  ) {
    return normalizePathSep(rel)
  }
  // Outside rootDir: drop drive / leading abs so keys stay portable.
  const trimmed = asPosix.replace(/^[A-Za-z]:/, '').replace(/^\/+/, '')
  return trimmed || pathBasename(asPosix)
}
