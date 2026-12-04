import { useState } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { ChevronDown, LogOut, UserRound } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { useAuth } from '@/lib/auth'
import { cn } from '@/lib/utils'

export function UserMenu() {
  const { user, logout } = useAuth()
  const { t } = useTranslation()
  const navigate = useNavigate()
  const [open, setOpen] = useState(false)

  if (!user) return null

  return (
    <div className="relative">
      <Button
        variant="ghost"
        className="gap-2 px-2"
        onClick={() => setOpen((v) => !v)}
      >
        <span className="flex h-6 w-6 items-center justify-center rounded-full bg-accent/15 text-accent">
          <UserRound className="h-3.5 w-3.5" />
        </span>
        <span className="max-w-[120px] truncate text-left">
          {user.displayName}
        </span>
        <ChevronDown className="h-3.5 w-3.5 text-fg-muted" />
      </Button>
      <div
        className={cn(
          'absolute right-0 top-9 z-40 w-48 rounded-md border border-border bg-bg-elevated py-1 shadow-lg',
          !open && 'hidden',
        )}
      >
        <div className="px-3 py-2 text-xs text-fg-muted border-b border-border">
          {user.email}
        </div>
        <button
          type="button"
          className="flex w-full items-center gap-2 px-3 py-2 text-left text-[13px] hover:bg-border/40"
          onClick={() => {
            logout()
            setOpen(false)
            void navigate({ to: '/login' })
          }}
        >
          <LogOut className="h-3.5 w-3.5" />
          {t('common.signOut')}
        </button>
      </div>
    </div>
  )
}
