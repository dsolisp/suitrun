/**
 * Playwright `external_key` rules — keep byte-identical to
 * `suitrun-cli` `crates/suitrun-cli/src/playwright.rs` and `docs/import-formats.md`.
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

function basename(path: string): string {
  const normalized = path.replace(/\\/g, '/')
  const i = normalized.lastIndexOf('/')
  return i >= 0 ? normalized.slice(i + 1) : normalized
}

/** Minimal Playwright JSON suite shape used for key extraction (CLI parity). */
export type PlaywrightJsonSuite = {
  title?: string | null
  file?: string | null
  specs?: PlaywrightJsonSpec[]
  suites?: PlaywrightJsonSuite[]
}

export type PlaywrightJsonSpec = {
  title?: string
  file?: string | null
  tests?: {
    projectName?: string | null
    results?: unknown[]
  }[]
}

export type PlaywrightJsonReport = {
  suites?: PlaywrightJsonSuite[]
}

export type ExternalKeyCase = {
  externalKey: string
  title: string
  project: string
  file: string
}

/**
 * Walk a Playwright JSON report the same way `parse_playwright_report` does
 * (suite titles, root file-name dedupe, project/file/title). One entry per
 * `tests[].results[]` row (same cardinality as the CLI parser).
 */
export function keysFromPlaywrightJson(report: PlaywrightJsonReport): ExternalKeyCase[] {
  const out: ExternalKeyCase[] = []
  for (const suite of report.suites ?? []) {
    walkSuite(suite, undefined, [], out)
  }
  return out
}

function walkSuite(
  suite: PlaywrightJsonSuite,
  inheritedFile: string | undefined,
  suiteTitles: string[],
  out: ExternalKeyCase[],
): void {
  const fileRaw = suite.file?.trim() ? suite.file : inheritedFile
  const titles = [...suiteTitles]
  const title = suite.title?.trim() ?? ''
  if (title !== '') {
    const base = fileRaw ? basename(fileRaw) : undefined
    const duplicatesFile =
      suiteTitles.length === 0 && (base === title || fileRaw === title)
    if (!duplicatesFile) {
      titles.push(title)
    }
  }
  for (const spec of suite.specs ?? []) {
    pushSpec(spec, fileRaw, titles, out)
  }
  for (const child of suite.suites ?? []) {
    walkSuite(child, fileRaw, titles, out)
  }
}

function pushSpec(
  spec: PlaywrightJsonSpec,
  inheritedFile: string | undefined,
  suiteTitles: string[],
  out: ExternalKeyCase[],
): void {
  const title = (spec.title ?? '').trim()
  const file =
    (spec.file?.trim() ? spec.file : inheritedFile)?.trim() ?? ''
  for (const test of spec.tests ?? []) {
    const project = (test.projectName ?? '').trim()
    if (title === '' && file === '' && project === '') continue
    const caseTitle = title === '' ? file : title
    const key = externalKey(project, file, suiteTitles, caseTitle)
    for (const _ of test.results ?? []) {
      out.push({
        project,
        file,
        title: caseTitle,
        externalKey: key,
      })
    }
  }
}
