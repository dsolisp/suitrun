import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { api } from '@/api/client'
import { useOverrideVisual } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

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
  const [url, setUrl] = useState<string | null>(null)
  useEffect(() => {
    let revoked = false
    let objectUrl: string | null = null
    void api.downloadResultArtifact(resultId, artifact.id).then((blob) => {
      if (revoked) return
      objectUrl = URL.createObjectURL(blob)
      setUrl(objectUrl)
    })
    return () => {
      revoked = true
      if (objectUrl) URL.revokeObjectURL(objectUrl)
    }
  }, [resultId, artifact.id])
  return (
    <figure className="space-y-1">
      <figcaption className="font-mono text-[10px] text-fg-muted">
        {artifact.kind}
      </figcaption>
      {url ? (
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
      <Button
        type="button"
        variant="outline"
        className="h-7 text-xs"
        onClick={() => {
          setVerdict(visual?.effective_verdict ?? 'regression')
          setReason('')
          setOpen(true)
        }}
      >
        {t('triage.visualOverride')}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmVisualOverride')}
        confirmLabel={t('common.save')}
        confirming={mutation.isPending}
        onConfirm={() =>
          mutation.mutateAsync({
            resultId,
            body: { verdict, rationale: reason },
          })
        }
      >
        <div className="space-y-1">
          <Label htmlFor="visual-verdict">{t('triage.visualVerdict')}</Label>
          <select
            id="visual-verdict"
            className="h-8 w-full rounded-md border border-border bg-bg px-2 text-sm"
            value={verdict}
            onChange={(e) => setVerdict(e.target.value as Verdict)}
          >
            {VERDICTS.map((v) => (
              <option key={v} value={v}>
                {v}
              </option>
            ))}
          </select>
        </div>
        <div className="space-y-1">
          <Label htmlFor="visual-reason">{t('triage.reasonOptional')}</Label>
          <Textarea
            id="visual-reason"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      </ConfirmDialog>
    </div>
  )
}
