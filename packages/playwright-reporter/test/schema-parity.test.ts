/**
 * Compile-time OpenAPI conformance for reporter DTOs.
 * Runs via `tsc -p tsconfig.parity.json` (npm run typecheck) — not at runtime.
 */
import type { components } from '@suitrun/api-client'
import type { RawFailureFields } from '../src/failure.js'
import type { BulkItem, Unmatched } from '../src/reporter.js'

type OpenApiBulk = components['schemas']['BulkResultItem']
type OpenApiUnmatched = components['schemas']['UnmatchedItem']
type OpenApiRaw = components['schemas']['RawFailure']

type Extends<A, B> = [A] extends [B] ? true : false
type Bidirectional<A, B> = Extends<A, B> extends true
  ? Extends<B, A> extends true
    ? true
    : false
  : false

const _bulkOk: Bidirectional<BulkItem, OpenApiBulk> = true
const _unmatchedOk: Bidirectional<Unmatched, OpenApiUnmatched> = true
const _rawOk: Bidirectional<RawFailureFields, OpenApiRaw> = true

void _bulkOk
void _unmatchedOk
void _rawOk
