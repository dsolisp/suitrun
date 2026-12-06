/** UI-only helpers. Wire types live in `@suitrun/api-client` (`Schemas`). */

export type ExecutionStatus =
  | 'passed'
  | 'failed'
  | 'blocked'
  | 'retest'
  | 'untested'

export function asExecutionStatus(value: string): ExecutionStatus {
  switch (value) {
    case 'passed':
    case 'failed':
    case 'blocked':
    case 'retest':
    case 'untested':
      return value
    default:
      return 'untested'
  }
}
