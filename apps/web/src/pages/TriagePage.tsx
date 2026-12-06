import { useMemo, useState } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import {
  useCluster,
  useCreateClusterDefect,
  useOverrideClusterLabel,
  useRun,
  useRunClusters,
  statusCounts,
  useRunSummary,
  useSuggestQuarantine,
} from '@/api/queries'
import { StatusBadge } from '@/components/StatusBadge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import {
  Dialog,
  DialogBody,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { cn } from '@/lib/utils'

type Cluster = Schemas['ClusterRecord']
type LabelValue = Schemas['Label']

const LABELS: LabelValue[] = [
  'product_bug',
  'automation_issue',
  'environment',
  'flaky',
]

function snippet(text: string, n = 160) {
  const t = text.trim()
  return t.length <= n ? t : `${t.slice(0, n)}…`
}

function flakeSignal(stats: unknown): string | null {
  if (!stats || typeof stats !== 'object') return null
  const s = stats as Record<string, unknown>
  if (s.is_flaky_candidate === true) return 'flaky candidate'
  if (s.consistently_failing === true) return 'consistently failing'
  return null
}

function labelCaption(c: Cluster, labels: {
  human: string
  model: string
  shadow: string
  unlabeled: string
}) {
  if (c.effective_label) {
    const conf =
      c.label_confidence != null
        ? ` (${Math.round(c.label_confidence * 100)}%)`
        : ''
    const src = c.label_source === 'human' ? labels.human : labels.model
    return `${c.effective_label}${conf} · ${src}`
  }
  if (c.label_status === 'shadow') return labels.shadow
  return labels.unlabeled
}

async function downloadArtifact(
  resultId: string,
  artifactId: string,
  filename: string,
) {
  const token = localStorage.getItem('suitrun.token')
  const res = await fetch(
    `/api/v1/results/${resultId}/artifacts/${artifactId}`,
    { headers: token ? { Authorization: `Bearer ${token}` } : {} },
  )
  if (!res.ok) return
  const blob = await res.blob()
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  a.click()
  URL.revokeObjectURL(url)
}

export function TriagePage() {
  const { t } = useTranslation()
  const { runId } = useParams({ from: '/_app/runs/$runId/triage' })
  const runQuery = useRun(runId)
  const summaryQuery = useRunSummary(runId)
  const clustersQuery = useRunClusters(runId, {
    pollWhileEmpty: runQuery.data?.status === 'closed',
  })
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const clusters = clustersQuery.data?.items ?? []
  const activeId = selectedId ?? clusters[0]?.id ?? null
  const detailQuery = useCluster(activeId ?? '')

  const failedCount = useMemo(() => {
    const counts = statusCounts(summaryQuery.data?.by_status)
    return counts.failed ?? 0
  }, [summaryQuery.data?.by_status])

  const [overrideOpen, setOverrideOpen] = useState(false)
  const [defectOpen, setDefectOpen] = useState(false)
  const [quarantineOpen, setQuarantineOpen] = useState(false)
  const [overrideLabel, setOverrideLabel] = useState<LabelValue>('product_bug')
  const [overrideReason, setOverrideReason] = useState('')
  const [defectUrl, setDefectUrl] = useState('')
  const [defectTitle, setDefectTitle] = useState('')
  const [quarantineReason, setQuarantineReason] = useState('')

  const overrideMut = useOverrideClusterLabel(runId)
  const defectMut = useCreateClusterDefect(runId)
  const quarantineMut = useSuggestQuarantine(runId)
  const captions = {
    human: t('triage.human'),
    model: t('triage.model'),
    shadow: t('triage.shadow'),
    unlabeled: t('triage.unlabeled'),
  }

  const run = runQuery.data
  const detail = detailQuery.data
  const cluster = detail?.cluster

  if (runQuery.isLoading || clustersQuery.isLoading) {
    return <div className="p-4 text-sm text-fg-muted">{t('common.loading')}</div>
  }

  if (!run) {
    return (
      <div className="space-y-3 p-4">
        <Link to="/runs" className="text-xs text-accent hover:underline">
          ← {t('nav.runs')}
        </Link>
        <p className="text-fg-muted">{t('common.empty')}</p>
      </div>
    )
  }

  let emptyMessage: string | null = null
  if (clusters.length === 0) {
    if (run.status !== 'closed') {
      emptyMessage = t('triage.closeRunFirst')
    } else if (failedCount === 0) {
      emptyMessage = t('triage.zeroFailures')
    } else if (clustersQuery.isFetching) {
      emptyMessage = t('triage.inProgress')
    } else {
      emptyMessage = t('triage.inProgress')
    }
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 items-center justify-between border-b border-border px-4">
        <div>
          <div className="flex gap-3 text-xs">
            <Link to="/runs" className="text-accent hover:underline">
              ← {t('nav.runs')}
            </Link>
            <Link
              to="/runs/$runId"
              params={{ runId: run.id }}
              search={{ status: undefined }}
              className="text-accent hover:underline"
            >
              {t('execution.title')}
            </Link>
          </div>
          <h1 className="text-sm font-semibold">
            {t('triage.title')}: {run.name}
          </h1>
        </div>
      </div>

      {emptyMessage ? (
        <p className="p-4 text-sm text-fg-muted">{emptyMessage}</p>
      ) : (
        <div className="grid min-h-0 flex-1 grid-cols-[minmax(280px,360px)_minmax(0,1fr)]">
          <aside className="min-h-0 overflow-auto border-r border-border">
            {clusters.map((c) => {
              const flake = flakeSignal(c.flake_stats)
              return (
                <button
                  key={c.id}
                  type="button"
                  onClick={() => setSelectedId(c.id)}
                  className={cn(
                    'w-full border-b border-border px-3 py-2 text-left hover:bg-border/30',
                    c.id === activeId && 'bg-accent/10',
                  )}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-[11px] text-fg-muted">
                      {c.signature.slice(0, 12)}
                    </span>
                    <span className="text-[11px] text-fg-muted">×{c.size}</span>
                  </div>
                  <div className="mt-0.5 text-xs font-medium">
                    {labelCaption(c, captions)}
                  </div>
                  {flake && (
                    <div className="mt-0.5 text-[11px] text-status-retest">
                      {flake}
                    </div>
                  )}
                  <p className="mt-1 line-clamp-2 font-mono text-[11px] text-fg-muted">
                    {snippet(c.representative_text)}
                  </p>
                </button>
              )
            })}
          </aside>

          <section className="min-h-0 overflow-auto p-4">
            {detailQuery.isLoading || !detail || !cluster ? (
              <p className="text-sm text-fg-muted">{t('common.loading')}</p>
            ) : (
              <div className="space-y-4">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div>
                    <p className="font-mono text-xs text-fg-muted">
                      {cluster.signature}
                    </p>
                    <h2 className="text-base font-semibold">
                      {labelCaption(cluster, captions)}
                    </h2>
                    {cluster.label_status === 'pending' &&
                      !cluster.effective_label && (
                        <p className="mt-1 text-xs text-fg-muted">
                          {t('triage.modelUnavailable')}
                        </p>
                      )}
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        setOverrideLabel(
                          (cluster.effective_label as LabelValue) ||
                            'product_bug',
                        )
                        setOverrideReason('')
                        setOverrideOpen(true)
                      }}
                    >
                      {t('triage.override')}
                    </Button>
                    <Button
                      type="button"
                      variant="outline"
                      disabled={Boolean(detail.defect)}
                      onClick={() => {
                        setDefectUrl('')
                        setDefectTitle('')
                        setDefectOpen(true)
                      }}
                    >
                      {t('triage.createDefect')}
                    </Button>
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        setQuarantineReason('')
                        setQuarantineOpen(true)
                      }}
                    >
                      {t('triage.suggestQuarantine')}
                    </Button>
                  </div>
                </div>

                {(Boolean(cluster.label_rationale) ||
                  Boolean(cluster.label_evidence)) && (
                  <Card>
                    <CardHeader>
                      <CardTitle>{t('triage.evidence')}</CardTitle>
                    </CardHeader>
                    <CardContent className="space-y-2 text-sm">
                      {typeof cluster.label_rationale === 'string' &&
                        cluster.label_rationale && (
                          <p>{cluster.label_rationale}</p>
                        )}
                      {Array.isArray(cluster.label_evidence) && (
                        <ul className="list-disc space-y-1 pl-5 font-mono text-xs text-fg-muted">
                          {cluster.label_evidence.map((q, i) => (
                            <li key={i}>{String(q)}</li>
                          ))}
                        </ul>
                      )}
                      {typeof cluster.suggested_action === 'string' &&
                        cluster.suggested_action && (
                          <p className="text-xs text-fg-muted">
                            {t('triage.suggestedAction')}:{' '}
                            {cluster.suggested_action}
                          </p>
                        )}
                    </CardContent>
                  </Card>
                )}

                {detail.defect && (
                  <Card>
                    <CardHeader>
                      <CardTitle>{t('triage.defect')}</CardTitle>
                    </CardHeader>
                    <CardContent className="text-sm">
                      <a
                        href={detail.defect.url}
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {detail.defect.title || detail.defect.url}
                      </a>
                    </CardContent>
                  </Card>
                )}

                {detail.quarantine && (
                  <Card>
                    <CardHeader>
                      <CardTitle>{t('triage.quarantineRecorded')}</CardTitle>
                    </CardHeader>
                    <CardContent className="text-sm text-fg-muted">
                      {detail.quarantine.reason || t('triage.quarantineNote')}
                    </CardContent>
                  </Card>
                )}

                <Card>
                  <CardHeader>
                    <CardTitle>{t('triage.members')}</CardTitle>
                  </CardHeader>
                  <CardContent className="space-y-3">
                    {detail.members.map((m) => {
                      const raw = m.raw_failure as
                        | { message?: string; stack?: string; type?: string }
                        | null
                        | undefined
                      const arts = detail.artifacts.filter(
                        (a) => a.result_id === m.result_id,
                      )
                      return (
                        <div
                          key={m.result_id}
                          className="border-b border-border pb-3 last:border-0 last:pb-0"
                        >
                          <div className="flex items-center gap-2">
                            <StatusBadge status={m.status} />
                            <span className="font-mono text-xs">
                              {m.external_key}
                            </span>
                            <span className="text-sm">{m.case_title}</span>
                          </div>
                          {raw && (
                            <pre className="mt-2 max-h-40 overflow-auto rounded bg-bg p-2 font-mono text-[11px] text-fg-muted">
                              {[raw.type, raw.message, raw.stack]
                                .filter(Boolean)
                                .join('\n')}
                            </pre>
                          )}
                          {arts.length > 0 && (
                            <div className="mt-2 flex flex-wrap gap-2">
                              {arts.map((a) => (
                                <button
                                  key={a.id}
                                  type="button"
                                  className="text-xs text-accent hover:underline"
                                  onClick={() =>
                                    void downloadArtifact(
                                      a.result_id,
                                      a.id,
                                      a.filename,
                                    )
                                  }
                                >
                                  {a.kind}: {a.filename}
                                </button>
                              ))}
                            </div>
                          )}
                        </div>
                      )
                    })}
                  </CardContent>
                </Card>

                <Card>
                  <CardHeader>
                    <CardTitle>{t('triage.representative')}</CardTitle>
                  </CardHeader>
                  <CardContent>
                    <pre className="max-h-56 overflow-auto whitespace-pre-wrap font-mono text-[11px] text-fg-muted">
                      {cluster.representative_text}
                    </pre>
                  </CardContent>
                </Card>
              </div>
            )}
          </section>
        </div>
      )}

      <Dialog open={overrideOpen} onOpenChange={setOverrideOpen}>
        <DialogHeader>
          <DialogTitle>{t('triage.confirmOverride')}</DialogTitle>
        </DialogHeader>
        <DialogBody className="space-y-3">
          <div className="space-y-1">
            <Label htmlFor="override-label">{t('triage.label')}</Label>
            <select
              id="override-label"
              className="h-8 w-full rounded-md border border-border bg-bg px-2 text-sm"
              value={overrideLabel}
              onChange={(e) => setOverrideLabel(e.target.value as LabelValue)}
            >
              {LABELS.map((l) => (
                <option key={l} value={l}>
                  {l}
                </option>
              ))}
            </select>
          </div>
          <div className="space-y-1">
            <Label htmlFor="override-reason">{t('triage.reasonOptional')}</Label>
            <Textarea
              id="override-reason"
              value={overrideReason}
              onChange={(e) => setOverrideReason(e.target.value)}
            />
          </div>
        </DialogBody>
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            onClick={() => setOverrideOpen(false)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            disabled={!activeId || overrideMut.isPending}
            onClick={() => {
              if (!activeId) return
              void overrideMut
                .mutateAsync({
                  clusterId: activeId,
                  body: { label: overrideLabel, rationale: overrideReason },
                })
                .then(() => setOverrideOpen(false))
            }}
          >
            {t('common.save')}
          </Button>
        </DialogFooter>
      </Dialog>

      <Dialog open={defectOpen} onOpenChange={setDefectOpen}>
        <DialogHeader>
          <DialogTitle>{t('triage.confirmDefect')}</DialogTitle>
        </DialogHeader>
        <DialogBody className="space-y-3">
          <div className="space-y-1">
            <Label htmlFor="defect-url">URL</Label>
            <Input
              id="defect-url"
              value={defectUrl}
              onChange={(e) => setDefectUrl(e.target.value)}
            />
          </div>
          <div className="space-y-1">
            <Label htmlFor="defect-title">{t('common.name')}</Label>
            <Input
              id="defect-title"
              value={defectTitle}
              onChange={(e) => setDefectTitle(e.target.value)}
            />
          </div>
        </DialogBody>
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            onClick={() => setDefectOpen(false)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            disabled={!activeId || !defectUrl.trim() || defectMut.isPending}
            onClick={() => {
              if (!activeId) return
              void defectMut
                .mutateAsync({
                  clusterId: activeId,
                  body: { url: defectUrl.trim(), title: defectTitle.trim() },
                })
                .then(() => setDefectOpen(false))
            }}
          >
            {t('triage.createDefect')}
          </Button>
        </DialogFooter>
      </Dialog>

      <Dialog open={quarantineOpen} onOpenChange={setQuarantineOpen}>
        <DialogHeader>
          <DialogTitle>{t('triage.confirmQuarantine')}</DialogTitle>
        </DialogHeader>
        <DialogBody className="space-y-3">
          <p className="text-xs text-fg-muted">{t('triage.quarantineNote')}</p>
          <div className="space-y-1">
            <Label htmlFor="q-reason">{t('triage.reasonOptional')}</Label>
            <Textarea
              id="q-reason"
              value={quarantineReason}
              onChange={(e) => setQuarantineReason(e.target.value)}
            />
          </div>
        </DialogBody>
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            onClick={() => setQuarantineOpen(false)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            disabled={!activeId || quarantineMut.isPending}
            onClick={() => {
              if (!activeId) return
              void quarantineMut
                .mutateAsync({
                  clusterId: activeId,
                  body: { reason: quarantineReason },
                })
                .then(() => setQuarantineOpen(false))
            }}
          >
            {t('triage.suggestQuarantine')}
          </Button>
        </DialogFooter>
      </Dialog>
    </div>
  )
}
