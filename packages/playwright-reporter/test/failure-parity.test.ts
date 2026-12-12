import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import {
  capText,
  inferErrorType,
  RAW_TEXT_LIMIT,
  readableComment,
  stripAnsi,
} from '../src/failure.js'
import { readFixture } from './helpers.js'

describe('failure-text parity with suitrun-cli', () => {
  it('matches shared failure-text-cases.json', () => {
    const cases = JSON.parse(readFixture('failure-text-cases.json')) as {
      name: string
      input: string
      strip_ansi: string
      infer_error_type: string | null
      comment: string
    }[]
    for (const c of cases) {
      const stripped = stripAnsi(c.input)
      assert.equal(stripped, c.strip_ansi, c.name)
      assert.equal(inferErrorType(stripped) ?? null, c.infer_error_type, c.name)
      assert.equal(
        readableComment(inferErrorType(stripped), stripped, undefined),
        c.comment,
        c.name,
      )
    }
  })

  it('caps by UTF-8 bytes without splitting emoji', () => {
    const emoji = '😀'
    assert.equal(Buffer.byteLength(emoji, 'utf8'), 4)
    const s = `${'a'.repeat(RAW_TEXT_LIMIT - 2)}${emoji}`
    assert.ok(Buffer.byteLength(s, 'utf8') > RAW_TEXT_LIMIT)
    const capped = capText(s, RAW_TEXT_LIMIT)
    assert.ok(capped.endsWith('…[truncated]'))
    const prefix = capped.slice(0, capped.length - '\n…[truncated]'.length)
    // No lone surrogate at the end.
    const last = prefix.charCodeAt(prefix.length - 1)
    assert.ok(!(last >= 0xd800 && last <= 0xdbff))
    assert.ok(Buffer.byteLength(prefix, 'utf8') <= RAW_TEXT_LIMIT)
  })

  it('replaces lone surrogates in comment via toWellFormed', () => {
    const lone = 'boom \ud83d truncated'
    const comment = readableComment(undefined, lone, undefined)
    assert.equal(comment, lone.toWellFormed())
    assert.ok(!comment.includes('\ud83d'))
    assert.ok(comment.includes('\ufffd') || comment === lone.toWellFormed())
  })
})
