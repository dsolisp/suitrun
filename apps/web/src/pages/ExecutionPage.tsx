import { useCallback, useEffect, useMemo, useState } from 'react'
import { Link, useParams, useSearch } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import {
  useCase,
  useRecordResult,
  useRun,
  useRunCompare,
  useRuns,
  useRunTests,
} from '@/api/queries'
import { asExecutionStatus, type ExecutionStatus } from '@/api/types'
import { CaseStepsList } from '@/components/cases/CaseStepsList'
import { StatusBadge } from '@/components/StatusBadge'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'

const COMPARE_BUCKETS = [
  'newly_failing',
  'fixed',
  'still_failing',
  'only_in_head',
  'only_in_base',
] as const

const STATUS_KEYS: Record<string, ExecutionStatus> = {
  p: 'passed',
  f: 'failed',
  b: 'blocked',
  r: 'retest',
}

export function ExecutionPage() {
  const { t } = useTranslation()
  const { runId } = useParams({ from: '/_app/runs/$runId' })
  const { status: statusFilter } = useSearch({ from: '/_app/runs/$runId' })
  const runQuery = useRun(runId)
  const testsQuery = useRunTests(runId)
  const record = useRecordResult(runId)
  const [baseRunId, setBaseRunId] = useState('')
  const runsQuery = useRuns(runQuery.data?.project_id ?? '')
  const compareQuery = useRunCompare(runId, baseRunId)

  const run = runQuery.data
  const items = useMemo(() => {
    const all = testsQuery.data?.items ?? []
    if (!statusFilter) return all
    return all.filter(
      (rc) => asExecutionStatus(rc.latest_status) === statusFilter,
    )
  }, [testsQuery.data?.items, statusFilter])

  const [index, setIndex] = useState(0)
  const [commentOpen, setCommentOpen] = useState(false)
  const [comment, setComment] = useState('')

  const bucketLabel = (bucket: string) => {
    switch (bucket) {
      case 'newly_failing':
        return t('execution.bucketNewlyFailing')
      case 'fixed':
        return t('execution.bucketFixed')
      case 'still_failing':
        return t('execution.bucketStillFailing')
      case 'only_in_head':
        return t('execution.bucketOnlyHead')
      case 'only_in_base':
        return t('execution.bucketOnlyBase')
      default:
        return bucket
    }
  }

  useEffect(() => {
    setIndex(0)
  }, [runId, statusFilter])

  const current = items[index]
  const caseQuery = useCase(current?.case_id ?? '')

  const setStatus = useCallback(
    (status: ExecutionStatus) => {
      if (!current) return
      void record.mutateAsync({
        testId: current.id,
        body: { status, comment: comment || undefined },
      })
      if (status === 'failed' || status === 'blocked') {
        setCommentOpen(true)
      }
    },
    [comment, current, record],
  )

  const move = useCallback(
    (delta: number) => {
      setIndex((i) => Math.min(Math.max(i + delta, 0), items.length - 1))
      setCommentOpen(false)
    },
    [items.length],
  )

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return

      const key = e.key.toLowerCase()
      if (STATUS_KEYS[key]) {
        e.preventDefault()
        setStatus(STATUS_KEYS[key])
        return
      }
      if (key === 'j') {
        e.preventDefault()
        move(1)
      } else if (key === 'k') {
        e.preventDefault()
        move(-1)
      } else if (key === 'q') {
        e.preventDefault()
        setCommentOpen((v) => !v)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [move, setStatus])

  if (runQuery.isLoading || testsQuery.isLoading) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

  if (!run || !current) {
    return (
      <div className="space-y-3 p-4">
        <Link to="/runs" className="text-xs text-accent hover:underline">
          ← {t('nav.runs')}
        </Link>
        <p className="text-fg-muted">
          {statusFilter
            ? t('execution.emptyFilter', { status: statusFilter })
            : t('common.empty')}
        </p>
      </div>
    )
  }

  const detail = caseQuery.data
  const steps = (detail?.steps ?? []).map((s, i) => ({
    id: s.id,
    position: s.position ?? i,
    action: s.action,
    expected: s.expected,
  }))

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 items-center justify-between border-b border-border px-4">
        <div>
          <Link to="/runs" className="text-xs text-accent hover:underline">
            ← {t('nav.runs')}
          </Link>
          <h1 className="text-sm font-semibold">
            {t('execution.title')}: {run.name}
          </h1>
        </div>
        <div className="flex items-center gap-3">
          {statusFilter && (
            <Link
              to="/runs/$runId"
              params={{ runId: run.id }}
              search={{ status: undefined }}
              className="text-xs text-accent hover:underline"
            >
              {t('execution.clearFilter')}
            </Link>
          )}
          <Link
            to="/runs/$runId/triage"
            params={{ runId: run.id }}
            className="text-xs text-accent hover:underline"
          >
            {t('execution.openTriage')}
          </Link>
          <p className="hidden text-[11px] text-fg-muted lg:block">
            {t('execution.shortcuts')}
          </p>
        </div>
      </div>

      <div className="grid min-h-0 flex-1 grid-cols-[260px_minmax(0,1fr)_280px]">
        <aside className="min-h-0 overflow-auto border-r border-border">
          {items.map((item, i) => (
            <button
              key={item.id}
              type="button"
              onClick={() => setIndex(i)}
              className={cn(
                'flex h-8 w-full items-center gap-2 border-b border-border px-2 text-left hover:bg-border/30',
                i === index && 'bg-accent/10',
              )}
            >
              <StatusBadge status={item.latest_status} />
              <span className="truncate font-mono text-[11px]">
                {item.external_key}
              </span>
            </button>
          ))}
        </aside>

        <section className="min-h-0 overflow-auto p-4">
          <div className="mb-3 flex items-start justify-between gap-3">
            <div>
              <Link
                to="/cases/$caseId"
                params={{ caseId: current.case_id }}
                className="font-mono text-xs text-accent hover:underline"
              >
                {current.external_key}
              </Link>
              <h2 className="text-base font-semibold">
                {detail?.title ?? current.external_key}
              </h2>
            </div>
            <StatusBadge status={current.latest_status} />
          </div>
          {detail?.preconditions && (
            <p className="mb-3 text-xs text-fg-muted">{detail.preconditions}</p>
          )}
          <CaseStepsList steps={steps} />

          <div className="mt-4 flex flex-wrap gap-2">
            {(
              [
                ['passed', 'P'],
                ['failed', 'F'],
                ['blocked', 'B'],
                ['retest', 'R'],
              ] as const
            ).map(([status, key]) => (
              <Button
                key={status}
                variant={
                  asExecutionStatus(current.latest_status) === status
                    ? 'default'
                    : 'outline'
                }
                onClick={() => setStatus(status)}
              >
                {t(`status.${status}`)} ({key})
              </Button>
            ))}
            <Button variant="ghost" onClick={() => move(-1)}>
              Prev (K)
            </Button>
            <Button variant="ghost" onClick={() => move(1)}>
              Next (J)
            </Button>
            <Button
              variant="ghost"
              onClick={() => setCommentOpen((v) => !v)}
            >
              Comment (Q)
            </Button>
          </div>

          {commentOpen && (
            <div className="mt-3 space-y-2 rounded-md border border-border p-3">
              <Textarea
                value={comment}
                onChange={(e) => setComment(e.target.value)}
                placeholder={t('execution.commentPlaceholder')}
                autoFocus
              />
              <Button
                size="sm"
                onClick={() => {
                  void record.mutateAsync({
                    testId: current.id,
                    body: {
                      status: asExecutionStatus(current.latest_status),
                      comment,
                    },
                  })
                  setCommentOpen(false)
                }}
              >
                {t('common.save')}
              </Button>
            </div>
          )}
        </section>

        <aside className="min-h-0 overflow-auto border-l border-border p-3">
          <h3 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('execution.session')}
          </h3>
          <dl className="space-y-2 text-[13px]">
            <div>
              <dt className="text-fg-muted">{t('execution.position')}</dt>
              <dd>
                {index + 1} / {items.length}
              </dd>
            </div>
            <div>
              <dt className="text-fg-muted">{t('execution.comment')}</dt>
              <dd className="text-xs">{comment || '—'}</dd>
            </div>
          </dl>

          <h3 className="mb-2 mt-6 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('execution.compareWith')}
          </h3>
          <Select
            value={baseRunId}
            onChange={(e) => setBaseRunId(e.target.value)}
            aria-label={t('execution.compareWith')}
          >
            <option value="">{t('execution.compareNone')}</option>
            {(runsQuery.data?.items ?? [])
              .filter((r) => r.id !== runId)
              .map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
          </Select>
          {baseRunId && (
            <div className="mt-3 space-y-3 text-[12px]">
              {compareQuery.isLoading ? (
                <p className="text-fg-muted">{t('common.loading')}</p>
              ) : !compareQuery.data?.items.length ? (
                <p className="text-fg-muted">{t('execution.compareEmpty')}</p>
              ) : (
                COMPARE_BUCKETS.map((bucket) => {
                  const rows = compareQuery.data!.items.filter(
                    (i) => i.bucket === bucket,
                  )
                  if (!rows.length) return null
                  return (
                    <div key={bucket}>
                      <div className="mb-1 font-medium text-fg-muted">
                        {bucketLabel(bucket)} ({rows.length})
                      </div>
                      <ul className="space-y-1">
                        {rows.map((row) => (
                          <li key={row.case_id} className="font-mono text-[11px]">
                            <Link
                              to="/cases/$caseId"
                              params={{ caseId: row.case_id }}
                              className="text-accent hover:underline"
                            >
                              {row.external_key}
                            </Link>
                            <span className="text-fg-muted">
                              {' '}
                              {row.head_status ?? '—'} / {row.base_status ?? '—'}
                              {row.flaky_or_quarantined
                                ? ` (${t('execution.flakyOrQuarantined')})`
                                : ''}
                            </span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )
                })
              )}
            </div>
          )}
        </aside>
      </div>
    </div>
  )
}
