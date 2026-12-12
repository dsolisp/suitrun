import path from 'node:path'
import type { Suite, TestCase } from '@playwright/test/reporter'
import { externalKey } from './external-key.js'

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
      project = (s.project()?.name ?? s.title ?? '').trim()
      continue
    }
    if (s.type === 'file') {
      const raw = s.location?.file ?? s.title ?? ''
      file = relativize(raw, rootDir)
      // JSON walker may keep a non-duplicating file-suite title; live file
      // suites use the path as title, which duplicates `file` and is omitted.
      const title = s.title.trim()
      if (
        title !== '' &&
        suiteTitles.length === 0 &&
        title !== file &&
        title !== path.basename(file)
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
        (title === path.basename(file) || title === file)
      if (!duplicatesFile) {
        suiteTitles.push(title)
      }
    }
  }

  if (!file) {
    file = relativize(test.location.file, rootDir)
  }

  const title = test.title.trim() || file
  return { project, file, suiteTitles, title }
}

export function externalKeyForTest(test: TestCase, rootDir: string): string {
  const { project, file, suiteTitles, title } = keyPartsFromTest(test, rootDir)
  return externalKey(project, file, suiteTitles, title)
}

function relativize(filePath: string, rootDir: string): string {
  if (!filePath) return ''
  const abs = path.isAbsolute(filePath)
    ? filePath
    : path.resolve(rootDir, filePath)
  let rel = path.relative(rootDir, abs)
  if (!rel || rel.startsWith('..')) {
    rel = filePath
  }
  return rel.split(path.sep).join('/')
}
