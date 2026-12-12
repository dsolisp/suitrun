/** Match `suitrun-cli` `RAW_TEXT_LIMIT` / `cap_raw_failure` / `readable_comment`. */
export const RAW_TEXT_LIMIT = 64 * 1024

const ANSI_RE = /\u001b\[[0-9;]*m/g

export function stripAnsi(value: string): string {
  return value.replace(ANSI_RE, '')
}

export function capText(value: string, limit: number): string {
  if (value.length <= limit) return value
  let end = limit
  while (end > 0 && (value.charCodeAt(end) & 0xc0) === 0x80) {
    end -= 1
  }
  return `${value.slice(0, end)}\n…[truncated]`
}

export function firstLine(value: string): string {
  const line = value.split(/\r?\n/, 1)[0] ?? ''
  return line.trim()
}

export function truncateChars(value: string, maxChars: number): string {
  const chars = [...value]
  if (chars.length <= maxChars) return value
  return `${chars.slice(0, Math.max(0, maxChars - 1)).join('')}…`
}

export function inferErrorType(source: string): string | undefined {
  const line = firstLine(stripAnsi(source))
  const m = /^([A-Za-z][A-Za-z0-9_.$]*)\s*:/.exec(line)
  return m?.[1]
}

export function readableComment(
  failureType: string | undefined,
  message: string | undefined,
  stack: string | undefined,
): string {
  const msg = message ? firstLine(stripAnsi(message)) : ''
  const ty = failureType?.trim() || undefined
  const cleanMsg = msg || undefined
  let text: string
  if (ty && cleanMsg) {
    const prefix = `${ty}:`
    text =
      cleanMsg.startsWith(prefix) || cleanMsg === ty
        ? cleanMsg
        : `${ty}: ${cleanMsg}`
  } else if (cleanMsg) {
    text = cleanMsg
  } else if (ty) {
    text = ty
  } else {
    text = firstLine(stripAnsi(stack ?? ''))
  }
  return truncateChars(text.trim(), 500)
}

export type RawFailureFields = {
  failure_type?: string | null
  message?: string | null
  stack?: string | null
  stdout?: string | null
  stderr?: string | null
}

export function buildRawFailure(input: {
  errors: { message?: string; stack?: string }[]
  stdout?: string
  stderr?: string
}): RawFailureFields | null {
  const messages: string[] = []
  const stacks: string[] = []
  let failureType: string | undefined
  for (const error of input.errors) {
    const message = stripAnsi(error.message ?? '').trim()
    const stack = stripAnsi(error.stack ?? '').trim()
    if (!message && !stack) continue
    if (!failureType) {
      failureType = inferErrorType(message || stack)
    }
    if (message) messages.push(message)
    if (stack) stacks.push(stack)
  }
  const stdout = blankToNone(stripAnsi(input.stdout ?? ''))
  const stderr = blankToNone(stripAnsi(input.stderr ?? ''))
  const raw: RawFailureFields = {
    failure_type: failureType ?? null,
    message: messages.length ? capText(messages.join('\n---\n'), RAW_TEXT_LIMIT) : null,
    stack: stacks.length ? capText(stacks.join('\n---\n'), RAW_TEXT_LIMIT) : null,
    stdout: stdout ? capText(stdout, RAW_TEXT_LIMIT) : null,
    stderr: stderr ? capText(stderr, RAW_TEXT_LIMIT) : null,
  }
  if (
    !raw.failure_type &&
    !raw.message &&
    !raw.stack &&
    !raw.stdout &&
    !raw.stderr
  ) {
    return null
  }
  if (raw.failure_type) {
    raw.failure_type = capText(raw.failure_type, 200)
  }
  return raw
}

function blankToNone(value: string): string | undefined {
  const trimmed = value.trim()
  return trimmed ? trimmed : undefined
}
