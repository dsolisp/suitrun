import { useState } from 'react'
import { ExternalLink } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { ApiError } from '@/api/client'
import {
  useCreateWebhook,
  useGithubStatus,
  useOidcStatus,
  usePatchUser,
  useUsers,
  useWebhooks,
} from '@/api/queries'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useAuth } from '@/lib/auth'
import { useProject } from '@/lib/project'

type GlobalRole = Schemas['GlobalRole']

const ROLE_SET = {
  admin: true,
  lead: true,
  tester: true,
  viewer: true,
} satisfies Record<GlobalRole, true>

const ROLES = Object.keys(ROLE_SET) as GlobalRole[]

function serverErrorDetail(err: unknown, fallback: string): string {
  if (err instanceof ApiError && err.body && typeof err.body === 'object') {
    const detail = (err.body as { detail?: unknown }).detail
    if (typeof detail === 'string' && detail.trim()) return detail
  }
  return fallback
}

export function AdminPage() {
  const { t } = useTranslation()
  const { user: me } = useAuth()
  const { projectId } = useProject()
  const [tab, setTab] = useState('users')
  const usersQuery = useUsers()
  const oidcQuery = useOidcStatus()
  const githubQuery = useGithubStatus()
  const webhooksQuery = useWebhooks(projectId)
  const createWebhook = useCreateWebhook(projectId)
  const patchUser = usePatchUser()
  const users = usersQuery.data?.items ?? []
  const oidcEnabled = Boolean(oidcQuery.data?.enabled)
  const githubEnabled = Boolean(githubQuery.data?.enabled)
  const [hookUrl, setHookUrl] = useState('')
  const [hookFormat, setHookFormat] = useState('json')
  const [hookEvents, setHookEvents] = useState('run.triaged,run.updated')
  const [hookError, setHookError] = useState('')

  return (
    <div className="space-y-4 p-4">
      <div>
        <h1 className="text-lg font-semibold">{t('admin.title')}</h1>
        <p className="text-xs text-fg-muted">{t('admin.localNote')}</p>
      </div>

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="users">{t('admin.users')}</TabsTrigger>
          <TabsTrigger value="roles">{t('admin.roles')}</TabsTrigger>
          <TabsTrigger value="fields">{t('admin.customFields')}</TabsTrigger>
          <TabsTrigger value="integrations">
            {t('admin.integrations')}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="users" className="mt-3">
          {usersQuery.isLoading ? (
            <p className="text-sm text-fg-muted">{t('common.loading')}</p>
          ) : users.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('common.empty')}</p>
          ) : (
            <div className="overflow-hidden rounded-lg border border-border">
              {users.map((user) => {
                const isSelf = me?.id === user.id
                return (
                  <div
                    key={user.id}
                    className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2 last:border-b-0"
                  >
                    <div className="min-w-0">
                      <div className="font-medium">{user.display_name}</div>
                      <div className="text-xs text-fg-muted">{user.email}</div>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant={user.is_active ? 'accent' : 'default'}>
                        {user.is_active
                          ? t('admin.active')
                          : t('admin.inactive')}
                      </Badge>
                      <Select
                        className="w-28"
                        value={user.role}
                        disabled={isSelf || patchUser.isPending}
                        onChange={(e) =>
                          patchUser.mutate({
                            id: user.id,
                            role: e.target.value as GlobalRole,
                          })
                        }
                      >
                        {ROLES.map((role) => (
                          <option key={role} value={role}>
                            {role}
                          </option>
                        ))}
                      </Select>
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={isSelf || patchUser.isPending}
                        onClick={() =>
                          patchUser.mutate({
                            id: user.id,
                            is_active: !user.is_active,
                          })
                        }
                      >
                        {user.is_active
                          ? t('admin.deactivate')
                          : t('admin.activate')}
                      </Button>
                    </div>
                  </div>
                )
              })}
            </div>
          )}
          {patchUser.isError ? (
            <p className="mt-2 text-sm text-status-failed" role="alert">
              {serverErrorDetail(patchUser.error, t('admin.patchFailed'))}
            </p>
          ) : null}
        </TabsContent>

        <TabsContent value="roles" className="mt-3">
          <p className="text-sm text-fg-muted">{t('common.empty')}</p>
        </TabsContent>

        <TabsContent value="fields" className="mt-3">
          <p className="text-sm text-fg-muted">{t('common.empty')}</p>
        </TabsContent>

        <TabsContent value="integrations" className="mt-3 space-y-6">
          <section className="space-y-2">
            <h2 className="text-sm font-semibold">SSO / IdP</h2>
            <div className="flex items-center justify-between rounded-lg border border-border px-3 py-2">
              <div>
                <div className="font-medium">OIDC</div>
                <div className="text-xs uppercase text-fg-muted">oidc</div>
              </div>
              <Badge variant={oidcEnabled ? 'accent' : 'default'}>
                {oidcEnabled ? 'enabled' : 'disabled'}
              </Badge>
            </div>
            <div className="flex flex-wrap gap-3 pt-1">
              <a
                href="https://openid.net/developers/how-connect-works/"
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-xs text-accent hover:underline"
              >
                {t('admin.oidcDocs')}
                <ExternalLink className="h-3 w-3" />
              </a>
              <a
                href="https://docs.oasis-open.org/security/saml/Post2.0/sstc-saml-tech-overview-2.0.html"
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-xs text-accent hover:underline"
              >
                {t('admin.samlDocs')}
                <ExternalLink className="h-3 w-3" />
              </a>
            </div>
          </section>

          <section className="space-y-2">
            <h2 className="text-sm font-semibold">{t('admin.github')}</h2>
            <div className="flex items-center justify-between rounded-lg border border-border px-3 py-2">
              <div className="text-sm text-fg-muted">
                {githubEnabled
                  ? t('admin.githubEnabled')
                  : t('admin.githubDisabled')}
              </div>
              <Badge variant={githubEnabled ? 'accent' : 'default'}>
                {githubEnabled ? 'enabled' : 'disabled'}
              </Badge>
            </div>
            <p className="text-xs text-fg-muted">{t('admin.githubRepoHint')}</p>
          </section>

          <section className="space-y-3">
            <h2 className="text-sm font-semibold">{t('admin.webhooks')}</h2>
            {(webhooksQuery.data?.items ?? []).length === 0 ? (
              <p className="text-sm text-fg-muted">{t('common.empty')}</p>
            ) : (
              <ul className="space-y-2">
                {(webhooksQuery.data?.items ?? []).map((wh) => (
                  <li
                    key={wh.id}
                    className="rounded-lg border border-border px-3 py-2 text-sm"
                  >
                    <div className="font-mono text-xs break-all">{wh.url}</div>
                    <div className="mt-1 text-xs text-fg-muted">
                      {wh.format} · {(wh.events ?? []).join(', ') || '*'}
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
                <Label htmlFor="hook-format">{t('admin.webhookFormat')}</Label>
                <Select
                  id="hook-format"
                  value={hookFormat}
                  onChange={(e) => setHookFormat(e.target.value)}
                >
                  <option value="json">json</option>
                  <option value="slack">slack</option>
                  <option value="discord">discord</option>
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
            </div>
            <Button
              type="button"
              size="sm"
              disabled={!hookUrl.trim() || createWebhook.isPending || !projectId}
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
                    secret: '',
                  },
                  {
                    onSuccess: () => {
                      setHookUrl('')
                    },
                    onError: (err) => {
                      setHookError(
                        serverErrorDetail(err, t('admin.webhookFailed')),
                      )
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
        </TabsContent>
      </Tabs>
    </div>
  )
}
