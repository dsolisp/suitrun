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
    assert.equal(normalizePathSep(String.raw`tests\nested\win.spec.ts`), 'tests/nested/win.spec.ts')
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

  it('builds realistic project → file → describe trees', () => {
    const test = realisticTest({
      project: 'chromium',
      file: 'tests/login.spec.ts',
      describes: ['login', 'nested'],
      title: 'shows an error banner',
      rootDir: '/work',
    })
    assert.equal(
      externalKeyForTest(test, '/work'),
      'chromium > tests/login.spec.ts > login > nested > shows an error banner',
    )
    // Exercise non-duplicating file-suite title branch (live-key.ts:35-43).
    assert.equal(test.parent.type, 'describe')
    let fileSuite = test.parent
    while (fileSuite && fileSuite.type !== 'file') {
      fileSuite = fileSuite.parent!
    }
    assert.equal(fileSuite?.type, 'file')
    assert.equal(fileSuite?.title, 'tests/login.spec.ts')
  })
})

describe('relativize', () => {
  it('returns paths relative to rootDir with forward slashes', () => {
    assert.equal(
      relativize('/work/tests/login.spec.ts', '/work'),
      'tests/login.spec.ts',
    )
  })

  it('avoids absolute paths outside rootDir', () => {
    const key = relativize('/other/pkg/tests/a.spec.ts', '/work')
    assert.ok(!key.startsWith('/'))
    assert.ok(!/^[A-Za-z]:/.test(key))
    assert.match(key, /a\.spec\.ts$/)
  })

  it('normalizes backslashes', () => {
    assert.equal(
      relativize(String.raw`tests\nested\win.spec.ts`, '/work'),
      'tests/nested/win.spec.ts',
    )
  })
})
