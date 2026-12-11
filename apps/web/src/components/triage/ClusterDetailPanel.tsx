import { useTranslation } from 'react-i18next'
import { api } from '@/api/client'
import {
  useCluster,
  useGithubStatus,
  useSimilarClusters,
} from '@/api/queries'
import { StatusBadge } from '@/components/StatusBadge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { CreateDefectAction } from '@/components/triage/CreateDefectAction'
import { CreateGithubIssueAction } from '@/components/triage/CreateGithubIssueAction'
import { OverrideLabelAction } from '@/components/triage/OverrideLabelAction'
import { SuggestQuarantineAction } from '@/components/triage/SuggestQuarantineAction'
import { VisualEvidence } from '@/components/triage/VisualEvidence'
import { labelCaption } from '@/components/triage/labels'
import { useProject } from '@/lib/project'

type Props = {
  runId: string
  clusterId: string
}

async function downloadArtifact(
  resultId: string,
  artifactId: string,
  filename: string,
) {
  const blob = await api.downloadResultArtifact(resultId, artifactId)
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  a.click()
  setTimeout(() => URL.revokeObjectURL(url), 0)
}

export function ClusterDetailPanel({ runId, clusterId }: Props) {
  const { t } = useTranslation()
  const { project } = useProject()
  const githubQuery = useGithubStatus()
  const detailQuery = useCluster(clusterId)
  const similarQuery = useSimilarClusters(clusterId)
  const detail = detailQuery.data

  if (detailQuery.isLoading || !detail) {
    return <p className="text-sm text-fg-muted">{t('common.loading')}</p>
  }

  const cluster = detail.cluster
  const similarItems =
    similarQuery.data && !similarQuery.data.disabled
      ? similarQuery.data.items
      : []
  const githubEnabled =
    Boolean(githubQuery.data?.enabled) &&
    Boolean(project?.github_repo?.trim())

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <p className="font-mono text-xs text-fg-muted">{cluster.signature}</p>
          <h2 className="text-base font-semibold">
            {labelCaption(cluster, t)}
          </h2>
          {cluster.label_status === 'pending' && !cluster.effective_label && (
            <p className="mt-1 text-xs text-fg-muted">
              {t('triage.modelUnavailable')}
            </p>
          )}
        </div>
        <div className="flex flex-wrap gap-2">
          <OverrideLabelAction
            runId={runId}
            clusterId={clusterId}
            initialLabel={cluster.effective_label}
          />
          <CreateDefectAction
            runId={runId}
            clusterId={clusterId}
            disabled={Boolean(detail.defect)}
          />
          {githubEnabled ? (
            <CreateGithubIssueAction
              runId={runId}
              clusterId={clusterId}
              disabled={Boolean(detail.defect)}
            />
          ) : null}
          <SuggestQuarantineAction runId={runId} clusterId={clusterId} />
        </div>
      </div>

      {(cluster.label_rationale ||
        (cluster.label_evidence && cluster.label_evidence.length > 0)) && (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.evidence')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-2 text-sm">
            {cluster.label_rationale ? <p>{cluster.label_rationale}</p> : null}
            {cluster.label_evidence && cluster.label_evidence.length > 0 ? (
              <ul className="list-disc space-y-1 pl-5 font-mono text-xs text-fg-muted">
                {cluster.label_evidence.map((q) => (
                  <li key={q}>{q}</li>
                ))}
              </ul>
            ) : null}
            {cluster.suggested_action ? (
              <p className="text-xs text-fg-muted">
                {t('triage.suggestedAction')}: {cluster.suggested_action}
              </p>
            ) : null}
          </CardContent>
        </Card>
      )}

      {detail.defect ? (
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
      ) : null}

      {!detail.defect && detail.defect_suggestion ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.defectSuggestion')}</CardTitle>
          </CardHeader>
          <CardContent className="text-sm">
            <a
              href={detail.defect_suggestion.url}
              target="_blank"
              rel="noreferrer"
              className="text-accent hover:underline"
            >
              {detail.defect_suggestion.title || detail.defect_suggestion.url}
            </a>
            <p className="mt-1 text-xs text-fg-muted">
              {t('triage.defectSuggestionNote')}
            </p>
          </CardContent>
        </Card>
      ) : null}

      {detail.quarantines && detail.quarantines.length > 0 ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.quarantineRecorded')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-2 text-sm text-fg-muted">
            {detail.quarantines.map((q) => (
              <p key={q.id}>
                {q.reason || t('triage.quarantineNote')}
                {' · '}
                {t('triage.quarantineExpiresOn', {
                  date: q.expires_at.slice(0, 10),
                })}
              </p>
            ))}
          </CardContent>
        </Card>
      ) : detail.quarantine ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.quarantineDraft')}</CardTitle>
          </CardHeader>
          <CardContent className="text-sm text-fg-muted">
            {detail.quarantine.reason || t('triage.quarantineNote')}
          </CardContent>
        </Card>
      ) : null}

      {similarItems.length > 0 ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.similar')}</CardTitle>
          </CardHeader>
          <CardContent className="space-y-2 text-sm">
            <p className="text-xs text-fg-muted">{t('triage.similarHint')}</p>
            <ul className="space-y-2">
              {similarItems.map((s) => (
                <li key={s.id} className="border-b border-border pb-2 last:border-0">
                  <p className="font-mono text-[11px] text-fg-muted">{s.signature}</p>
                  <pre className="mt-1 max-h-24 overflow-auto whitespace-pre-wrap font-mono text-[11px] text-fg-muted">
                    {s.representative_text}
                  </pre>
                  <p className="mt-1 text-xs text-fg-muted">
                    {t('triage.similarDistance', {
                      value: s.distance.toFixed(3),
                    })}
                  </p>
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      ) : null}

      <Card>
        <CardHeader>
          <CardTitle>{t('triage.members')}</CardTitle>
        </CardHeader>
        <CardContent className="space-y-3">
          {detail.members.map((m) => {
            const raw = m.raw_failure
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
                  <span className="font-mono text-xs">{m.external_key}</span>
                  <span className="text-sm">{m.case_title}</span>
                </div>
                {raw ? (
                  <pre className="mt-2 max-h-40 overflow-auto rounded bg-bg p-2 font-mono text-[11px] text-fg-muted">
                    {[raw.type, raw.message, raw.stack]
                      .filter(Boolean)
                      .join('\n')}
                  </pre>
                ) : null}
                {arts.length > 0 ? (
                  <div className="mt-2 flex flex-wrap gap-2">
                    {arts.map((a) => (
                      <button
                        key={a.id}
                        type="button"
                        className="text-xs text-accent hover:underline"
                        onClick={() =>
                          void downloadArtifact(a.result_id, a.id, a.filename)
                        }
                      >
                        {a.kind}: {a.filename}
                      </button>
                    ))}
                  </div>
                ) : null}
                <VisualEvidence
                  runId={runId}
                  clusterId={clusterId}
                  resultId={m.result_id}
                  artifacts={arts}
                  visual={m.visual}
                />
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
  )
}
