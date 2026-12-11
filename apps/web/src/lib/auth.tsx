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
import { api } from '@/api/client'

type User = {
  id: string
  email: string
  displayName: string
  role?: string
  permissions: string[]
}

type AuthContextValue = {
  user: User | null
  token: string | null
  isAuthenticated: boolean
  login: (email: string, password: string) => Promise<void>
  /** Store a session issued by OIDC callback (hash fragment). */
  acceptSession: (token: string) => void
  logout: () => void
}

const AuthContext = createContext<AuthContextValue | null>(null)

function mapUser(raw: Schemas['AuthUser']): User {
  return {
    id: raw.id,
    email: raw.email,
    displayName: raw.display_name,
    role: raw.global_role,
    permissions: raw.permissions ?? [],
  }
}

export function userCan(user: User | null, permission: string): boolean {
  if (!user) return false
  return (
    user.permissions.includes(permission) || user.permissions.includes('admin')
  )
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
      .then((u) => setUser(mapUser(u)))
      .catch(() => {
        localStorage.removeItem('suitrun.token')
        setToken(null)
        setUser(null)
      })
  }, [token])

  const acceptSession = useCallback((tokenValue: string) => {
    localStorage.setItem('suitrun.token', tokenValue)
    setToken(tokenValue)
  }, [])

  const login = useCallback(async (email: string, password: string) => {
    const session = await api.login({ email, password })
    acceptSession(session.token)
    setUser(mapUser(session.user))
  }, [acceptSession])

  const logout = useCallback(() => {
    localStorage.removeItem('suitrun.token')
    setToken(null)
    setUser(null)
  }, [])

  const value = useMemo(
    () => ({
      user,
      token,
      isAuthenticated: Boolean(token && user),
      login,
      acceptSession,
      logout,
    }),
    [user, token, login, acceptSession, logout],
  )

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth() {
  const ctx = useContext(AuthContext)
  if (!ctx) throw new Error('useAuth must be used within AuthProvider')
  return ctx
}
