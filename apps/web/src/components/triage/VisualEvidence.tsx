import { useEffect, useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { api } from '@/api/client'
import { useOverrideVisual } from '@/api/queries'
import { OverrideSelectDialog } from '@/components/triage/OverrideSelectDialog'

type Artifact = Schemas['ClusterArtifactRef']
type Visual = NonNullable<Schemas['ClusterMemberRecord']['visual']>
type Verdict = Schemas['VisualVerdict']

const VERDICTS: Verdict[] = ['no_change', 'regression', 'noise']

function ArtifactThumb({
  resultId,
  artifact,
}: {
  resultId: string
  artifact: Artifact
}) {
  const { t } = useTranslation()
  const q = useQuery({
    queryKey: ['result-artifact-blob', resultId, artifact.id],
    queryFn: () => api.downloadResultArtifact(resultId, artifact.id),
  })
  const url = useMemo(
    () => (q.data ? URL.createObjectURL(q.data) : null),
    [q.data],
  )
  useEffect(() => {
    return () => {
      if (url) URL.revokeObjectURL(url)
    }
  }, [url])

  return (
    <figure className="space-y-1">
      <figcaption className="font-mono text-[10px] text-fg-muted">
        {artifact.kind}
      </figcaption>
      {q.isError ? (
        <p className="text-xs text-fg-muted">{t('triage.artifactFailed')}</p>
      ) : url ? (
        <img
          src={url}
          alt={artifact.kind}
          className="max-h-40 max-w-full border border-border object-contain"
        />
      ) : (
        <div className="h-20 w-28 bg-bg" />
      )}
    </figure>
  )
}

type Props = {
  runId: string
  clusterId: string
  resultId: string
  artifacts: Artifact[]
  visual: Visual | null | undefined
}

export function VisualEvidence({
  runId,
  clusterId,
  resultId,
  artifacts,
  visual,
}: Props) {
  const { t } = useTranslation()
  const mutation = useOverrideVisual(runId, clusterId)
  const [open, setOpen] = useState(false)
  const [verdict, setVerdict] = useState<Verdict>('regression')
  const [reason, setReason] = useState('')
  const baseline = artifacts.find((a) => a.kind === 'baseline')
  const actual = artifacts.find((a) => a.kind === 'actual')
  if (!baseline || !actual) return null

  return (
    <div className="mt-2 space-y-2 rounded border border-border p-2">
      <div className="flex flex-wrap gap-3">
        <ArtifactThumb resultId={resultId} artifact={baseline} />
        <ArtifactThumb resultId={resultId} artifact={actual} />
      </div>
      {visual ? (
        <p className="text-xs text-fg-muted">
          {t('triage.visualVerdict')}:{' '}
          <span className="font-mono text-fg">
            {visual.effective_verdict ?? '—'}
          </span>
          {visual.model_rationale || visual.override_rationale
            ? ` — ${visual.override_rationale || visual.model_rationale}`
            : null}
        </p>
      ) : (
        <p className="text-xs text-fg-muted">{t('triage.visualPending')}</p>
      )}
      <OverrideSelectDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmVisualOverride')}
        triggerLabel={t('triage.visualOverride')}
        onOpen={() => {
          setVerdict(visual?.effective_verdict ?? 'regression')
          setReason('')
          setOpen(true)
        }}
        selectId="visual-verdict"
        selectLabel={t('triage.visualVerdict')}
        options={VERDICTS}
        value={verdict}
        onValueChange={(v) => setVerdict(v as Verdict)}
        reason={reason}
        onReasonChange={setReason}
        reasonLabel={t('triage.reasonOptional')}
        confirmLabel={t('common.save')}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({
            resultId,
            body: { verdict, rationale: reason },
          })
        }
      />
    </div>
  )
}
