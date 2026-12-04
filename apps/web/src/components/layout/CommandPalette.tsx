import { useEffect, useMemo, useState } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { Search } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Dialog, DialogBody, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'

const COMMANDS = [
  { id: 'dashboard', label: 'Go to Dashboard', to: '/' },
  { id: 'repository', label: 'Go to Repository', to: '/repository' },
  { id: 'runs', label: 'Go to Runs', to: '/runs' },
  { id: 'plans', label: 'Go to Plans', to: '/plans' },
  { id: 'milestones', label: 'Go to Milestones', to: '/milestones' },
  { id: 'requirements', label: 'Go to Requirements', to: '/requirements' },
  { id: 'reports', label: 'Go to Reports', to: '/reports' },
  { id: 'admin', label: 'Go to Admin', to: '/admin' },
  { id: 'create-run', label: 'Create test run', to: '/runs/new' },
] as const

type CommandPaletteProps = {
  open: boolean
  onOpenChange: (open: boolean) => void
}

export function CommandPalette({ open, onOpenChange }: CommandPaletteProps) {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const [query, setQuery] = useState('')
  const [active, setActive] = useState(0)

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    if (!q) return COMMANDS
    return COMMANDS.filter((c) => c.label.toLowerCase().includes(q))
  }, [query])

  useEffect(() => {
    if (open) {
      setQuery('')
      setActive(0)
    }
  }, [open])

  useEffect(() => {
    setActive(0)
  }, [query])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogHeader>
        <DialogTitle>{t('common.commandPalette')}</DialogTitle>
      </DialogHeader>
      <DialogBody className="space-y-3">
        <div className="relative">
          <Search className="absolute left-2 top-2 h-4 w-4 text-fg-muted" />
          <Input
            autoFocus
            className="pl-8"
            placeholder={`${t('common.search')}…`}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'ArrowDown') {
                e.preventDefault()
                setActive((i) => Math.min(i + 1, filtered.length - 1))
              } else if (e.key === 'ArrowUp') {
                e.preventDefault()
                setActive((i) => Math.max(i - 1, 0))
              } else if (e.key === 'Enter') {
                const cmd = filtered[active]
                if (cmd) {
                  onOpenChange(false)
                  void navigate({ to: cmd.to })
                }
              }
            }}
          />
        </div>
        <ul className="max-h-64 overflow-auto rounded-md border border-border">
          {filtered.length === 0 ? (
            <li className="px-3 py-2 text-fg-muted">{t('common.empty')}</li>
          ) : (
            filtered.map((cmd, i) => (
              <li key={cmd.id}>
                <button
                  type="button"
                  className={cn(
                    'flex h-8 w-full items-center px-3 text-left hover:bg-border/40',
                    i === active && 'bg-border/40',
                  )}
                  onMouseEnter={() => setActive(i)}
                  onClick={() => {
                    onOpenChange(false)
                    void navigate({ to: cmd.to })
                  }}
                >
                  {cmd.label}
                </button>
              </li>
            ))
          )}
        </ul>
        <p className="text-[11px] text-fg-muted">Stub — wire to full command registry later.</p>
      </DialogBody>
    </Dialog>
  )
}
