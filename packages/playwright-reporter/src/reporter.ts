import {
  createSuitrunClient,
  unwrap,
  type Schemas,
  type SuitrunClient,
} from '@suitrun/api-client'
import type {
  FullConfig,
  FullResult,
  Reporter,
  Suite,
  TestCase,
  TestResult,
} from '@playwright/test/reporter'
import { externalKeyForTest, keyPartsFromTest } from './live-key.js'
import {
  resolveOptions,
  type ResolvedOptions,
  type SuitrunReporterOptions,
} from './options.js'
import { durationMs, mapStatus, retryToAttempt } from './status.js'

type BulkItem = Schemas['BulkResultItem']
type Unmatched = Schemas['BulkIngestResponse']['unmatched'][number]

/**
 * Live Playwright reporter: streams finished tests to
 * `POST /api/v1/runs/{id}/results/bulk` in small batches.
 *
 * Artifacts (screenshot/trace/video) are left to `suitrun-cli import-playwright`
 * or the GitHub Action — this reporter posts result rows only so the run UI/SSE
 * updates during the suite.
 */
export default class SuitrunReporter implements Reporter {
  private readonly options: ResolvedOptions
  private client: SuitrunClient | undefined
  private runId: string | undefined
  private rootDir = process.cwd()
  private queue: BulkItem[] = []
  private batchSeq = 0
  private flushChain: Promise<void> = Promise.resolve()
  private disabled = false
  private loggedTransportError = false
  private unmatched: Unmatched[] = []
  private configError: string | undefined

  constructor(options: SuitrunReporterOptions = {}) {
    this.options = resolveOptions(options)
  }

  printsToStdio(): boolean {
    return false
  }

  onBegin(config: FullConfig, _suite: Suite): void {
    this.rootDir = config.rootDir || process.cwd()
    if (!this.options.url || !this.options.token) {
      this.configError =
        '@suitrun/playwright-reporter: set url/token (or SUITRUN_URL / SUITRUN_TOKEN)'
      this.disabled = true
      console.warn(this.configError)
      return
    }
    if (!this.options.runId && !this.options.projectId) {
      this.configError =
        '@suitrun/playwright-reporter: set runId or projectId (or SUITRUN_RUN_ID / SUITRUN_PROJECT_ID)'
      this.disabled = true
      console.warn(this.configError)
      return
    }
    this.client = createSuitrunClient({
      baseUrl: this.options.url,
      getToken: () => this.options.token,
      fetch: timedFetch(this.options.requestTimeoutMs),
    })
    this.runId = this.options.runId
    this.flushChain = this.ensureRun()
  }

  onTestEnd(test: TestCase, result: TestResult): void {
    if (this.disabled) return
    const parts = keyPartsFromTest(test, this.rootDir)
    if (!parts.title && !parts.file && !parts.project) return

    const errors = result.errors ?? []
    const status = mapStatus(result.status, errors.length > 0)
    const comment =
      status === 'failed' ? firstErrorLine(errors) : ''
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
      raw_failure:
        status === 'failed' && errors.length > 0
          ? {
              message: errors.map((e) => e.message).filter(Boolean).join('\n') || null,
              stack: errors.map((e) => e.stack).filter(Boolean).join('\n') || null,
            }
          : null,
    }
    this.queue.push(item)
    if (this.queue.length >= this.options.batchSize) {
      this.enqueueFlush()
    }
  }

  async onEnd(_result: FullResult): Promise<{ status?: FullResult['status'] }> {
    if (!this.disabled) {
      this.enqueueFlush()
      await this.flushChain
      if (this.options.closeRun && this.runId && this.client && !this.disabled) {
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

    if (this.options.strict && this.unmatched.length > 0) {
      return { status: 'failed' }
    }
    return {}
  }

  private enqueueFlush(): void {
    const batch = this.queue.splice(0, this.queue.length)
    if (batch.length === 0) return
    this.flushChain = this.flushChain.then(() => this.flush(batch))
  }

  private async ensureRun(): Promise<void> {
    if (this.runId || !this.client || !this.options.projectId) return
    await this.safe(async () => {
      const run = await unwrap(
        this.client!.POST('/api/v1/projects/{project_id}/runs', {
          params: { path: { project_id: this.options.projectId! } },
          body: {
            name: `playwright-${Date.now()}`,
            include_all: true,
          },
        }),
      )
      this.runId = run.id
    })
  }

  private async flush(batch: BulkItem[]): Promise<void> {
    if (this.disabled || !this.client) return
    await this.ensureRun()
    if (!this.runId) return

    const seq = ++this.batchSeq
    const idempotencyKey = `pw-reporter-${this.runId}-${seq}`
    await this.safe(async () => {
      const res = await unwrap(
        this.client!.POST('/api/v1/runs/{id}/results/bulk', {
          params: { path: { id: this.runId! } },
          body: { results: batch },
          headers: { 'Idempotency-Key': idempotencyKey },
        }),
      )
      if (res.unmatched?.length) {
        this.unmatched.push(...res.unmatched)
      }
    })
  }

  private async safe(fn: () => Promise<void>): Promise<void> {
    try {
      await fn()
    } catch (err) {
      this.noteTransportError(err)
    }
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

function firstErrorLine(
  errors: { message?: string }[],
): string {
  for (const error of errors) {
    const line = (error.message ?? '').split('\n')[0]?.trim()
    if (line) return line
  }
  return ''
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
