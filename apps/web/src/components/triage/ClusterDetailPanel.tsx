import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { api } from '@/api/client'
import { StatusBadge } from '@/components/StatusBadge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'
import { LABELS, labelCaption, type LabelValue } from '@/components/triage/labels'

type Detail = Schemas['ClusterDetail']

type Props = {
  detail: Detail | undefined
  loading: boolean
  onOverride: (body: Schemas['OverrideClusterLabel']) => Promise<unknown>
  onDefect: (body: Schemas['CreateClusterDefect']) => Promise<unknown>
  onQuarantine: (body: Schemas['SuggestQuarantine']) => Promise<unknown>
  overridePending: boolean
  defectPending: boolean
  quarantinePending: boolean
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
  // Revoke after the click has been handled (next task).
  setTimeout(() => URL.revokeObjectURL(url), 0)
}

export function ClusterDetailPanel({
  detail,
  loading,
  onOverride,
  onDefect,
  onQuarantine,
  overridePending,
  defectPending,
  quarantinePending,
}: Props) {
  const { t } = useTranslation()
  const [overrideOpen, setOverrideOpen] = useState(false)
  const [defectOpen, setDefectOpen] = useState(false)
  const [quarantineOpen, setQuarantineOpen] = useState(false)
  const [overrideLabel, setOverrideLabel] = useState<LabelValue>('product_bug')
  const [overrideReason, setOverrideReason] = useState('')
  const [defectUrl, setDefectUrl] = useState('')
  const [defectTitle, setDefectTitle] = useState('')
  const [quarantineReason, setQuarantineReason] = useState('')

  if (loading || !detail) {
    return <p className="text-sm text-fg-muted">{t('common.loading')}</p>
  }

  const cluster = detail.cluster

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
          <Button
            type="button"
            variant="outline"
            onClick={() => {
              setOverrideLabel(cluster.effective_label ?? 'product_bug')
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

      {detail.quarantine ? (
        <Card>
          <CardHeader>
            <CardTitle>{t('triage.quarantineRecorded')}</CardTitle>
          </CardHeader>
          <CardContent className="text-sm text-fg-muted">
            {detail.quarantine.reason || t('triage.quarantineNote')}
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

      <ConfirmDialog
        open={overrideOpen}
        onOpenChange={setOverrideOpen}
        title={t('triage.confirmOverride')}
        confirmLabel={t('common.save')}
        confirming={overridePending}
        onConfirm={() =>
          onOverride({ label: overrideLabel, rationale: overrideReason })
        }
      >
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
      </ConfirmDialog>

      <ConfirmDialog
        open={defectOpen}
        onOpenChange={setDefectOpen}
        title={t('triage.confirmDefect')}
        confirmLabel={t('triage.createDefect')}
        disabled={!defectUrl.trim()}
        confirming={defectPending}
        onConfirm={() =>
          onDefect({ url: defectUrl.trim(), title: defectTitle.trim() })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="defect-url">{t('triage.defectUrl')}</Label>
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
      </ConfirmDialog>

      <ConfirmDialog
        open={quarantineOpen}
        onOpenChange={setQuarantineOpen}
        title={t('triage.confirmQuarantine')}
        note={t('triage.quarantineNote')}
        confirmLabel={t('triage.suggestQuarantine')}
        confirming={quarantinePending}
        onConfirm={() => onQuarantine({ reason: quarantineReason })}
      >
        <div className="space-y-1">
          <Label htmlFor="q-reason">{t('triage.reasonOptional')}</Label>
          <Textarea
            id="q-reason"
            value={quarantineReason}
            onChange={(e) => setQuarantineReason(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </div>
  )
}
