import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { resolveOptions } from '../src/options.js'

describe('resolveOptions', () => {
  it('strips all trailing slashes and trims url/token', () => {
    const opts = resolveOptions(
      { url: '  https://example.com///  ', token: '  tok  ', runId: ' r1 ' },
      {},
    )
    assert.equal(opts.url, 'https://example.com')
    assert.equal(opts.token, 'tok')
    assert.equal(opts.runId, 'r1')
  })

  it('treats empty explicit options as unset so env fallbacks apply', () => {
    const opts = resolveOptions(
      { url: '   ', token: '', projectId: '  ', runId: '' },
      {
        SUITRUN_URL: 'https://from-env/',
        SUITRUN_TOKEN: 'env-tok',
        SUITRUN_PROJECT_ID: 'env-proj',
        SUITRUN_RUN_ID: '',
      },
    )
    assert.equal(opts.url, 'https://from-env')
    assert.equal(opts.token, 'env-tok')
    assert.equal(opts.projectId, 'env-proj')
    assert.equal(opts.runId, undefined)
  })

  it('applies SUITRUN_RUN_ID and prefers it over SUITRUN_PROJECT_ID', () => {
    const opts = resolveOptions(
      { url: 'https://x', token: 't' },
      { SUITRUN_RUN_ID: 'env-run', SUITRUN_PROJECT_ID: 'env-proj' },
    )
    assert.equal(opts.runId, 'env-run')
    assert.equal(opts.projectId, undefined)
  })

  it('gives explicit runId precedence over projectId', () => {
    const opts = resolveOptions(
      { url: 'https://x', token: 't', runId: 'run-1', projectId: 'proj-1' },
      {},
    )
    assert.equal(opts.runId, 'run-1')
    assert.equal(opts.projectId, undefined)
  })

  it('clamps batchSize to 1..500; non-finite defaults to 10', () => {
    assert.equal(resolveOptions({ batchSize: 0 }, {}).batchSize, 1)
    assert.equal(resolveOptions({ batchSize: 9999 }, {}).batchSize, 500)
    assert.equal(resolveOptions({ batchSize: Number.NaN }, {}).batchSize, 10)
    assert.equal(
      resolveOptions({ batchSize: Number.POSITIVE_INFINITY }, {}).batchSize,
      10,
    )
    assert.equal(resolveOptions({ batchSize: 42 }, {}).batchSize, 42)
  })

  it('clamps timeouts away from (0,1) and above 2^31-1', () => {
    assert.equal(resolveOptions({ requestTimeoutMs: 0.5 }, {}).requestTimeoutMs, 5000)
    assert.equal(
      resolveOptions({ requestTimeoutMs: 3_000_000_000 }, {}).requestTimeoutMs,
      2_147_483_647,
    )
    assert.equal(resolveOptions({ flushIntervalMs: 0 }, {}).flushIntervalMs, 2000)
  })

  it('trims metadata and treats blank as undefined', () => {
    const opts = resolveOptions(
      { url: 'https://x', token: 't', env: '  ', commitSha: ' abc ', branch: '\t' },
      {},
    )
    assert.equal(opts.env, undefined)
    assert.equal(opts.commitSha, 'abc')
    assert.equal(opts.branch, undefined)
  })
})
