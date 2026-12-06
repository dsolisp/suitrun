import { useMemo, useState } from 'react'
import { Link, useParams } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import {
  statusCounts,
  useCluster,
  useCreateClusterDefect,
  useOverrideClusterLabel,
  useRun,
  useRunClusters,
  useRunSummary,
  useSuggestQuarantine,
} from '@/api/queries'
import { ClusterDetailPanel } from '@/components/triage/ClusterDetailPanel'
import { ClusterList } from '@/components/triage/ClusterList'

export function TriagePage() {
  const { t } = useTranslation()
  const { runId } = useParams({ from: '/_app/runs/$runId/triage' })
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
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const activeId = selectedId ?? clusters[0]?.id ?? null
  const detailQuery = useCluster(activeId ?? '')

  const overrideMut = useOverrideClusterLabel(runId)
  const defectMut = useCreateClusterDefect(runId)
  const quarantineMut = useSuggestQuarantine(runId)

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
            t={t}
          />
          <section className="min-h-0 overflow-auto p-4">
            <ClusterDetailPanel
              detail={detailQuery.data}
              loading={detailQuery.isLoading}
              onOverride={(body) =>
                overrideMut.mutateAsync({ clusterId: activeId!, body })
              }
              onDefect={(body) =>
                defectMut.mutateAsync({ clusterId: activeId!, body })
              }
              onQuarantine={(body) =>
                quarantineMut.mutateAsync({ clusterId: activeId!, body })
              }
              overridePending={overrideMut.isPending}
              defectPending={defectMut.isPending}
              quarantinePending={quarantineMut.isPending}
            />
          </section>
        </div>
      )}
    </div>
  )
}
