import assert from 'node:assert/strict'
import http from 'node:http'
import { describe, it } from 'node:test'
import type { FullConfig, Suite } from '@playwright/test/reporter'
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
  ) => { status: number; json: unknown } | 'hang',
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
      if (out === 'hang') {
        // Never respond — exercise timeouts / onEnd deadline.
        return
      }
      res.writeHead(out.status, { 'content-type': 'application/json' })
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
          new Promise((r, j) => server.close((err) => (err ? j(err) : r()))),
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

describe('SuitrunReporter', () => {
  it('streams batches before onEnd with unique Idempotency-Keys and Bearer auth', async () => {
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
      await new Promise((r) => setTimeout(r, 30))

      reporter.onTestEnd(
        realisticTest({ title: 'shows an error banner' }),
        fakeResult('failed', {
          message: 'Error: boom',
          retry: 0,
          duration: 15,
        }),
      )
      await new Promise((r) => setTimeout(r, 40))
      const mid = server.records.filter((r) => r.url.includes('/results/bulk'))
        .length
      assert.ok(mid >= 1, 'batch must arrive before onEnd')

      reporter.onTestEnd(
        realisticTest({ title: 'second' }),
        fakeResult('passed', { duration: 8 }),
      )
      const end = await reporter.onEnd({ status: 'failed' } as never)
      assert.deepEqual(end, {})

      const bulks = server.records.filter((r) => r.url.includes('/results/bulk'))
      assert.equal(bulks.length, 2)
      assert.equal(createCount, 1)
      assert.ok(bulks.every((r) => r.authorization === 'Bearer secret-tok'))
      assert.ok(
        bulks.every((r) =>
          r.idempotencyKey?.startsWith('pw-reporter-run-1-'),
        ),
      )
      assert.notEqual(bulks[0]!.idempotencyKey, bulks[1]!.idempotencyKey)
      assert.ok(
        server.records.some(
          (r) => r.method === 'PUT' && r.url === '/api/v1/runs/run-1',
        ),
        'closeRun closes reporter-created run',
      )
      const first = bulks[0]!.body as {
        results: {
          case_external_key: string
          status: string
          attempt: number
          elapsed_ms: number
          comment: string
          raw_failure: { message: string } | null
        }[]
      }
      assert.equal(
        first.results[0]?.case_external_key,
        'chromium > tests/login.spec.ts > login > shows an error banner',
      )
      assert.equal(first.results[0]?.status, 'failed')
      assert.equal(first.results[0]?.attempt, 1)
      assert.equal(first.results[0]?.elapsed_ms, 15)
      assert.equal(first.results[0]?.comment, 'Error: boom')
      assert.equal(first.results[0]?.raw_failure?.message, 'Error: boom')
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
      assert.ok(keys[0]?.includes('shared-run'))
      assert.ok(keys[1]?.includes('shared-run'))
    } finally {
      await server.close()
    }
  })

  it('does not close a caller-supplied runId even when closeRun is true', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      if (req.method === 'PUT') return { status: 200, json: { status: 'closed' } }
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
      assert.ok(
        !server.records.some((r) => r.method === 'PUT'),
        'must not close caller-supplied runId',
      )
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
      for (const [pw, want] of cases) {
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

  it('waits for createRun before flushing early onTestEnd results', async () => {
    const records: Recorded[] = []
    let createStarted = 0
    const delayed = http.createServer((req, res) => {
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
        if (req.method === 'POST' && req.url?.includes('/projects/')) {
          createStarted += 1
          setTimeout(() => {
            res.writeHead(200, { 'content-type': 'application/json' })
            res.end(JSON.stringify({ id: 'run-slow' }))
          }, 80)
          return
        }
        if (req.url?.includes('/results/bulk')) {
          res.writeHead(200, { 'content-type': 'application/json' })
          res.end(JSON.stringify(okBulk().json))
          return
        }
        res.writeHead(404)
        res.end('{}')
      })
    })
    const port = await new Promise<number>((resolve, reject) => {
      delayed.listen(0, '127.0.0.1', () => {
        const addr = delayed.address()
        if (!addr || typeof addr === 'string') reject(new Error('port'))
        else resolve(addr.port)
      })
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${port}`,
        token: 't',
        projectId: 'proj',
        batchSize: 1,
        requestTimeoutMs: 2000,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest({ title: 'early' }), fakeResult('passed'))
      await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(createStarted, 1)
      const bulks = records.filter((r) => r.url.includes('/results/bulk'))
      assert.equal(bulks.length, 1)
      assert.ok(
        records.findIndex((r) => r.url.includes('/projects/')) <
          records.findIndex((r) => r.url.includes('/results/bulk')),
      )
    } finally {
      await new Promise<void>((r, j) => delayed.close((e) => (e ? j(e) : r())))
    }
  })

  it('retries 5xx with the same Idempotency-Key and does not retry 4xx', async () => {
    const bulkHits: string[] = []
    let bulkCalls = 0
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        bulkCalls += 1
        const key = String(req.headers['idempotency-key'] ?? '')
        bulkHits.push(key)
        if (bulkCalls < 3) {
          return { status: 503, json: { error: 'unavailable' } }
        }
        return okBulk()
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-retry',
        batchSize: 1,
        requestTimeoutMs: 2000,
      })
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
      const hits = four.records.filter((r) => r.url.includes('/results/bulk'))
      // 4xx must not be retried (single attempt for the batch).
      assert.equal(hits.length, 1)
    } finally {
      await four.close()
    }
  })

  it('trips circuit on 401 and logs transport errors once', async () => {
    const warns: string[] = []
    const original = console.warn
    console.warn = (...args: unknown[]) => {
      warns.push(args.map(String).join(' '))
    }
    const server = await startServer(() => ({
      status: 401,
      json: { error: 'nope' },
    }))
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-401',
        batchSize: 1,
      })
      reporter.onBegin(config, emptySuite)
      for (let i = 0; i < 5; i++) {
        reporter.onTestEnd(
          realisticTest({ title: `t${i}` }),
          fakeResult('passed'),
        )
        await new Promise((r) => setTimeout(r, 20))
      }
      await reporter.onEnd({ status: 'passed' } as never)
      const hits = server.records.filter((r) => r.url.includes('/results/bulk'))
      assert.ok(hits.length <= 2)
      assert.equal(
        warns.filter((w) => w.includes('Suitrun request failed')).length,
        1,
      )
    } finally {
      console.warn = original
      await server.close()
    }
  })

  it('honors onEnd deadline against a hanging server', async () => {
    const server = await startServer(() => 'hang')
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-hang',
        batchSize: 1,
        requestTimeoutMs: 200,
        onEndDeadlineMs: 400,
      })
      const started = Date.now()
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      const end = await reporter.onEnd({ status: 'passed' } as never)
      const elapsed = Date.now() - started
      assert.deepEqual(end, {})
      assert.ok(elapsed < 3000, `onEnd hung for ${elapsed}ms`)
    } finally {
      await server.close()
    }
  })

  it('does not fail or hang when Suitrun is unreachable', async () => {
    const reporter = new SuitrunReporter({
      url: 'http://127.0.0.1:9',
      token: 'tok',
      runId: 'run-x',
      batchSize: 1,
      requestTimeoutMs: 200,
      closeRun: true,
      strict: true,
      onEndDeadlineMs: 800,
    })
    const started = Date.now()
    reporter.onBegin(config, emptySuite)
    reporter.onTestEnd(realisticTest(), fakeResult('passed'))
    const end = await reporter.onEnd({ status: 'passed' } as never)
    assert.deepEqual(end, {})
    assert.ok(Date.now() - started < 5000)
  })

  it('strict fails only on unmatched keys, not transport errors', async () => {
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

  it('disables cleanly when misconfigured (zero HTTP calls)', async () => {
    const server = await startServer(() => okBulk())
    try {
      const reporter = new SuitrunReporter(
        { url: '', token: '', projectId: 'proj' },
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

  it('flushes on interval before batchSize is reached', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) return okBulk()
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 't',
        runId: 'run-timer',
        batchSize: 50,
        flushIntervalMs: 50,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(realisticTest(), fakeResult('passed'))
      await new Promise((r) => setTimeout(r, 120))
      const mid = server.records.filter((r) => r.url.includes('/results/bulk'))
        .length
      assert.ok(mid >= 1, 'timer flush should post before onEnd')
      await reporter.onEnd({ status: 'passed' } as never)
    } finally {
      await server.close()
    }
  })
})
