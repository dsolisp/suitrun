/** Map Playwright result status → Suitrun status (same rules as suitrun-cli). */
export function mapStatus(status: string, hasErrors: boolean): string {
  switch (status) {
    case 'passed':
      return 'passed'
    case 'skipped':
      return 'blocked'
    case 'failed':
    case 'timedOut':
    case 'timedout':
    case 'interrupted':
      return 'failed'
    case '':
      return hasErrors ? 'failed' : 'passed'
    default:
      return 'failed'
  }
}

export function retryToAttempt(retry: number | undefined): number | undefined {
  if (retry === undefined || retry < 0) return undefined
  if (!Number.isFinite(retry)) return undefined
  return Math.min(Math.trunc(retry) + 1, 2_147_483_647)
}

export function durationMs(duration: number | undefined): number | undefined {
  if (duration === undefined || !Number.isFinite(duration) || duration < 0) {
    return undefined
  }
  return Math.min(Math.round(duration), 2_147_483_647)
}
