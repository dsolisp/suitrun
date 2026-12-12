import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, it } from 'node:test'
import {
  externalKey,
  keysFromPlaywrightJson,
  type PlaywrightJsonReport,
} from '../src/external-key.js'

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../..',
)
const fixturePath = path.join(
  repoRoot,
  'crates/suitrun-cli/fixtures/playwright-report.json',
)

describe('externalKey', () => {
  it('joins non-empty parts and skips a duplicate trailing title', () => {
    assert.equal(
      externalKey('chromium', 'tests/login.spec.ts', ['login'], 'shows an error banner'),
      'chromium > tests/login.spec.ts > login > shows an error banner',
    )
    assert.equal(
      externalKey('', 'flat.spec.ts', [], 'flat.spec.ts'),
      'flat.spec.ts',
    )
  })
})

describe('keysFromPlaywrightJson fixture parity with suitrun-cli', () => {
  it('matches shared golden keys for playwright-report.json', () => {
    // Same fixtures as crates/suitrun-cli `fixture_external_keys_match_shared_golden`.
    const report = JSON.parse(
      readFileSync(fixturePath, 'utf8'),
    ) as PlaywrightJsonReport
    const expected = JSON.parse(
      readFileSync(
        path.join(
          repoRoot,
          'crates/suitrun-cli/fixtures/playwright-external-keys.json',
        ),
        'utf8',
      ),
    ) as string[]
    const keys = keysFromPlaywrightJson(report).map((row) => row.externalKey)
    assert.deepEqual(keys, expected)
  })

  it('skips root suite title when it equals the file basename', () => {
    const report: PlaywrightJsonReport = {
      suites: [
        {
          title: 'flat.spec.ts',
          file: 'flat.spec.ts',
          specs: [
            {
              title: 'times out',
              tests: [{ projectName: '', results: [{}] }],
            },
          ],
        },
      ],
    }
    assert.deepEqual(
      keysFromPlaywrightJson(report).map((row) => row.externalKey),
      ['flat.spec.ts > times out'],
    )
  })
})
