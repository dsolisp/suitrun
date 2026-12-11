import { Link } from '@tanstack/react-router'
import { useTranslation } from 'react-i18next'
import { useRunCompare, useRuns } from '@/api/queries'
import { Select } from '@/components/ui/select'

const COMPARE_BUCKETS = [
  'newly_failing',
  'fixed',
  'still_failing',
  'only_in_head',
  'only_in_base',
] as const

export function RunComparePanel({
  runId,
  projectId,
  baseRunId,
  onBaseChange,
}: {
  runId: string
  projectId: string
  baseRunId: string
  onBaseChange: (id: string) => void
}) {
  const { t } = useTranslation()
  const runsQuery = useRuns(projectId)
  const compareQuery = useRunCompare(runId, baseRunId)
  const total = compareQuery.data?.total ?? 0
  const shown = compareQuery.data?.items.length ?? 0

  return (
    <div>
      <h3 className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
        {t('execution.compareWith')}
      </h3>
      <Select
        value={baseRunId}
        onChange={(e) => onBaseChange(e.target.value)}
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
      {baseRunId ? (
        <div className="mt-3 space-y-3 text-[12px]">
          {compareQuery.isLoading ? (
            <p className="text-fg-muted">{t('common.loading')}</p>
          ) : compareQuery.isError ? (
            <p className="text-status-failed">{t('execution.compareError')}</p>
          ) : !compareQuery.data?.items.length ? (
            <p className="text-fg-muted">{t('execution.compareEmpty')}</p>
          ) : (
            <>
              {total > shown ? (
                <p className="text-fg-muted">
                  {t('execution.compareShown', { shown, total })}
                </p>
              ) : null}
              {COMPARE_BUCKETS.map((bucket) => {
                const rows = compareQuery.data.items.filter(
                  (i) => i.bucket === bucket,
                )
                if (!rows.length) return null
                return (
                  <div key={bucket}>
                    <div className="mb-1 font-medium text-fg-muted">
                      {t(`execution.bucket.${bucket}`)} ({rows.length})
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
              })}
            </>
          )}
        </div>
      ) : null}
    </div>
  )
}
