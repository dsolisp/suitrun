export type SuitrunReporterOptions = {
  /** Suitrun origin (no trailing slash). Falls back to `SUITRUN_URL`. */
  url?: string
  /** Bearer token. Falls back to `SUITRUN_TOKEN`. */
  token?: string
  /**
   * Existing run id. Falls back to `SUITRUN_RUN_ID`.
   * When set, takes precedence over `projectId` (no create-run).
   */
  runId?: string
  /** Create a run when `runId` is omitted. Falls back to `SUITRUN_PROJECT_ID`. */
  projectId?: string
  /**
   * Bulk batch size before an automatic flush.
   * Default 10. Non-finite / omitted → 10. Clamped to 1..500.
   */
  batchSize?: number
  /** Per-request timeout in ms. Default 5000; clamped to 1..2_147_483_647. */
  requestTimeoutMs?: number
  /**
   * Fail the Playwright run when Suitrun returns unmatched `external_key`s.
   * Network/auth failures never fail the suite (graceful degradation).
   */
  strict?: boolean
  /**
   * Close the run on `onEnd` only when this reporter created it via `projectId`.
   * Caller-supplied `runId` is never closed (safe for sharded runs).
   */
  closeRun?: boolean
  /** Optional CI metadata attached to each bulk item. */
  env?: string
  commitSha?: string
  branch?: string
  /** Flush non-empty buffer on this interval (ms). Default 2000; clamped 1..2^31-1. */
  flushIntervalMs?: number
  /** Max time `onEnd` waits for in-flight flushes (ms). Default 15000; clamped 1..2^31-1. */
  onEndDeadlineMs?: number
}

export type ResolvedOptions = {
  url: string
  token: string
  runId: string | undefined
  projectId: string | undefined
  batchSize: number
  requestTimeoutMs: number
  strict: boolean
  closeRun: boolean
  env: string | undefined
  commitSha: string | undefined
  branch: string | undefined
  flushIntervalMs: number
  onEndDeadlineMs: number
}

const BATCH_MIN = 1
const BATCH_MAX = 500
const MS_MAX = 2_147_483_647

/** Empty / whitespace-only option values fall through to env. */
export function resolveOptions(
  options: SuitrunReporterOptions = {},
  env: NodeJS.ProcessEnv = process.env,
): ResolvedOptions {
  const url = stripTrailingSlashes(pick(options.url, env.SUITRUN_URL) ?? '')
  const token = pick(options.token, env.SUITRUN_TOKEN) ?? ''
  // runId wins over projectId when both resolve (incl. env).
  const runId = pick(options.runId, env.SUITRUN_RUN_ID)
  const projectId = runId
    ? undefined
    : pick(options.projectId, env.SUITRUN_PROJECT_ID)
  return {
    url,
    token,
    runId,
    projectId,
    batchSize: clampBatch(options.batchSize),
    requestTimeoutMs: clampMs(options.requestTimeoutMs, 5000),
    strict: options.strict === true,
    closeRun: options.closeRun === true,
    env: blankToUndef(options.env),
    commitSha: blankToUndef(options.commitSha),
    branch: blankToUndef(options.branch),
    flushIntervalMs: clampMs(options.flushIntervalMs, 2000),
    onEndDeadlineMs: clampMs(options.onEndDeadlineMs, 15_000),
  }
}

function pick(
  option: string | undefined,
  envValue: string | undefined,
): string | undefined {
  const fromOpt = option?.trim()
  if (fromOpt) return fromOpt
  const fromEnv = envValue?.trim()
  return fromEnv || undefined
}

function blankToUndef(value: string | undefined): string | undefined {
  const t = value?.trim()
  return t ? t : undefined
}

function stripTrailingSlashes(url: string): string {
  return url.replace(/\/+$/, '')
}

function clampBatch(value: number | undefined): number {
  if (value === undefined || !Number.isFinite(value)) return 10
  const n = Math.trunc(value)
  if (n < BATCH_MIN) return BATCH_MIN
  if (n > BATCH_MAX) return BATCH_MAX
  return n
}

function clampMs(value: number | undefined, fallback: number): number {
  if (value === undefined || !Number.isFinite(value) || value < 1) {
    return fallback
  }
  return Math.min(Math.trunc(value), MS_MAX)
}
