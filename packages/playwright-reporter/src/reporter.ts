import { randomUUID } from 'node:crypto'
import type {
  FullConfig,
  FullResult,
  Reporter,
  Suite,
  TestCase,
  TestResult,
} from '@playwright/test/reporter'
import {
  buildRawFailure,
  readableComment,
  type RawFailureFields,
} from './failure.js'
import {
  createHttpClient,
  MAX_RETRY_DELAY_MS,
  retryAfterMs,
  SuitrunHttpError,
  type HttpClient,
} from './http.js'
import { externalKeyForTest, keyPartsFromTest } from './live-key.js'
import {
  resolveOptions,
  type ResolvedOptions,
  type SuitrunReporterOptions,
} from './options.js'
import { durationMs, mapStatus, retryToAttempt } from './status.js'

/** Self-contained bulk row (wire-compatible with OpenAPI BulkResultItem). */
export type BulkItem = {
  case_external_key?: string | null
  case_title?: string | null
  status: string
  comment?: string
  elapsed_ms?: number | null
  attempt?: number | null
  env?: string | null
  commit_sha?: string | null
  branch?: string | null
  error_signature?: string | null
  test_id?: string | null
  raw_failure?: RawFailureFields | null
}

/** Self-contained unmatched row (wire-compatible with OpenAPI UnmatchedItem). */
export type Unmatched = {
  index: number
  key?: string | null
  reason: string
}

const MAX_RETRIES = 2
const CIRCUIT_FAILURES = 3
/** Trip the circuit even if consecutive resets, so a flaky server cannot drag forever. */
export const TOTAL_FAILURE_CAP = 20

/** Injectable for tests (backoff / deadline). */
export type ReporterDeps = {
  sleep?: (ms: number) => Promise<void>
  now?: () => number
  fetch?: typeof fetch
}

/**
 * Live Playwright reporter: streams finished tests to
 * `POST /api/v1/runs/{id}/results/bulk` in small batches.
 *
 * Artifacts stay with `suitrun-cli import-playwright` / the GitHub Action.
 *
 * `strict` only fails on unmatched `external_key`s from Suitrun.
 * Network/auth failures degrade gracefully and never fail the suite.
 *
 * `closeRun` closes only runs this reporter created via `projectId`.
 */
export default class SuitrunReporter implements Reporter {
  private readonly options: ResolvedOptions
  private readonly instanceId = randomUUID()
  private readonly sleep: (ms: number) => Promise<void>
  private readonly now: () => number
  private readonly fetchImpl: typeof fetch
  private client: HttpClient | undefined
  private runId: string | undefined
  private createdRun = false
  private rootDir = process.cwd()
  private queue: BulkItem[] = []
  private batchSeq = 0
  private flushChain: Promise<void> = Promise.resolve()
  private circuitOpen = false
  private consecutiveFailures = 0
  private totalFailures = 0
  private loggedTransportError = false
  private unmatched: Unmatched[] = []
  private flushTimer: NodeJS.Timeout | undefined
  private incompleteFlush = false
  private inFlightCount = 0

  constructor(
    options: SuitrunReporterOptions = {},
    env: NodeJS.ProcessEnv = process.env,
    deps: ReporterDeps = {},
  ) {
    this.options = resolveOptions(options, env)
    this.sleep = deps.sleep ?? defaultSleep
    this.now = deps.now ?? Date.now
    this.fetchImpl = deps.fetch ?? fetch
  }

  printsToStdio(): boolean {
    return false
  }

  onBegin(config: FullConfig, _suite: Suite): void {
    this.rootDir = config.rootDir || process.cwd()
    if (!this.options.url || !this.options.token) {
      console.warn(
        '@suitrun/playwright-reporter: set url/token (or SUITRUN_URL / SUITRUN_TOKEN)',
      )
      return
    }
    if (!this.options.runId && !this.options.projectId) {
      console.warn(
        '@suitrun/playwright-reporter: set runId or projectId (or SUITRUN_RUN_ID / SUITRUN_PROJECT_ID)',
      )
      return
    }
    const client = createHttpClient({
      baseUrl: this.options.url,
      token: this.options.token,
      fetch: timedFetch(this.options.requestTimeoutMs, this.fetchImpl),
    })
    this.client = client
    this.runId = this.options.runId
    this.flushChain = this.ensureRun(client)
    this.flushTimer = setInterval(() => {
      if (this.queue.length > 0) this.enqueueFlush()
    }, this.options.flushIntervalMs)
    this.flushTimer.unref()
  }

  onTestEnd(test: TestCase, result: TestResult): void {
    if (!this.client || this.circuitOpen) return
    const parts = keyPartsFromTest(test, this.rootDir)
    if (!parts.title && !parts.file && !parts.project) return

    const errors = result.errors ?? []
    const status = mapStatus(result.status, errors.length > 0)
    const stdout = stdioText(result.stdout)
    const stderr = stdioText(result.stderr)
    const raw =
      status === 'failed' ? buildRawFailure({ errors, stdout, stderr }) : null
    const comment =
      status === 'failed'
        ? readableComment(
            raw?.type ?? undefined,
            raw?.message ?? undefined,
            raw?.stack ?? undefined,
          )
        : ''
    this.queue.push({
      case_external_key: externalKeyForTest(test, this.rootDir).toWellFormed(),
      case_title: parts.title.toWellFormed(),
      status,
      comment,
      elapsed_ms: durationMs(result.duration) ?? null,
      attempt: retryToAttempt(result.retry) ?? null,
      env: this.options.env ?? null,
      commit_sha: this.options.commitSha ?? null,
      branch: this.options.branch ?? null,
      raw_failure: raw,
    })
    if (this.queue.length >= this.options.batchSize) {
      this.enqueueFlush()
    }
  }

  async onEnd(_result: FullResult): Promise<{ status?: FullResult['status'] }> {
    if (this.flushTimer) {
      clearInterval(this.flushTimer)
      this.flushTimer = undefined
    }

    const client = this.client
    if (client) {
      this.enqueueFlush()
      const finished = await withDeadline(
        this.flushChain,
        this.options.onEndDeadlineMs,
      )
      if (!finished) {
        // Queue was already drained into in-flight batches by enqueueFlush.
        this.incompleteFlush = true
        console.warn(
          `@suitrun/playwright-reporter: onEnd deadline reached; ${this.inFlightCount} result(s) dropped`,
        )
      }
      if (
        this.options.closeRun &&
        this.createdRun &&
        this.runId &&
        !this.incompleteFlush
      ) {
        await this.safe(async () => {
          await client.putJson(
            `/api/v1/runs/${encodeURIComponent(this.runId!)}`,
            { status: 'closed' },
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

    if (
      this.options.strict &&
      this.unmatched.length > 0 &&
      !this.incompleteFlush
    ) {
      return { status: 'failed' }
    }
    return {}
  }

  private enqueueFlush(): void {
    if (this.circuitOpen) {
      this.queue.length = 0
      return
    }
    const client = this.client
    if (!client) {
      this.queue.length = 0
      return
    }
    const batch = this.queue.splice(0, this.queue.length)
    if (batch.length === 0) return
    this.inFlightCount += batch.length
    this.flushChain = this.flushChain.then(() =>
      this.flush(client, batch).finally(() => {
        this.inFlightCount -= batch.length
      }),
    )
  }

  private async ensureRun(client: HttpClient): Promise<void> {
    if (this.runId || !this.options.projectId || this.circuitOpen) {
      return
    }
    await this.safe(async () => {
      const run = await this.withRetry(async () => {
        const body = await client.postJson<{ id?: unknown }>(
          `/api/v1/projects/${encodeURIComponent(this.options.projectId!)}/runs`,
          { name: `playwright-${this.now()}`, include_all: true },
        )
        if (typeof body?.id !== 'string' || body.id.length === 0) {
          // Well-formed 2xx with no id — do not retry or reset the failure streak.
          throw Object.assign(new Error('createRun response missing id'), {
            noRetry: true as const,
          })
        }
        return { id: body.id }
      })
      this.runId = run.id
      this.createdRun = true
    })
  }

  private async flush(client: HttpClient, batch: BulkItem[]): Promise<void> {
    if (this.circuitOpen) return
    await this.ensureRun(client)
    // ensureRun failure / tripCircuit already set incompleteFlush when !runId.
    if (!this.runId || this.circuitOpen) return

    const seq = ++this.batchSeq
    const idempotencyKey = `pw-reporter-${this.runId}-${this.instanceId}-${seq}`
    await this.safe(async () => {
      const res = await this.withRetry(() =>
        client.postJson<{ unmatched?: Unmatched[] }>(
          `/api/v1/runs/${encodeURIComponent(this.runId!)}/results/bulk`,
          { results: batch },
          { 'Idempotency-Key': idempotencyKey },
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
        if (err instanceof SuitrunHttpError) {
          if (err.status === 401 || err.status === 403) {
            this.tripCircuit(err)
            throw err
          }
          if (err.status >= 400 && err.status < 500 && err.status !== 429) {
            throw err
          }
          if (attempt < MAX_RETRIES) {
            const retryMs =
              retryAfterMs(err.headers, MAX_RETRY_DELAY_MS) ?? backoffMs(attempt)
            await this.sleep(retryMs)
            continue
          }
        } else if (
          err &&
          typeof err === 'object' &&
          'noRetry' in err &&
          (err as { noRetry?: boolean }).noRetry
        ) {
          throw err
        } else if (attempt < MAX_RETRIES) {
          await this.sleep(backoffMs(attempt))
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
      this.totalFailures += 1
      this.incompleteFlush = true
      this.noteTransportError(err)
      if (
        this.consecutiveFailures >= CIRCUIT_FAILURES ||
        this.totalFailures >= TOTAL_FAILURE_CAP ||
        (err instanceof SuitrunHttpError &&
          (err.status === 401 || err.status === 403))
      ) {
        this.tripCircuit(err)
      }
    }
  }

  private tripCircuit(err: unknown): void {
    if (this.circuitOpen) return
    this.circuitOpen = true
    this.incompleteFlush = true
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

function backoffMs(attempt: number): number {
  // 50, 100, … ms (tests inject sleep; no jitter — keeps retries deterministic).
  return 50 * (attempt + 1)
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

function defaultSleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

/** Wall-clock deadline — not the injectable backoff sleep (tests stub that). */
export async function withDeadline(
  promise: Promise<void>,
  ms: number,
): Promise<boolean> {
  let settled = false
  let timer: ReturnType<typeof setTimeout> | undefined
  const guarded = promise.then(
    () => {
      settled = true
    },
    () => {
      settled = true
    },
  )
  try {
    await Promise.race([
      guarded,
      new Promise<void>((resolve) => {
        timer = setTimeout(resolve, ms)
        timer.unref?.()
      }),
    ])
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
  return settled
}

function timedFetch(timeoutMs: number, baseFetch: typeof fetch): typeof fetch {
  return (input, init) => {
    const signal = AbortSignal.timeout(timeoutMs)
    const merged =
      init?.signal == null
        ? { ...init, signal }
        : {
            ...init,
            signal: AbortSignal.any([init.signal, signal]),
          }
    return baseFetch(input, merged)
  }
}
