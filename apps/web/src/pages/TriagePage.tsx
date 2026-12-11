import { useEffect, useMemo, useState } from 'react'
import { Link, useParams, useSearch } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import {
  statusCounts,
  useRun,
  useRunClusters,
  useRunSummary,
} from '@/api/queries'
import { ClusterDetailPanel } from '@/components/triage/ClusterDetailPanel'
import { ClusterList } from '@/components/triage/ClusterList'

export function TriagePage() {
  const { t } = useTranslation()
  const { runId } = useParams({ from: '/_app/runs/$runId/triage' })
  const { cluster: clusterFromUrl } = useSearch({
    from: '/_app/runs/$runId/triage',
  })
  const runQuery = useRun(runId)
  const summaryQuery = useRunSummary(runId)
  const run = runQuery.data

  const failedCount = useMemo(() => {
    const counts = statusCounts(summaryQuery.data?.by_status)
    return counts.failed ?? 0
  }, [summaryQuery.data?.by_status])

  const clustersQuery = useRunClusters(runId, {
    pollWhenEmpty: run?.status === 'closed' && failedCount > 0,
  })
  const clusters = clustersQuery.data?.items ?? []
  const [selectedId, setSelectedId] = useState<string | null>(
    clusterFromUrl ?? null,
  )

  useEffect(() => {
    if (clusterFromUrl) setSelectedId(clusterFromUrl)
  }, [clusterFromUrl])

  const activeId =
    (selectedId && clusters.some((c) => c.id === selectedId)
      ? selectedId
      : null) ??
    clusters[0]?.id ??
    null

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
    if (run.status !== 'closed') emptyMessage = t('triage.closeRunFirst')
    else if (failedCount === 0) emptyMessage = t('triage.zeroFailures')
    else emptyMessage = t('triage.inProgress')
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
          <ClusterList
            clusters={clusters}
            activeId={activeId}
            onSelect={setSelectedId}
          />
          <section className="min-h-0 overflow-auto p-4">
            {activeId ? (
              <ClusterDetailPanel runId={runId} clusterId={activeId} />
            ) : null}
          </section>
        </div>
      )}
    </div>
  )
}
