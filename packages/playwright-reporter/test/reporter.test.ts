import assert from 'node:assert/strict'
import http from 'node:http'
import { describe, it } from 'node:test'
import type {
  FullConfig,
  Suite,
  TestCase,
  TestResult,
} from '@playwright/test/reporter'
import SuitrunReporter from '../src/reporter.js'

type BulkBody = {
  results: { case_external_key?: string; status: string }[]
}

type Recorded = {
  method: string
  url: string
  idempotencyKey: string | null
  body: unknown
  at: number
}

function startServer(handler: (req: http.IncomingMessage, body: string) => {
  status: number
  json: unknown
}): Promise<{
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
        idempotencyKey: req.headers['idempotency-key']
          ? String(req.headers['idempotency-key'])
          : null,
        body,
        at: Date.now(),
      })
      const out = handler(req, raw)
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

function fakeTest(title: string, file: string): TestCase {
  const fileSuite = {
    type: 'file' as const,
    title: file,
    location: { file, line: 1, column: 1 },
    parent: undefined as Suite | undefined,
    suites: [],
    tests: [],
    project: () => undefined,
  }
  const describeSuite = {
    type: 'describe' as const,
    title: 'login',
    location: { file, line: 3, column: 1 },
    parent: fileSuite as unknown as Suite,
    suites: [],
    tests: [],
    project: () => undefined,
  }
  const projectSuite = {
    type: 'project' as const,
    title: 'chromium',
    parent: undefined as Suite | undefined,
    suites: [],
    tests: [],
    project: () => ({ name: 'chromium' }),
  }
  fileSuite.parent = projectSuite as unknown as Suite

  return {
    title,
    location: { file, line: 8, column: 3 },
    parent: describeSuite as unknown as Suite,
    outcome: () => 'unexpected',
    ok: () => false,
    titlePath: () => ['chromium', file, 'login', title],
  } as unknown as TestCase
}

function fakeResult(status: TestResult['status'], retry = 0): TestResult {
  return {
    status,
    duration: 12,
    retry,
    errors: status === 'failed' ? [{ message: 'boom\nmore' }] : [],
    attachments: [],
    parallelIndex: 0,
    workerIndex: 0,
    startTime: new Date(),
    stdout: [],
    stderr: [],
    steps: [],
    annotations: [],
    error: undefined,
  } as unknown as TestResult
}

const config = { rootDir: '/work' } as FullConfig
const emptySuite = {} as Suite

describe('SuitrunReporter live streaming', () => {
  it('batches during the run, sends Idempotency-Key, flushes onEnd, closes run', async () => {
    let createCount = 0
    const server = await startServer((req) => {
      if (req.method === 'POST' && req.url?.includes('/projects/')) {
        createCount += 1
        return { status: 200, json: { id: 'run-1' } }
      }
      if (req.method === 'POST' && req.url?.includes('/results/bulk')) {
        return {
          status: 200,
          json: {
            created: 1,
            matched: 1,
            unmatched: [],
            errors: [],
            dry_run: false,
            match: 'external_key_then_title',
            created_results: [],
          },
        }
      }
      if (req.method === 'PUT' && req.url === '/api/v1/runs/run-1') {
        return { status: 200, json: { id: 'run-1', status: 'closed' } }
      }
      return { status: 404, json: { error: 'missing' } }
    })

    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 'tok',
        projectId: 'proj-1',
        batchSize: 1,
        closeRun: true,
        requestTimeoutMs: 2000,
      })
      reporter.onBegin(config, emptySuite)
      // Let ensureRun start.
      await new Promise((r) => setTimeout(r, 20))

      const mid: number[] = []
      const test = fakeTest('shows an error banner', 'tests/login.spec.ts')
      reporter.onTestEnd(test, fakeResult('failed'))
      await new Promise((r) => setTimeout(r, 40))
      mid.push(server.records.filter((r) => r.url.includes('/results/bulk')).length)

      reporter.onTestEnd(
        fakeTest('second', 'tests/login.spec.ts'),
        fakeResult('passed'),
      )
      await new Promise((r) => setTimeout(r, 40))
      mid.push(server.records.filter((r) => r.url.includes('/results/bulk')).length)

      const end = await reporter.onEnd({ status: 'failed' } as never)
      assert.deepEqual(end, {})

      const bulks = server.records.filter((r) => r.url.includes('/results/bulk'))
      assert.ok(mid[0]! >= 1, 'first batch must arrive before onEnd')
      assert.ok(mid[1]! >= 2, 'second batch must arrive before onEnd')
      assert.equal(bulks.length, 2)
      assert.ok(bulks.every((r) => r.idempotencyKey?.startsWith('pw-reporter-run-1-')))
      assert.equal(createCount, 1)
      assert.ok(
        server.records.some(
          (r) => r.method === 'PUT' && r.url === '/api/v1/runs/run-1',
        ),
      )
      const first = bulks[0]!.body as BulkBody
      assert.equal(
        first.results[0]?.case_external_key,
        'chromium > tests/login.spec.ts > login > shows an error banner',
      )
    } finally {
      await server.close()
    }
  })

  it('reports unmatched keys and fails under strict', async () => {
    const server = await startServer((req) => {
      if (req.url?.includes('/results/bulk')) {
        return {
          status: 200,
          json: {
            created: 0,
            matched: 0,
            unmatched: [
              { index: 0, key: 'chromium > missing', reason: 'no_match' },
            ],
            errors: [],
            dry_run: false,
            match: 'external_key_then_title',
            created_results: [],
          },
        }
      }
      return { status: 404, json: {} }
    })
    try {
      const reporter = new SuitrunReporter({
        url: `http://127.0.0.1:${server.port}`,
        token: 'tok',
        runId: 'run-fixed',
        batchSize: 10,
        strict: true,
      })
      reporter.onBegin(config, emptySuite)
      reporter.onTestEnd(
        fakeTest('shows an error banner', 'tests/login.spec.ts'),
        fakeResult('failed'),
      )
      const end = await reporter.onEnd({ status: 'passed' } as never)
      assert.equal(end.status, 'failed')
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
    })
    const started = Date.now()
    reporter.onBegin(config, emptySuite)
    reporter.onTestEnd(
      fakeTest('shows an error banner', 'tests/login.spec.ts'),
      fakeResult('passed'),
    )
    const end = await reporter.onEnd({ status: 'passed' } as never)
    const elapsed = Date.now() - started
    assert.deepEqual(end, {})
    assert.ok(elapsed < 5000, `hung for ${elapsed}ms`)
  })
})
