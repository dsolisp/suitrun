import { Link, useRouterState } from '@tanstack/react-router'
import {
  ClipboardList,
  Flag,
  FolderKanban,
  LayoutDashboard,
  Map,
  PlayCircle,
  Settings,
  ShieldCheck,
  BarChart3,
} from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

const NAV = [
  { to: '/', key: 'dashboard', icon: LayoutDashboard },
  { to: '/repository', key: 'repository', icon: FolderKanban },
  { to: '/runs', key: 'runs', icon: PlayCircle },
  { to: '/plans', key: 'plans', icon: ClipboardList },
  { to: '/milestones', key: 'milestones', icon: Flag },
  { to: '/requirements', key: 'requirements', icon: Map },
  { to: '/reports', key: 'reports', icon: BarChart3 },
  { to: '/admin', key: 'admin', icon: Settings },
] as const

export function Sidebar() {
  const { t } = useTranslation()
  const pathname = useRouterState({ select: (s) => s.location.pathname })

  return (
    <aside className="flex w-52 shrink-0 flex-col border-r border-border bg-bg-elevated">
      <div className="flex h-12 items-center gap-2 border-b border-border px-3">
        <ShieldCheck className="h-5 w-5 text-accent" />
        <div className="leading-tight">
          <div className="text-sm font-semibold tracking-tight">
            {t('appName')}
          </div>
          <div className="text-[10px] uppercase tracking-wider text-fg-muted">
            TMS
          </div>
        </div>
      </div>
      <nav className="flex flex-1 flex-col gap-0.5 p-2">
        {NAV.map((item) => {
          const Icon = item.icon
          const active =
            item.to === '/'
              ? pathname === '/'
              : pathname === item.to || pathname.startsWith(`${item.to}/`)
          return (
            <Link
              key={item.to}
              to={item.to}
              className={cn(
                'flex h-8 items-center gap-2 rounded-md px-2 text-[13px] transition-colors',
                active
                  ? 'bg-accent/12 text-accent font-medium'
                  : 'text-fg-muted hover:bg-border/40 hover:text-fg',
              )}
            >
              <Icon className="h-4 w-4" />
              {t(`nav.${item.key}`)}
            </Link>
          )
        })}
      </nav>
    </aside>
  )
}
