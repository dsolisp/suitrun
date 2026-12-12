import {
  createSuitrunClient,
  SuitrunApiError,
  unwrap,
  type Schemas,
  type SuitrunClient,
} from '@suitrun/api-client'
import { randomUUID } from 'node:crypto'
import type {
  FullConfig,
  FullResult,
  Reporter,
  Suite,
  TestCase,
  TestResult,
} from '@playwright/test/reporter'
import { buildRawFailure, readableComment } from './failure.js'
import { externalKeyForTest, keyPartsFromTest } from './live-key.js'
import {
  resolveOptions,
  type ResolvedOptions,
  type SuitrunReporterOptions,
} from './options.js'
import { durationMs, mapStatus, retryToAttempt } from './status.js'

type BulkItem = Schemas['BulkResultItem']
type Unmatched = Schemas['BulkIngestResponse']['unmatched'][number]

const MAX_RETRIES = 2
const CIRCUIT_FAILURES = 3

/**
 * Live Playwright reporter: streams finished tests to
 * `POST /api/v1/runs/{id}/results/bulk` in small batches.
 *
 * Artifacts (screenshot/trace/video) are left to `suitrun-cli import-playwright`
 * or the GitHub Action — this reporter posts result rows only so the run UI/SSE
 * updates during the suite.
 *
 * `strict` only fails the Playwright run for unmatched `external_key`s returned
 * by Suitrun. Network/auth failures degrade gracefully and never fail the suite.
 *
 * `closeRun` closes only runs this reporter created via `projectId`. A caller
 * `runId` (typical for sharded CI) is never closed here.
 */
export default class SuitrunReporter implements Reporter {
  private readonly options: ResolvedOptions
  private readonly instanceId = randomUUID()
  private client: SuitrunClient | undefined
  private runId: string | undefined
  private createdRun = false
  private rootDir = process.cwd()
  private queue: BulkItem[] = []
  private batchSeq = 0
  private flushChain: Promise<void> = Promise.resolve()
  private disabled = false
  private circuitOpen = false
  private consecutiveFailures = 0
  private loggedTransportError = false
  private unmatched: Unmatched[] = []
  private flushTimer: NodeJS.Timeout | undefined

  constructor(
    options: SuitrunReporterOptions = {},
    env: NodeJS.ProcessEnv = process.env,
  ) {
    this.options = resolveOptions(options, env)
  }

  printsToStdio(): boolean {
    return false
  }

  onBegin(config: FullConfig, _suite: Suite): void {
    this.rootDir = config.rootDir || process.cwd()
    if (!this.options.url || !this.options.token) {
      this.disabled = true
      console.warn(
        '@suitrun/playwright-reporter: set url/token (or SUITRUN_URL / SUITRUN_TOKEN)',
      )
      return
    }
    if (!this.options.runId && !this.options.projectId) {
      this.disabled = true
      console.warn(
        '@suitrun/playwright-reporter: set runId or projectId (or SUITRUN_RUN_ID / SUITRUN_PROJECT_ID)',
      )
      return
    }
    this.client = createSuitrunClient({
      baseUrl: this.options.url,
      getToken: () => this.options.token,
      fetch: timedFetch(this.options.requestTimeoutMs),
    })
    this.runId = this.options.runId
    this.flushChain = this.ensureRun()
    this.flushTimer = setInterval(() => {
      if (this.queue.length > 0) this.enqueueFlush()
    }, this.options.flushIntervalMs)
    this.flushTimer.unref()
  }

  onTestEnd(test: TestCase, result: TestResult): void {
    if (this.disabled) return
    const parts = keyPartsFromTest(test, this.rootDir)
    if (!parts.title && !parts.file && !parts.project) return

    const errors = result.errors ?? []
    const status = mapStatus(result.status, errors.length > 0)
    const stdout = stdioText(result.stdout)
    const stderr = stdioText(result.stderr)
    const raw =
      status === 'failed'
        ? buildRawFailure({ errors, stdout, stderr })
        : null
    const comment =
      status === 'failed'
        ? readableComment(
            raw?.failure_type ?? undefined,
            raw?.message ?? undefined,
            raw?.stack ?? undefined,
          )
        : ''
    const item: BulkItem = {
      case_external_key: externalKeyForTest(test, this.rootDir),
      case_title: parts.title,
      status,
      comment,
      elapsed_ms: durationMs(result.duration) ?? null,
      attempt: retryToAttempt(result.retry) ?? null,
      env: this.options.env ?? null,
      commit_sha: this.options.commitSha ?? null,
      branch: this.options.branch ?? null,
      raw_failure: raw,
    }
    this.queue.push(item)
    if (this.queue.length >= this.options.batchSize) {
      this.enqueueFlush()
    }
  }

  async onEnd(_result: FullResult): Promise<{ status?: FullResult['status'] }> {
    if (this.flushTimer) {
      clearInterval(this.flushTimer)
      this.flushTimer = undefined
    }

    if (!this.disabled) {
      this.enqueueFlush()
      await withDeadline(this.flushChain, this.options.onEndDeadlineMs)
      if (
        this.options.closeRun &&
        this.createdRun &&
        this.runId &&
        this.client &&
        !this.circuitOpen
      ) {
        await this.safe(async () => {
          await unwrap(
            this.client!.PUT('/api/v1/runs/{id}', {
              params: { path: { id: this.runId! } },
              body: { status: 'closed' },
            }),
          )
        })
      }
    }

    if (this.unmatched.length > 0) {
      console.warn(
        `@suitrun/playwright-reporter: ${this.unmatched.length} unmatched external key(s)`,
      )
      for (const row of this.unmatched.slice(0, 20)) {
        console.warn(`  - [${row.index}] ${row.key ?? '(no key)'}: ${row.reason}`)
      }
    }

    // strict: unmatched keys only — never network/auth failures.
    if (this.options.strict && this.unmatched.length > 0) {
      return { status: 'failed' }
    }
    return {}
  }

  private enqueueFlush(): void {
    if (this.circuitOpen) {
      this.queue.length = 0
      return
    }
    const batch = this.queue.splice(0, this.queue.length)
    if (batch.length === 0) return
    this.flushChain = this.flushChain.then(() => this.flush(batch))
  }

  private async ensureRun(): Promise<void> {
    if (this.runId || !this.client || !this.options.projectId || this.circuitOpen) {
      return
    }
    await this.safe(async () => {
      const run = await this.withRetry(async () =>
        unwrap(
          this.client!.POST('/api/v1/projects/{project_id}/runs', {
            params: { path: { project_id: this.options.projectId! } },
            body: {
              name: `playwright-${Date.now()}`,
              include_all: true,
            },
          }),
        ),
      )
      this.runId = run.id
      this.createdRun = true
    })
  }

  private async flush(batch: BulkItem[]): Promise<void> {
    if (this.disabled || !this.client || this.circuitOpen) return
    await this.ensureRun()
    if (!this.runId || this.circuitOpen) return

    const seq = ++this.batchSeq
    const idempotencyKey = `pw-reporter-${this.runId}-${this.instanceId}-${seq}`
    await this.safe(async () => {
      const res = await this.withRetry(async () =>
        unwrap(
          this.client!.POST('/api/v1/runs/{id}/results/bulk', {
            params: { path: { id: this.runId! } },
            body: { results: batch },
            headers: { 'Idempotency-Key': idempotencyKey },
          }),
        ),
      )
      if (res.unmatched?.length) {
        this.unmatched.push(...res.unmatched)
      }
    })
  }

  /** Retry transient errors with the same Idempotency-Key; never retry 4xx. */
  private async withRetry<T>(fn: () => Promise<T>): Promise<T> {
    let lastErr: unknown
    for (let attempt = 0; attempt <= MAX_RETRIES; attempt++) {
      try {
        const value = await fn()
        this.consecutiveFailures = 0
        return value
      } catch (err) {
        lastErr = err
        if (err instanceof SuitrunApiError) {
          if (err.status === 401 || err.status === 403) {
            this.tripCircuit(err)
            throw err
          }
          if (err.status >= 400 && err.status < 500) {
            throw err
          }
        }
        if (attempt < MAX_RETRIES) {
          await sleep(50 * (attempt + 1))
          continue
        }
      }
    }
    throw lastErr
  }

  private async safe(fn: () => Promise<void>): Promise<void> {
    try {
      await fn()
    } catch (err) {
      this.consecutiveFailures += 1
      this.noteTransportError(err)
      if (
        this.consecutiveFailures >= CIRCUIT_FAILURES ||
        (err instanceof SuitrunApiError &&
          (err.status === 401 || err.status === 403))
      ) {
        this.tripCircuit(err)
      }
    }
  }

  private tripCircuit(err: unknown): void {
    if (this.circuitOpen) return
    this.circuitOpen = true
    this.queue.length = 0
    this.noteTransportError(err)
  }

  private noteTransportError(err: unknown): void {
    if (this.loggedTransportError) return
    this.loggedTransportError = true
    const message = err instanceof Error ? err.message : String(err)
    console.warn(
      `@suitrun/playwright-reporter: Suitrun request failed (${message}); further errors suppressed`,
    )
  }
}

function stdioText(
  chunks: TestResult['stdout'] | TestResult['stderr'] | undefined,
): string {
  if (!chunks || !Array.isArray(chunks)) return ''
  let out = ''
  for (const chunk of chunks) {
    if (typeof chunk === 'string') out += chunk
    else if (chunk && typeof chunk === 'object' && 'text' in chunk) {
      out += String((chunk as { text?: string }).text ?? '')
    }
  }
  return out
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

async function withDeadline<T>(promise: Promise<T>, ms: number): Promise<T | undefined> {
  let timer: NodeJS.Timeout | undefined
  try {
    return await Promise.race([
      promise,
      new Promise<undefined>((resolve) => {
        timer = setTimeout(() => resolve(undefined), ms)
        timer.unref()
      }),
    ])
  } finally {
    if (timer) clearTimeout(timer)
  }
}

function timedFetch(timeoutMs: number): typeof fetch {
  return (input, init) => {
    const signal = AbortSignal.timeout(timeoutMs)
    const merged =
      init?.signal == null
        ? { ...init, signal }
        : {
            ...init,
            signal: AbortSignal.any([init.signal, signal]),
          }
    return fetch(input, merged)
  }
}
