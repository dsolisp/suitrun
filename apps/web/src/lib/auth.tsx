import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import { api } from '@/api/client'
import type { User } from '@/api/types'

type AuthContextValue = {
  user: User | null
  token: string | null
  isAuthenticated: boolean
  login: (email: string, password: string) => Promise<void>
  logout: () => void
}

const AuthContext = createContext<AuthContextValue | null>(null)

function mapUser(raw: Record<string, unknown>): User {
  return {
    id: String(raw.id),
    email: String(raw.email),
    displayName: String(raw.display_name ?? raw.displayName ?? raw.email),
    role: String(raw.global_role ?? raw.role ?? 'tester'),
  }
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
    api
      .me()
      .then((u) => setUser(mapUser(u as unknown as Record<string, unknown>)))
      .catch(() => {
        localStorage.removeItem('suitrun.token')
        setToken(null)
        setUser(null)
      })
  }, [token])

  const login = useCallback(async (email: string, password: string) => {
    const session = await api.login({ email, password })
    const raw = session as unknown as {
      token: string
      user: Record<string, unknown>
    }
    localStorage.setItem('suitrun.token', raw.token)
    if (raw.user && 'csrf_token' in (session as object)) {
      const csrf = (session as { csrf_token?: string }).csrf_token
      if (csrf) localStorage.setItem('suitrun.csrf', csrf)
    }
    setToken(raw.token)
    setUser(mapUser(raw.user))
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
