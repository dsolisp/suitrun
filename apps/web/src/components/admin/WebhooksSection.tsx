import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useCreateWebhook, useWebhooks } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { serverErrorDetail } from '@/lib/api-error'

type Props = {
  projectId: string
}

function generateWebhookSecret(): string {
  const bytes = new Uint8Array(32)
  crypto.getRandomValues(bytes)
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

export function WebhooksSection({ projectId }: Props) {
  const { t } = useTranslation()
  const webhooksQuery = useWebhooks(projectId)
  const createWebhook = useCreateWebhook(projectId)
  const [hookUrl, setHookUrl] = useState('')
  const [hookFormat, setHookFormat] = useState('json')
  const [hookEvents, setHookEvents] = useState('run.triaged,run.updated')
  const [hookSecret, setHookSecret] = useState('')
  const [hookError, setHookError] = useState('')
  const [copied, setCopied] = useState(false)
  const [copyHint, setCopyHint] = useState('')

  const items = webhooksQuery.data?.items ?? []
  const needsSecret = hookFormat === 'json'
  const canCreate =
    Boolean(hookUrl.trim()) &&
    Boolean(projectId) &&
    !createWebhook.isPending &&
    (!needsSecret || Boolean(hookSecret.trim()))

  return (
    <section className="space-y-3">
      <h2 className="text-sm font-semibold">{t('admin.webhooks')}</h2>
      {webhooksQuery.isLoading ? (
        <p className="text-sm text-fg-muted">{t('common.loading')}</p>
      ) : webhooksQuery.isError ? (
        <p className="text-sm text-status-failed" role="alert">
          {serverErrorDetail(webhooksQuery.error, t('admin.webhookLoadFailed'))}
        </p>
      ) : items.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('common.empty')}</p>
      ) : (
        <ul className="space-y-2">
          {items.map((wh) => (
            <li
              key={wh.id}
              className="rounded-lg border border-border px-3 py-2 text-sm"
            >
              <div className="font-mono text-xs break-all">{wh.url}</div>
              <div className="mt-1 text-xs text-fg-muted">
                {t(`admin.webhookFormat.${wh.format}`)} ·{' '}
                {wh.events.length
                  ? wh.events.join(', ')
                  : t('admin.webhookEventsAll')}
              </div>
            </li>
          ))}
        </ul>
      )}
      <div className="grid gap-2 sm:grid-cols-2">
        <div className="space-y-1 sm:col-span-2">
          <Label htmlFor="hook-url">{t('admin.webhookUrl')}</Label>
          <Input
            id="hook-url"
            value={hookUrl}
            onChange={(e) => setHookUrl(e.target.value)}
            placeholder="https://hooks.example.com/suitrun"
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="hook-format">{t('admin.webhookFormatLabel')}</Label>
          <Select
            id="hook-format"
            value={hookFormat}
            onChange={(e) => setHookFormat(e.target.value)}
          >
            <option value="json">{t('admin.webhookFormat.json')}</option>
            <option value="slack">{t('admin.webhookFormat.slack')}</option>
            <option value="discord">{t('admin.webhookFormat.discord')}</option>
          </Select>
        </div>
        <div className="space-y-1">
          <Label htmlFor="hook-events">{t('admin.webhookEvents')}</Label>
          <Input
            id="hook-events"
            value={hookEvents}
            onChange={(e) => setHookEvents(e.target.value)}
          />
        </div>
        {needsSecret ? (
          <div className="space-y-1 sm:col-span-2">
            <Label htmlFor="hook-secret">{t('admin.webhookSecret')}</Label>
            <div className="flex flex-wrap gap-2">
              <Input
                id="hook-secret"
                className="min-w-0 flex-1 font-mono"
                autoComplete="off"
                value={hookSecret}
                onChange={(e) => {
                  setCopied(false)
                  setCopyHint('')
                  setHookSecret(e.target.value)
                }}
                placeholder={t('admin.webhookSecretHint')}
              />
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => {
                  setCopied(false)
                  setCopyHint('')
                  setHookSecret(generateWebhookSecret())
                }}
              >
                {t('admin.webhookSecretGenerate')}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={!hookSecret}
                onClick={() => {
                  setCopyHint('')
                  const write = navigator.clipboard?.writeText?.(hookSecret)
                  if (!write) {
                    setCopied(false)
                    setCopyHint(t('admin.webhookSecretCopyManual'))
                    return
                  }
                  void write
                    .then(() => {
                      setCopied(true)
                      setCopyHint('')
                    })
                    .catch(() => {
                      setCopied(false)
                      setCopyHint(t('admin.webhookSecretCopyManual'))
                    })
                }}
              >
                {copied
                  ? t('admin.webhookSecretCopied')
                  : t('admin.webhookSecretCopy')}
              </Button>
            </div>
            <p className="text-xs text-fg-muted">{t('admin.webhookSecretNote')}</p>
            {copyHint ? (
              <p className="text-xs text-fg-muted" role="status">
                {copyHint}
              </p>
            ) : null}
          </div>
        ) : null}
      </div>
      <Button
        type="button"
        size="sm"
        disabled={!canCreate}
        onClick={() => {
          setHookError('')
          const events = hookEvents
            .split(',')
            .map((e) => e.trim())
            .filter(Boolean)
          createWebhook.mutate(
            {
              url: hookUrl.trim(),
              format: hookFormat,
              events,
              is_active: true,
              secret: needsSecret ? hookSecret.trim() : '',
            },
            {
              onSuccess: () => {
                setHookUrl('')
                setHookSecret('')
                setCopied(false)
              },
              onError: (err) => {
                setHookError(serverErrorDetail(err, t('admin.webhookFailed')))
              },
            },
          )
        }}
      >
        {t('admin.webhookCreate')}
      </Button>
      {hookError ? (
        <p className="text-sm text-status-failed" role="alert">
          {hookError}
        </p>
      ) : null}
    </section>
  )
}
