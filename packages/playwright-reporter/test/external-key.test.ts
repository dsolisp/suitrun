import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  externalKey,
  normalizePathSep,
  pathBasename,
} from '../src/external-key.js'
import { externalKeyForTest, relativize } from '../src/live-key.js'
import {
  fixturesDir,
  makeSuite,
  makeTest,
  readFixture,
  realisticTest,
  suiteTreeFromJsonReport,
} from './helpers.js'

describe('externalKey', () => {
  it('joins non-empty parts and skips a duplicate trailing title', () => {
    assert.equal(
      externalKey(
        'chromium',
        'tests/login.spec.ts',
        ['login'],
        'shows an error banner',
      ),
      'chromium > tests/login.spec.ts > login > shows an error banner',
    )
    assert.equal(
      externalKey('', 'flat.spec.ts', [], 'flat.spec.ts'),
      'flat.spec.ts',
    )
  })

  it('normalizes Windows separators', () => {
    assert.equal(
      normalizePathSep(String.raw`tests\nested\win.spec.ts`),
      'tests/nested/win.spec.ts',
    )
    assert.equal(pathBasename(String.raw`tests\nested\win.spec.ts`), 'win.spec.ts')
  })
})

describe('live-key via shared key-matrix fixture', () => {
  it('matches shared golden keys through live Suite trees', () => {
    const report = JSON.parse(readFixture('playwright-key-matrix.json')) as {
      suites?: unknown[]
    }
    const expected = JSON.parse(
      readFixture('playwright-external-keys.json'),
    ) as string[]
    const rootDir = fixturesDir
    const { tests } = suiteTreeFromJsonReport(
      report as Parameters<typeof suiteTreeFromJsonReport>[0],
      rootDir,
    )
    const keys = tests.map((t) => externalKeyForTest(t, rootDir))
    assert.deepEqual(keys, expected)
  })

  it('omits file-suite title when it equals basename; keeps a distinct file-suite title', () => {
    const root = makeSuite('root', 'root', undefined)
    const project = makeSuite('chromium', 'project', root)
    ;(project as { project: () => { name: string } }).project = () => ({
      name: 'chromium',
    })

    // Basename duplicate — omitted from the key.
    const fileDup = makeSuite('login.spec.ts', 'file', project)
    ;(fileDup as { location: { file: string; line: number; column: number } }).location =
      {
        file: '/work/tests/login.spec.ts',
        line: 1,
        column: 1,
      }
    const describe = makeSuite('login', 'describe', fileDup)
    const dup = makeTest('shows an error banner', '/work/tests/login.spec.ts', describe)
    assert.equal(
      externalKeyForTest(dup, '/work'),
      'chromium > tests/login.spec.ts > login > shows an error banner',
    )

    // Distinct file-suite title — kept as a suite segment.
    const fileKeep = makeSuite('smoke suite', 'file', project)
    ;(fileKeep as { location: { file: string; line: number; column: number } }).location =
      {
        file: '/work/tests/login.spec.ts',
        line: 1,
        column: 1,
      }
    const keep = makeTest('shows an error banner', '/work/tests/login.spec.ts', fileKeep)
    assert.equal(
      externalKeyForTest(keep, '/work'),
      'chromium > tests/login.spec.ts > smoke suite > shows an error banner',
    )
  })

  it('dedupes describe title equal to file basename inside live-key', () => {
    const root = makeSuite('root', 'root', undefined)
    const project = makeSuite('chromium', 'project', root)
    ;(project as { project: () => { name: string } }).project = () => ({
      name: 'chromium',
    })
    const file = makeSuite('tests/special.spec.ts', 'file', project)
    ;(file as { location: { file: string; line: number; column: number } }).location =
      {
        file: '/work/tests/special.spec.ts',
        line: 1,
        column: 1,
      }
    // Raw describe equals basename — live-key must drop it (N19).
    const dup = makeSuite('special.spec.ts', 'describe', file)
    const test = makeTest('case', '/work/tests/special.spec.ts', dup)
    assert.equal(
      externalKeyForTest(test, '/work'),
      'chromium > tests/special.spec.ts > case',
    )
  })

  it('skips test title when it equals the last describe (N18)', () => {
    const test = realisticTest({
      describes: ['login', 'nested'],
      title: 'nested',
      rootDir: '/work',
    })
    assert.equal(
      externalKeyForTest(test, '/work'),
      'chromium > tests/login.spec.ts > login > nested',
    )
  })
})

describe('relativize', () => {
  it('returns paths relative to rootDir with forward slashes', () => {
    assert.equal(
      relativize('/work/tests/login.spec.ts', '/work'),
      'tests/login.spec.ts',
    )
  })

  it('uses ../ relative paths outside rootDir (not absolute)', () => {
    assert.equal(
      relativize('/other/e2e/foo.spec.ts', '/work'),
      '../other/e2e/foo.spec.ts',
    )
  })

  it('normalizes backslashes', () => {
    assert.equal(
      relativize(String.raw`tests\nested\win.spec.ts`, '/work'),
      'tests/nested/win.spec.ts',
    )
  })
})
