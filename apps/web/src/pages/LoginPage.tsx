import { useState, type FormEvent } from 'react'
import { useNavigate, useRouter } from '@tanstack/react-router'
import { useAuth } from '@/lib/auth'

/** Login stays free of i18n/lucide/ui primitives so those stay out of `/login`. */
const copy = {
  appName: 'Suitrun',
  title: 'Sign in to Suitrun',
  subtitle: 'Test management for focused QA teams',
  email: 'Email',
  password: 'Password',
  signIn: 'Sign in',
  loading: 'Loading…',
  invalidCredentials: 'Incorrect email or password.',
  networkError: 'Could not reach the server. Try again.',
} as const

function BrandMark({ className }: { className?: string }) {
  return (
    <svg
      className={className}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" />
      <path d="m9 12 2 2 4-4" />
    </svg>
  )
}

export function LoginPage() {
  const { login } = useAuth()
  const navigate = useNavigate()
  const router = useRouter()
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function onSubmit(e: FormEvent) {
    e.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await login(email, password)
      await router.invalidate()
      await navigate({ to: '/' })
    } catch (err) {
      const status =
        err && typeof err === 'object' && 'status' in err
          ? Number((err as { status: unknown }).status)
          : null
      if (status === 401 || status === 403) {
        setError(copy.invalidCredentials)
      } else {
        setError(copy.networkError)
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
      <div className="relative z-10 w-full max-w-md rounded-lg border border-border bg-bg-elevated shadow-lg">
        <div className="space-y-2 border-b border-border px-4 py-3">
          <div className="flex items-center gap-2 text-accent">
            <BrandMark className="h-6 w-6" />
            <span className="text-lg font-semibold tracking-tight text-fg">
              {copy.appName}
            </span>
          </div>
          <h1 className="text-base font-semibold">{copy.title}</h1>
          <p className="text-xs text-fg-muted">{copy.subtitle}</p>
        </div>
        <div className="px-4 py-3">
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
              <label
                htmlFor="email"
                className="text-xs font-medium text-fg-muted"
              >
                {copy.email}
              </label>
              <input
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
                className="flex h-8 w-full rounded-md border border-border bg-bg-elevated px-2 text-[13px] text-fg placeholder:text-fg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-50"
              />
            </div>
            <div className="space-y-1">
              <label
                htmlFor="password"
                className="text-xs font-medium text-fg-muted"
              >
                {copy.password}
              </label>
              <input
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
                className="flex h-8 w-full rounded-md border border-border bg-bg-elevated px-2 text-[13px] text-fg placeholder:text-fg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:cursor-not-allowed disabled:opacity-50"
              />
            </div>
            <button
              type="submit"
              disabled={busy}
              className="inline-flex h-8 w-full items-center justify-center gap-2 rounded-md bg-accent px-3 text-[13px] font-medium text-white transition-colors hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:pointer-events-none disabled:opacity-50"
            >
              {busy ? copy.loading : copy.signIn}
            </button>
          </form>
        </div>
      </div>
    </div>
  )
}
