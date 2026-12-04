import { useCallback, useEffect, useMemo, useState } from 'react'
import { Link, useParams, useSearch } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { MOCK_USER } from '@/api/mock'
import type { Attachment, ExecutionStatus, RunCase } from '@/api/types'
import { CaseStepsList } from '@/components/cases/CaseStepsList'
import { StepFieldImages } from '@/components/cases/StepFieldImages'
import { StatusBadge } from '@/components/StatusBadge'
import { Button } from '@/components/ui/button'
import { Select } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { workspace } from '@/lib/store'
import { useWorkspace } from '@/lib/useWorkspace'
import { cn } from '@/lib/utils'

const STATUS_KEYS: Record<string, ExecutionStatus> = {
  p: 'passed',
  f: 'failed',
  b: 'blocked',
  r: 'retest',
}

const ASSIGNEES = [
  { id: 'u-1', name: 'Daniel Solis' },
  { id: 'u-2', name: 'Alex Rivera' },
  { id: 'u-3', name: 'Sam Chen' },
]

export function ExecutionPage() {
  const { t } = useTranslation()
  const { runId } = useParams({ from: '/_app/runs/$runId' })
  const { status: statusFilter } = useSearch({ from: '/_app/runs/$runId' })
  const data = useWorkspace()
  const run = data.runs.find((r) => r.id === runId) ?? data.runs[0]!

  const items = useMemo(() => {
    const all = data.runCases.filter((rc) => rc.runId === run.id)
    if (!statusFilter) return all
    return all.filter((rc) => rc.status === statusFilter)
  }, [data.runCases, run.id, statusFilter])

  const [index, setIndex] = useState(0)
  const [commentOpen, setCommentOpen] = useState(false)
  const [comment, setComment] = useState('')
  const [assignOpen, setAssignOpen] = useState(false)

  useEffect(() => {
    setIndex(0)
  }, [run.id, statusFilter])

  const current = items[index]
  const detail = useMemo(
    () => data.cases.find((c) => c.id === current?.caseId),
    [current, data.cases],
  )

  const persist = useCallback(
    (runCaseId: string, patch: Partial<RunCase>) => {
      workspace.updateRunCase(runCaseId, patch)
    },
    [],
  )

  const setStatus = useCallback(
    (status: ExecutionStatus) => {
      if (!current) return
      persist(current.id, { status })
      if (status === 'failed' || status === 'blocked') {
        setCommentOpen(true)
        setComment(current.comment ?? '')
      }
    },
    [current, persist],
  )

  const move = useCallback(
    (delta: number) => {
      setIndex((i) => Math.min(Math.max(i + delta, 0), items.length - 1))
      setCommentOpen(false)
      setAssignOpen(false)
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
      } else if (key === 'a') {
        e.preventDefault()
        setAssignOpen((v) => !v)
      } else if (key === 'q') {
        e.preventDefault()
        setCommentOpen((v) => !v)
        setComment(current?.comment ?? '')
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [current?.comment, move, setStatus])

  if (!current) {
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

  const assigneeName =
    ASSIGNEES.find((a) => a.id === current.assigneeId)?.name ??
    MOCK_USER.displayName

  function addEvidence(file: Attachment) {
    persist(current.id, {
      evidence: [...(current.evidence ?? []), file],
    })
  }

  function removeEvidence(id: string) {
    persist(current.id, {
      evidence: (current.evidence ?? []).filter((e) => e.id !== id),
    })
  }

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
              <StatusBadge status={item.status} />
              <span className="truncate font-mono text-[11px]">
                {item.caseKey}
              </span>
            </button>
          ))}
        </aside>

        <section className="min-h-0 overflow-auto p-4">
          <div className="mb-3 flex items-start justify-between gap-3">
            <div>
              <Link
                to="/cases/$caseId"
                params={{ caseId: current.caseId }}
                className="font-mono text-xs text-accent hover:underline"
              >
                {current.caseKey}
              </Link>
              <h2 className="text-base font-semibold">{current.title}</h2>
            </div>
            <StatusBadge status={current.status} />
          </div>
          {detail?.precondition && (
            <p className="mb-3 text-xs text-fg-muted">{detail.precondition}</p>
          )}
          <CaseStepsList steps={detail?.steps ?? []} />

          {(current.status === 'failed' ||
            current.status === 'blocked' ||
            (current.evidence?.length ?? 0) > 0) && (
            <div className="mt-4 space-y-2 rounded-md border border-border p-3">
              <div className="text-[11px] font-medium uppercase tracking-wide text-fg-muted">
                {t('execution.evidence')}
              </div>
              <StepFieldImages
                attachments={current.evidence ?? []}
                editable
                onAdd={addEvidence}
                onRemove={removeEvidence}
              />
            </div>
          )}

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
                variant={current.status === status ? 'default' : 'outline'}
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
              onClick={() => {
                setCommentOpen((v) => !v)
                setComment(current.comment ?? '')
              }}
            >
              Comment (Q)
            </Button>
            <Button
              variant="ghost"
              onClick={() => setAssignOpen((v) => !v)}
            >
              Assign (A)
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
                  persist(current.id, { comment })
                  setCommentOpen(false)
                }}
              >
                {t('common.save')}
              </Button>
            </div>
          )}

          {assignOpen && (
            <div className="mt-3 space-y-2 rounded-md border border-border p-3">
              <Select
                value={current.assigneeId ?? MOCK_USER.id}
                onChange={(e) => {
                  persist(current.id, { assigneeId: e.target.value })
                  setAssignOpen(false)
                }}
              >
                {ASSIGNEES.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name}
                  </option>
                ))}
              </Select>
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
              <dt className="text-fg-muted">{t('execution.assignee')}</dt>
              <dd>{assigneeName}</dd>
            </div>
            <div>
              <dt className="text-fg-muted">{t('execution.comment')}</dt>
              <dd className="text-xs">{current.comment || '—'}</dd>
            </div>
          </dl>
        </aside>
      </div>
    </div>
  )
}
