import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/client'
import { useCreateClusterGithubIssue } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/triage/ConfirmDialog'

type Props = {
  runId: string
  clusterId: string
  disabled?: boolean
}

function errorDetail(err: unknown, fallback: string): string {
  if (err instanceof ApiError && err.body && typeof err.body === 'object') {
    const detail = (err.body as { detail?: unknown }).detail
    if (typeof detail === 'string' && detail.trim()) return detail
  }
  return fallback
}

export function CreateGithubIssueAction({ runId, clusterId, disabled }: Props) {
  const { t } = useTranslation()
  const mutation = useCreateClusterGithubIssue(runId)
  const [open, setOpen] = useState(false)
  const [error, setError] = useState('')

  return (
    <>
      <Button
        type="button"
        variant="outline"
        disabled={disabled}
        onClick={() => {
          setError('')
          setOpen(true)
        }}
      >
        {t('triage.createGithubIssue')}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t('triage.confirmGithubIssue')}
        confirmLabel={t('triage.createGithubIssue')}
        confirming={mutation.isPending}
        onConfirm={async () => {
          setError('')
          try {
            await mutation.mutateAsync({ clusterId })
          } catch (err) {
            setError(errorDetail(err, t('triage.githubIssueFailed')))
            throw err
          }
        }}
      >
        <p className="text-sm text-fg-muted">{t('triage.githubIssueHint')}</p>
        {error ? (
          <p className="text-sm text-status-failed" role="alert">
            {error}
          </p>
        ) : null}
      </ConfirmDialog>
    </>
  )
}
