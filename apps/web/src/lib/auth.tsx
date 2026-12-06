import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import type { Schemas } from '@suitrun/api-client'

type User = {
  id: string
  email: string
  displayName: string
  role?: string
}

type AuthContextValue = {
  user: User | null
  token: string | null
  isAuthenticated: boolean
  login: (email: string, password: string) => Promise<void>
  logout: () => void
}

const AuthContext = createContext<AuthContextValue | null>(null)

function mapUser(raw: Schemas['AuthUser']): User {
  return {
    id: raw.id,
    email: raw.email,
    displayName: raw.display_name,
    role: raw.global_role,
  }
}

async function loadApi() {
  return import('@/api/client')
}

export function AuthProvider({ children }: { children: ReactNode }) {
  const [token, setToken] = useState<string | null>(() =>
    localStorage.getItem('suitrun.token'),
  )
  const [user, setUser] = useState<User | null>(null)

  useEffect(() => {
    if (!token) {
      setUser(null)
      return
    }
    let cancelled = false
    void loadApi()
      .then(({ api }) => api.me())
      .then((u) => {
        if (!cancelled) setUser(mapUser(u))
      })
      .catch(() => {
        if (cancelled) return
        localStorage.removeItem('suitrun.token')
        setToken(null)
        setUser(null)
      })
    return () => {
      cancelled = true
    }
  }, [token])

  const login = useCallback(async (email: string, password: string) => {
    const { api } = await loadApi()
    const session = await api.login({ email, password })
    localStorage.setItem('suitrun.token', session.token)
    if (session.csrf_token) {
      localStorage.setItem('suitrun.csrf', session.csrf_token)
    }
    setToken(session.token)
    setUser(mapUser(session.user))
  }, [])

  const logout = useCallback(() => {
    localStorage.removeItem('suitrun.token')
    localStorage.removeItem('suitrun.csrf')
    setToken(null)
    setUser(null)
  }, [])

  const value = useMemo(
    () => ({
      user,
      token,
      isAuthenticated: Boolean(token && user),
      login,
      logout,
    }),
    [user, token, login, logout],
  )

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth() {
  const ctx = useContext(AuthContext)
  if (!ctx) throw new Error('useAuth must be used within AuthProvider')
  return ctx
}
