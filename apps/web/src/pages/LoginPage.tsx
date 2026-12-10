import { useEffect, useState, type FormEvent } from 'react'
import { useNavigate, useRouter } from '@tanstack/react-router'
import { ShieldCheck } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/client'
import { useOidcStatus } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { useAuth } from '@/lib/auth'

function readOidcHash(): { token?: string; error?: string } | null {
  if (typeof window === 'undefined') return null
  const raw = window.location.hash.replace(/^#/, '')
  if (!raw) return null
  const params = new URLSearchParams(raw)
  const token = params.get('token') ?? undefined
  const error = params.get('error') ?? undefined
  if (!token && !error) return null
  return { token, error }
}

export function LoginPage() {
  const { t } = useTranslation()
  const { login, acceptSession } = useAuth()
  const navigate = useNavigate()
  const router = useRouter()
  const oidcQuery = useOidcStatus()
  const oidcEnabled = Boolean(oidcQuery.data?.enabled)
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    const oidc = readOidcHash()
    if (!oidc) return
    window.history.replaceState(null, '', window.location.pathname)
    if (oidc.error === 'domain_not_allowed') {
      setError(t('login.domainNotAllowed'))
      return
    }
    if (!oidc.token) return
    acceptSession(oidc.token)
    void router.invalidate().then(() => navigate({ to: '/' }))
  }, [acceptSession, navigate, router, t])

  async function onSubmit(e: FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await login(email, password)
      await router.invalidate()
      await navigate({ to: '/' })
    } catch (err) {
      if (err instanceof ApiError && (err.status === 401 || err.status === 403)) {
        setError(t('login.invalidCredentials'))
      } else {
        setError(t('login.networkError'))
      }
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="relative flex min-h-full items-center justify-center overflow-hidden px-4">
      <div
        className="pointer-events-none absolute inset-0 opacity-80"
        style={{
          background:
            'radial-gradient(ellipse 80% 50% at 20% 20%, color-mix(in oklab, var(--accent) 18%, transparent), transparent), radial-gradient(ellipse 60% 40% at 80% 80%, color-mix(in oklab, var(--status-retest) 12%, transparent), transparent)',
        }}
      />
      <Card className="relative z-10 w-full max-w-md shadow-lg">
        <CardHeader className="space-y-2">
          <div className="flex items-center gap-2 text-accent">
            <ShieldCheck className="h-6 w-6" />
            <span className="text-lg font-semibold tracking-tight text-fg">
              {t('appName')}
            </span>
          </div>
          <CardTitle className="text-base">{t('login.title')}</CardTitle>
          <p className="text-xs text-fg-muted">{t('login.subtitle')}</p>
        </CardHeader>
        <CardContent className="space-y-3">
          <form className="space-y-3" onSubmit={onSubmit} noValidate>
            {error ? (
              <div
                role="alert"
                aria-live="assertive"
                className="rounded-md border border-[color-mix(in_oklab,var(--status-failed)_45%,var(--border))] bg-[color-mix(in_oklab,var(--status-failed)_14%,transparent)] px-3 py-2 text-sm text-status-failed"
              >
                {error}
              </div>
            ) : null}
            <div className="space-y-1">
              <Label htmlFor="email">{t('login.email')}</Label>
              <Input
                id="email"
                type="email"
                autoComplete="username"
                value={email}
                onChange={(e) => {
                  setEmail(e.target.value)
                  if (error) setError(null)
                }}
                aria-invalid={Boolean(error)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="password">{t('login.password')}</Label>
              <Input
                id="password"
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => {
                  setPassword(e.target.value)
                  if (error) setError(null)
                }}
                aria-invalid={Boolean(error)}
                required
              />
            </div>
            <Button type="submit" className="w-full" disabled={busy}>
              {busy ? t('common.loading') : t('common.signIn')}
            </Button>
          </form>
          {oidcEnabled ? (
            <Button
              type="button"
              variant="outline"
              className="w-full"
              onClick={() => {
                window.location.assign('/api/v1/auth/oidc/login')
              }}
            >
              {t('login.sso')}
            </Button>
          ) : null}
        </CardContent>
      </Card>
    </div>
  )
}
