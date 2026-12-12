import { readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import type { Suite, TestCase, TestResult } from '@playwright/test/reporter'

export const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../..',
)

export const fixturesDir = path.join(repoRoot, 'crates/suitrun-cli/fixtures')

export function readFixture(name: string): string {
  return readFileSync(path.join(fixturesDir, name), 'utf8')
}

type JsonSuite = {
  title?: string | null
  file?: string | null
  specs?: JsonSpec[]
  suites?: JsonSuite[]
}
type JsonSpec = {
  title?: string
  file?: string | null
  tests?: {
    projectName?: string | null
    results?: { status?: string; retry?: number; duration?: number }[]
  }[]
}

/**
 * Build a realistic Playwright Suite tree (root → project → file → describe → test)
 * from a Playwright JSON report so tests exercise `live-key.ts`.
 */
export function suiteTreeFromJsonReport(
  report: { suites?: JsonSuite[] },
  rootDir: string,
): { root: Suite; tests: TestCase[] } {
  const root = makeSuite('root', 'root', undefined)
  const tests: TestCase[] = []
  const byProject = new Map<string, Suite>()

  function projectSuite(name: string): Suite {
    const key = name || ''
    let existing = byProject.get(key)
    if (existing) return existing
    existing = makeSuite(name, 'project', root)
    ;(existing as { project: () => { name: string } | undefined }).project = () =>
      name ? { name } : undefined
    root.suites.push(existing)
    byProject.set(key, existing)
    return existing
  }

  function walkEmit(
    suite: JsonSuite,
    inheritedFile: string | undefined,
    suiteTitles: string[],
  ) {
    const fileOwned = suite.file?.trim()
      ? suite.file.trim().replace(/\\/g, '/')
      : undefined
    const file = fileOwned ?? inheritedFile
    const titles = [...suiteTitles]
    const suiteTitle = suite.title?.trim() ?? ''
    if (suiteTitle) {
      const base = file ? file.split('/').pop() : undefined
      const duplicates =
        suiteTitles.length === 0 && (base === suiteTitle || file === suiteTitle)
      if (!duplicates) titles.push(suiteTitle)
    }
    for (const spec of suite.specs ?? []) {
      const specTitle = (spec.title ?? '').trim()
      const specFile =
        (spec.file?.trim() ? spec.file.trim() : file)?.replace(/\\/g, '/') ?? ''
      for (const t of spec.tests ?? []) {
        const projectName = (t.projectName ?? '').trim()
        if (!specTitle && !specFile && !projectName) continue
        const proj = projectSuite(projectName)
        let fileSuite = findFileSuite(proj, specFile, rootDir)
        if (!fileSuite) {
          fileSuite = makeSuite(specFile, 'file', proj)
          ;(
            fileSuite as {
              location: { file: string; line: number; column: number }
            }
          ).location = {
            file: abs(specFile, rootDir),
            line: 1,
            column: 1,
          }
          proj.suites.push(fileSuite)
        }
        let parent: Suite = fileSuite
        for (const d of titles) {
          let next = parent.suites.find(
            (s) => s.type === 'describe' && s.title === d,
          )
          if (!next) {
            next = makeSuite(d, 'describe', parent)
            parent.suites.push(next)
          }
          parent = next
        }
        const caseTitle = specTitle || specFile
        const testCase = makeTest(caseTitle, abs(specFile, rootDir), parent)
        parent.tests.push(testCase)
        for (const _ of t.results ?? []) {
          tests.push(testCase)
        }
      }
    }
    for (const child of suite.suites ?? []) {
      walkEmit(child, file, titles)
    }
  }

  for (const s of report.suites ?? []) {
    walkEmit(s, undefined, [])
  }
  return { root, tests }
}

function findFileSuite(
  project: Suite,
  relFile: string,
  rootDir: string,
): Suite | undefined {
  const want = abs(relFile, rootDir)
  return project.suites.find(
    (s) =>
      s.type === 'file' &&
      (s.location?.file === want ||
        s.title === relFile ||
        s.title.replace(/\\/g, '/') === relFile),
  )
}

function abs(rel: string, rootDir: string): string {
  if (!rel) return rootDir
  if (path.isAbsolute(rel)) return rel
  return path.join(rootDir, rel.replace(/\\/g, '/'))
}

export function makeSuite(
  title: string,
  type: Suite['type'],
  parent: Suite | undefined,
): Suite {
  const suite = {
    title,
    type,
    parent,
    suites: [] as Suite[],
    tests: [] as TestCase[],
    location: undefined as
      | { file: string; line: number; column: number }
      | undefined,
    project: () => undefined as { name: string } | undefined,
  }
  return suite as unknown as Suite
}

export function makeTest(title: string, file: string, parent: Suite): TestCase {
  return {
    title,
    location: { file, line: 1, column: 1 },
    parent,
    outcome: () => 'expected',
    ok: () => true,
    titlePath: () => [],
  } as unknown as TestCase
}

/** Realistic root → project → file → describe → test for reporter tests. */
export function realisticTest(
  opts: {
    project?: string
    file?: string
    describes?: string[]
    title?: string
    rootDir?: string
  } = {},
): TestCase {
  const rootDir = opts.rootDir ?? '/work'
  const projectName = opts.project ?? 'chromium'
  const relFile = opts.file ?? 'tests/login.spec.ts'
  const describes = opts.describes ?? ['login']
  const title = opts.title ?? 'shows an error banner'

  const root = makeSuite('root', 'root', undefined)
  const project = makeSuite(projectName, 'project', root)
  ;(project as { project: () => { name: string } }).project = () => ({
    name: projectName,
  })
  root.suites.push(project)

  const fileSuite = makeSuite(relFile, 'file', project)
  ;(
    fileSuite as { location: { file: string; line: number; column: number } }
  ).location = {
    file: path.join(rootDir, relFile),
    line: 1,
    column: 1,
  }
  project.suites.push(fileSuite)

  let parent: Suite = fileSuite
  for (const d of describes) {
    const next = makeSuite(d, 'describe', parent)
    parent.suites.push(next)
    parent = next
  }
  return makeTest(title, path.join(rootDir, relFile), parent)
}

export function fakeResult(
  status: TestResult['status'],
  opts: {
    retry?: number
    duration?: number
    message?: string
    stack?: string
    stdout?: string
    stderr?: string
  } = {},
): TestResult {
  const fail =
    status === 'failed' || status === 'timedOut' || status === 'interrupted'
  const errors = fail
    ? [{ message: opts.message ?? 'boom', stack: opts.stack }]
    : []
  return {
    status,
    duration: opts.duration ?? 12,
    retry: opts.retry ?? 0,
    errors,
    attachments: [],
    parallelIndex: 0,
    workerIndex: 0,
    startTime: new Date(),
    stdout: opts.stdout ? [opts.stdout] : [],
    stderr: opts.stderr ? [opts.stderr] : [],
    steps: [],
    annotations: [],
    error: errors[0],
  } as unknown as TestResult
}
