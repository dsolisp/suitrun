import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  buildRawFailure,
  capText,
  RAW_TEXT_LIMIT,
  readableComment,
  stripAnsi,
} from '../src/failure.js'
import { durationMs, mapStatus, retryToAttempt } from '../src/status.js'

describe('mapStatus', () => {
  it('maps Playwright statuses like the CLI', () => {
    assert.equal(mapStatus('passed', false), 'passed')
    assert.equal(mapStatus('failed', true), 'failed')
    assert.equal(mapStatus('timedOut', false), 'failed')
    assert.equal(mapStatus('skipped', false), 'blocked')
    assert.equal(mapStatus('interrupted', false), 'failed')
  })
})

describe('attempt and duration', () => {
  it('maps 0-based retry to 1-based attempt', () => {
    assert.equal(retryToAttempt(0), 1)
    assert.equal(retryToAttempt(2), 3)
    assert.equal(retryToAttempt(-1), undefined)
  })

  it('rounds finite durations', () => {
    assert.equal(durationMs(12.4), 12)
    assert.equal(durationMs(12.6), 13)
    assert.equal(durationMs(Number.NaN), undefined)
  })
})

describe('failure parity', () => {
  it('strips ANSI and caps raw_failure', () => {
    assert.equal(stripAnsi('\u001b[31mError\u001b[0m: boom'), 'Error: boom')
    const raw = buildRawFailure({
      errors: [
        {
          message: '\u001b[31mError: boom\u001b[0m',
          stack: '\u001b[0mError: boom\n    at x.ts:1',
        },
      ],
      stdout: 'out',
      stderr: 'err',
    })
    assert.equal(raw?.failure_type, 'Error')
    assert.equal(raw?.message, 'Error: boom')
    assert.ok(raw?.stack?.includes('at x.ts:1'))
    assert.equal(raw?.stdout, 'out')
    assert.equal(raw?.stderr, 'err')
    assert.equal(
      readableComment(raw?.failure_type ?? undefined, raw?.message ?? undefined, undefined),
      'Error: boom',
    )
  })

  it('caps oversized text like the CLI', () => {
    const big = 'x'.repeat(RAW_TEXT_LIMIT + 50)
    const capped = capText(big, RAW_TEXT_LIMIT)
    assert.ok(capped.endsWith('…[truncated]'))
    assert.ok(capped.length < big.length)
    const raw = buildRawFailure({
      errors: [{ message: big }],
    })
    assert.ok((raw?.message?.length ?? 0) < big.length)
    assert.ok(raw?.message?.includes('…[truncated]'))
  })
})
