export type SuitrunReporterOptions = {
  /** Suitrun origin (no trailing slash). Falls back to `SUITRUN_URL`. */
  url?: string
  /** Bearer token. Falls back to `SUITRUN_TOKEN`. */
  token?: string
  /** Existing run id. Falls back to `SUITRUN_RUN_ID`. */
  runId?: string
  /** Create a run when `runId` is omitted. Falls back to `SUITRUN_PROJECT_ID`. */
  projectId?: string
  /** Bulk batch size before an automatic flush. Default 10. */
  batchSize?: number
  /** Per-request timeout in ms. Default 5000. */
  requestTimeoutMs?: number
  /** Fail the Playwright run when unmatched keys remain. Default false. */
  strict?: boolean
  /** Close the run on `onEnd`. Default false. */
  closeRun?: boolean
  /** Optional CI metadata attached to each bulk item. */
  env?: string
  commitSha?: string
  branch?: string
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
}

export function resolveOptions(
  options: SuitrunReporterOptions = {},
  env: NodeJS.ProcessEnv = process.env,
): ResolvedOptions {
  const url = (options.url ?? env.SUITRUN_URL ?? '').replace(/\/$/, '')
  const token = options.token ?? env.SUITRUN_TOKEN ?? ''
  const runId = options.runId ?? env.SUITRUN_RUN_ID
  const projectId = options.projectId ?? env.SUITRUN_PROJECT_ID
  const batchSize = options.batchSize ?? 10
  const requestTimeoutMs = options.requestTimeoutMs ?? 5000
  return {
    url,
    token,
    runId: runId?.trim() || undefined,
    projectId: projectId?.trim() || undefined,
    batchSize: batchSize > 0 ? Math.trunc(batchSize) : 10,
    requestTimeoutMs: requestTimeoutMs > 0 ? Math.trunc(requestTimeoutMs) : 5000,
    strict: options.strict === true,
    closeRun: options.closeRun === true,
    env: options.env,
    commitSha: options.commitSha,
    branch: options.branch,
  }
}
