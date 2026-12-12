/** Match `suitrun-cli` `RAW_TEXT_LIMIT` / `cap_raw_failure` / `readable_comment`. */
export const RAW_TEXT_LIMIT = 64 * 1024

/** CSI (`ESC [ … final`) and OSC (`ESC ] … BEL` / `ESC \`). */
const ANSI_RE =
  // eslint-disable-next-line no-control-regex
  /\u001b\[[0-?]*[ -/]*[@-~]|\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)/g

export function stripAnsi(value: string): string {
  return value.replace(ANSI_RE, '')
}

/**
 * Cap by UTF-8 byte length (Rust `String::len`), never splitting a code point.
 * Lone UTF-16 surrogates are scrubbed via `toWellFormed` at the call site.
 */
export function capText(value: string, limit: number): string {
  const bytes = new TextEncoder().encode(value)
  if (bytes.length <= limit) return value
  let end = limit
  while (end > 0 && (bytes[end]! & 0xc0) === 0x80) {
    end -= 1
  }
  const sliced = new TextDecoder('utf-8', { fatal: false }).decode(
    bytes.subarray(0, end),
  )
  return `${sliced}\n…[truncated]`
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

/**
 * Same rules as `suitrun-cli` `infer_error_type`.
 * Caller must pass already-stripped text (ANSI is stripped once at ingest).
 */
export function inferErrorType(source: string): string | undefined {
  const head = firstLine(source).split(':')[0]?.trim() ?? ''
  if (!head || head.length > 100) return undefined
  const ident = [...head].every(
    (c) =>
      (c >= 'A' && c <= 'Z') ||
      (c >= 'a' && c <= 'z') ||
      (c >= '0' && c <= '9') ||
      c === '_' ||
      c === '.',
  )
  const named = head.endsWith('Error') || head.endsWith('Exception')
  return ident && named ? head : undefined
}

/**
 * Short comment. Inputs should already be ANSI-stripped (once at ingest).
 */
export function readableComment(
  failureType: string | undefined,
  message: string | undefined,
  stack: string | undefined,
): string {
  const msg = message ? firstLine(message) : ''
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
    text = firstLine(stack ?? '')
  }
  return truncateChars(text.trim(), 500).toWellFormed()
}

/** Wire-format raw_failure (`type` matches OpenAPI / serde rename). */
export type RawFailureFields = {
  type?: string | null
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
    // Strip ANSI once here — never again in infer / comment / cap.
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
    type: failureType ?? null,
    message: messages.length
      ? wellFormedCap(messages.join('\n---\n'), RAW_TEXT_LIMIT)
      : null,
    stack: stacks.length
      ? wellFormedCap(stacks.join('\n---\n'), RAW_TEXT_LIMIT)
      : null,
    stdout: stdout ? wellFormedCap(stdout, RAW_TEXT_LIMIT) : null,
    stderr: stderr ? wellFormedCap(stderr, RAW_TEXT_LIMIT) : null,
  }
  if (!raw.type && !raw.message && !raw.stack && !raw.stdout && !raw.stderr) {
    return null
  }
  return raw
}

function wellFormedCap(value: string, limit: number): string {
  return capText(value.toWellFormed(), limit)
}

function blankToNone(value: string): string | undefined {
  const trimmed = value.trim()
  return trimmed ? trimmed : undefined
}
