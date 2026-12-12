import assert from 'node:assert/strict'
import http from 'node:http'
import { describe, it } from 'node:test'
import type { FullConfig, Suite } from '@playwright/test/reporter'
import { MAX_RETRY_DELAY_MS, retryAfterMs } from '../src/http.js'
import SuitrunReporter from '../src/reporter.js'
import { fakeResult, realisticTest } from './helpers.js'

type Recorded = {
  method: string
  url: string
  authorization: string | null
  idempotencyKey: string | null
  body: unknown
}

function startServer(
  handler: (
    req: http.IncomingMessage,
    body: unknown,
  ) => { status: number; json: unknown; headers?: Record<string, string> } | 'hang',
): Promise<{
  port: number
  close: () => Promise<void>
  records: Recorded[]
}> {
  const records: Recorded[] = []
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = []
    req.on('data', (c) => chunks.push(c))
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8')
      const body = raw ? JSON.parse(raw) : null
      records.push({
        method: req.method ?? '',
        url: req.url ?? '',
        authorization: req.headers.authorization
          ? String(req.headers.authorization)
          : null,
        idempotencyKey: req.headers['idempotency-key']
          ? String(req.headers['idempotency-key'])
          : null,
        body,
      })
      const out = handler(req, body)
      if (out === 'hang') return
      const headers = { 'content-type': 'application/json', ...out.headers }
      res.writeHead(out.status, headers)
      res.end(JSON.stringify(out.json))
    })
  })
  return new Promise((resolve, reject) => {
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address()
      if (!addr || typeof addr === 'string') {
        reject(new Error('no port'))
        return
      }
      resolve({
        port: addr.port,
        records,
        close: () =>
          new Promise((r, j) => {
            server.closeAllConnections?.()
            server.close((err) => (err ? j(err) : r()))
          }),
      })
    })
  })
}

const config = { rootDir: '/work' } as FullConfig
const emptySuite = {} as Suite

function okBulk(unmatched: unknown[] = []) {
  return {
    status: 200 as const,
    json: {
      created: 1,
      matched: 1,
      unmatched,
      errors: [],
      dry_run: false,
      match: 'external_key_then_title',
      created_results: [],
    },
  }
}

function captureWarn(): { lines: string[]; restore: () => void } {
  const lines: string[] = []
  const orig = console.warn
  console.warn = (...args: unknown[]) => {
    lines.push(args.map(String).join(' '))
  }
  return {
    lines,
    restore: () => {
      console.warn = orig
    },
  }
}

describe('retryAfterMs', () => {
  it('parses seconds, rejects NaN/negative, caps to max delay (R22)', () => {
    assert.equal(
      retryAfterMs(new Headers({ 'retry-after': '3' }), MAX_RETRY_DELAY_MS),
      3000,
    )
    assert.equal(
      retryAfterMs(new Headers({ 'retry-after': '9999' }), MAX_RETRY_DELAY_MS),
      MAX_RETRY_DELAY_MS,
    )
    assert.equal(
      retryAfterMs(new Headers({ 'retry-after': 'NaN' }), MAX_RETRY_DELAY_MS),
      undefined,
    )
    assert.equal(
      retryAfterMs(new Headers({ 'retry-after': '-1' }), MAX_RETRY_DELAY_MS),
      undefined,
    )
  })
})

describe('SuitrunReporter', () => {
  it('streams batches with unique Idempotency-Keys and Bearer auth', async () => {
    let createCount = 0
    const server = await startServer((req) => {
      if (req.method === 'POST' && req.url?.includes('/projects/')) {
        createCount += 1
        return { status: 200, json: { id: 'run-1' } }
      }
      if (req.method === 'POST' && req.url?.includes('/results/bulk')) {
        return okBulk()
      }
      if (req.method === 'PUT' && req.url === '/api/v1/runs/run-1') {
        return { status: 200, json: { id: 'run-1', status: 'closed' } }
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 'secret-tok',
        projectId: 'proj-1',
        batchSize: 1,
        closeRun: true,
        requestTimeoutMs: 2000,
        flushIntervalMs: 60_000,
      })
      reporter.onBegin(config, emptySuite)
      await new Promise((r) => setTimeout(r, 20))
      reporter.onTestEnd(
        realisticTest({ title: 'shows an error banner' }),
        fakeResult('failed', { message: 'Error: boom', retry: 0, duration: 15 }),
      )
      await new Promise((r) => setTimeout(r, 30))
      assert.ok(
        server.records.some((r) => r.url.includes('/results/bulk')),
        'batch before onEnd',
      )
      reporter.onTestEnd(realisticTest({ title: 'second' }), fakeResult('passed'))
      await reporter.onEnd({ status: 'failed' } as never)
      const bulks = server.records.filter((r) => r.url.includes('/results/bulk'))
      assert.equal(bulks.length, 2)
      assert.equal(createCount, 1)
      assert.ok(bulks.every((r) => r.authorization === 'Bearer secret-tok'))
      assert.notEqual(bulks[0]!.idempotencyKey, bulks[1]!.idempotencyKey)
      assert.ok(
        server.records.some((r) => r.method === 'PUT' && r.url === '/api/v1/runs/run-1'),
      )
    } finally {
      await server.close()
    }
  })

  it('uses distinct Idempotency-Key prefixes across reporter instances', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      return { status: 404, json: {} }
    })
    try {
      const a = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'shared-run',
        batchSize: 1,
      })
      const b = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'shared-run',
        batchSize: 1,
      })
      a.onBegin(config, emptySuite)
      b.onBegin(config, emptySuite)
      a.onTestEnd(realisticTest({ title: 'a' }), fakeResult('passed'))
      b.onTestEnd(realisticTest({ title: 'b' }), fakeResult('passed'))
      await a.onEnd({ status: 'passed' } as never)
      await b.onEnd({ status: 'passed' } as never)
      const keys = server.records
        .filter((r) => r.url.includes('/results/bulk'))
        .map((r) => r.idempotencyKey)
      assert.equal(keys.length, 2)
      assert.notEqual(keys[0], keys[1])
    } finally {
      await server.close()
    }
  })

  it('does not close a caller-supplied runId', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'external-run',
        closeRun: true,
        batchSize: 10,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.ok(!server.records.some((r) => r.method === 'PUT'))
    } finally {
      await server.close()
    }
  })

  it('maps each Playwright status onto the bulk row', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-status',
        batchSize: 10,
      })
      reporter.onBegin(config, emptySuite)
      const cases: [Parameters<typeof fakeResult>[0], string][] = [
        ['passed', 'passed'],
        ['failed', 'failed'],
        ['timedOut', 'failed'],
        ['skipped', 'blocked'],
        ['interrupted', 'failed'],
      ]
      for (const [pw] of cases) {
        reporter.onTestEnd(
          realisticTest({ title: pw }),
          fakeResult(pw, { message: 'Error: x' }),
        )
      }
      await reporter.onEnd({ status: 'passed' } as never)
      const body = server.records.find((r) => r.url.includes('/results/bulk'))
        ?.body as { results: { status: string }[] }
      assert.deepEqual(
        body.results.map((r) => r.status),
        cases.map(([, w]) => w),
      )
    } finally {
      await server.close()
    }
  })

  it('honors Retry-After seconds on 429 (capped to MAX_RETRY_DELAY_MS)', async () => {
    const sleeps: number[] = []
    let n = 0
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        n += 1
        if (n === 1) {
          return {
            status: 429,
            json: { error: 'rate' },
            headers: { 'retry-after': '3' },
          }
        }
        return okBulk()
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          runId: 'run-ra',
          batchSize: 1,
        },
        {},
        {
          sleep: async (ms) => {
            sleeps.push(ms)
          },
        },
      )
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(n, 2)
      assert.ok(sleeps.includes(3000), `expected 3000ms sleep, got ${sleeps}`)
    } finally {
      await server.close()
    }
  })

  it('retries 5xx with same Idempotency-Key; does not retry 4xx', async () => {
    const bulkHits: string[] = []
    let bulkCalls = 0
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        bulkCalls += 1
        bulkHits.push(String(req.headers['idempotency-key'] ?? ''))
        if (bulkCalls < 3) return { status: 503, json: { error: 'unavailable' } }
        return okBulk()
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          runId: 'run-retry',
          batchSize: 1,
        },
        {},
        { sleep: async () => undefined },
      )
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(bulkCalls, 3)
      assert.equal(new Set(bulkHits).size, 1)
    } finally {
      await server.close()
    }

    const four = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        return { status: 400, json: { error: 'bad' } }
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${four.port}`,
        token: 't',
        runId: 'run-4xx',
        batchSize: 1,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest({ title: 'a' }), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(
        four.records.filter((r) => r.url.includes('/results/bulk')).length,
        1,
      )
    } finally {
      await four.close()
    }
  })

  it('opens circuit after consecutive failures and skips onTestEnd work', async () => {
    let hits = 0
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        hits += 1
        return { status: 500, json: { error: 'x' } }
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          runId: 'run-circuit',
          batchSize: 1,
        },
        {},
        { sleep: async () => undefined },
      )
      reporter.onBegin(config, emptySuite)
      for (const title of ['a', 'b', 'c']) {
        reporter.onTestEnd(realisticTest({ title }), fakeResult('passed'))
        await new Promise((r) => setTimeout(r, 40))
      }
      const after = hits
      assert.ok(after >= 9, `expected ≥9 hits after 3 failed batches, got ${after}`)
      reporter.onTestEnd(realisticTest({ title: 'd' }), fakeResult('passed'))
      await new Promise((r) => setTimeout(r, 30))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(hits, after)
    } finally {
      await server.close()
    }
  })

  it('resets consecutive failure count after a success (N22)', async () => {
    // F(3 hits) → S(1) → F(3) → F(3) → F(3) = 13 hits when reset works.
    // Without reset the circuit opens after the 4th batch (10 hits) and drops the 5th.
    let n = 0
    const server = await startServer((req) => {
      if (!req.url?.includes('/results/bulk')) return { status: 404, json: {} }
      n += 1
      if (n <= 3) return { status: 503, json: {} }
      if (n === 4) return okBulk()
      return { status: 503, json: {} }
    })
    try {
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          runId: 'run-reset',
          batchSize: 1,
        },
        {},
        { sleep: async () => undefined },
      )
      reporter.onBegin(config, emptySuite)
      for (const title of ['a', 'b', 'c', 'd', 'e']) {
        reporter.onTestEnd(realisticTest({ title }), fakeResult('passed'))
        await new Promise((r) => setTimeout(r, 50))
      }
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(
        n,
        13,
        `expected 13 HTTP attempts with consecutive reset; got ${n}`,
      )
    } finally {
      await server.close()
    }
  })

  it('aborts hung requests via requestTimeoutMs (M20)', async () => {
    const server = await startServer(() => 'hang')
    try {
      const started = Date.now()
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          runId: 'run-hang-req',
          batchSize: 1,
          requestTimeoutMs: 80,
          onEndDeadlineMs: 2000,
        },
        {},
        { sleep: async () => undefined },
      )
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.ok(Date.now() - started < 1500)
    } finally {
      await server.close()
    }
  })

  it('returns from onEnd before per-request timeout when deadline is short (N7)', async () => {
    const server = await startServer(() => 'hang')
    try {
      const started = Date.now()
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-deadline',
        batchSize: 1,
        requestTimeoutMs: 5000,
        onEndDeadlineMs: 120,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      const elapsed = Date.now() - started
      assert.ok(elapsed < 2000, `deadline ineffective: ${elapsed}ms`)
    } finally {
      await server.close()
    }
  })

  it('unrefs flush timer and clearInterval on onEnd (N8/N9)', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      return { status: 404, json: {} }
    })
    const cleared: unknown[] = []
    const origClear = globalThis.clearInterval
    const origSet = globalThis.setInterval
    let created: ReturnType<typeof setInterval> | undefined
    globalThis.setInterval = ((fn: () => void, ms?: number) => {
      created = origSet(fn, ms)
      return created
    }) as typeof setInterval
    globalThis.clearInterval = ((id: unknown) => {
      cleared.push(id)
      return origClear(id as NodeJS.Timeout)
    }) as typeof clearInterval
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-timer',
        batchSize: 50,
        flushIntervalMs: 50,
      })
      reporter.onBegin(config, emptySuite)
      assert.ok(created)
      assert.equal(created!.hasRef(), false)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await new Promise((r) => setTimeout(r, 80))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.ok(
        cleared.includes(created),
        'onEnd must clearInterval the flush timer',
      )
    } finally {
      globalThis.clearInterval = origClear
      globalThis.setInterval = origSet
      await server.close()
    }
  })

  it('disables when token missing against a live server (M21)', async () => {
    const server = await startServer(() => okBulk())
    try {
      const reporter = new SuitrunReporter(
        { url: `http://127.0.0.1:${server.port}`, token: '', projectId: 'p' },
        {},
      )
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(server.records.length, 0)
    } finally {
      await server.close()
    }
  })

  it('strict fails only on unmatched keys', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        return okBulk([
          { index: 0, key: 'chromium > missing', reason: 'no_match' },
        ])
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-strict',
        batchSize: 10,
        strict: true,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('failed'))
      const end = await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(end.status, 'failed')
    } finally {
      await server.close()
    }
  })

  it('does not fail when Suitrun is unreachable even with strict', async () => {
    const reporter = new SuitrunReporter({
      url: 'http://127.0.0.1:9',
      token: 'tok',
      runId: 'run-x',
      batchSize: 1,
      requestTimeoutMs: 100,
      strict: true,
      onEndDeadlineMs: 400,
    })
    const started = Date.now()
    reporter.onBegin(config, emptySuite)
    reporter.onTestEnd(realisticTest(), fakeResult('passed'))
    const end = await reporter.onEnd({ status: 'passed' } as never)
    assert.deepEqual(end, {})
    assert.ok(Date.now() - started < 3000)
  })

  it('skips closeRun and strict when deadline drops results (R11)', async () => {
    const server = await startServer(() => 'hang')
    const warn = captureWarn()
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        projectId: 'proj-dead',
        batchSize: 1,
        closeRun: true,
        strict: true,
        requestTimeoutMs: 5000,
        onEndDeadlineMs: 80,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      const end = await reporter.onEnd({ status: 'passed' } as never)
      assert.deepEqual(end, {})
      assert.ok(!server.records.some((r) => r.method === 'PUT'))
      assert.ok(
        warn.lines.some((l) => /deadline reached; \d+ result\(s\) dropped/.test(l)),
        `missing dropped-count warning: ${warn.lines.join(' | ')}`,
      )
    } finally {
      warn.restore()
      await server.close()
    }
  })

  it('skips closeRun and strict after a failed batch (incomplete flush)', async () => {
    let closed = 0
    const server = await startServer((req) => {
      if (req.url?.includes('/projects/')) {
        return { status: 200, json: { id: 'run-inc' } }
      }
      if (req.url?.includes('/results/bulk')) {
        return { status: 500, json: { error: 'x' } }
      }
      if (req.method === 'PUT') {
        closed += 1
        return { status: 200, json: {} }
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter(
        {
          url: `http://127.0.0.1:${server.port}`,
          token: 't',
          projectId: 'proj-inc',
          batchSize: 1,
          closeRun: true,
          strict: true,
        },
        {},
        { sleep: async () => undefined },
      )
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await new Promise((r) => setTimeout(r, 80))
      const end = await reporter.onEnd({ status: 'passed' } as never)
      assert.deepEqual(end, {})
      assert.equal(closed, 0)
    } finally {
      await server.close()
    }
  })

  it('URL-encodes runId and projectId path segments', async () => {
    const server = await startServer((req) => {
      if (req.method === 'POST' && req.url?.includes('/projects/')) {
        assert.ok(req.url.includes('/projects/proj%2Fwith%20space/runs'))
        return { status: 200, json: { id: 'run/weird' } }
      }
      if (req.url?.includes('/results/bulk')) {
        assert.ok(req.url.includes('/runs/run%2Fweird/results/bulk'))
        return okBulk()
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        projectId: 'proj/with space',
        batchSize: 1,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.ok(server.records.some((r) => r.url.includes('/results/bulk')))
    } finally {
      await server.close()
    }
  })
})
