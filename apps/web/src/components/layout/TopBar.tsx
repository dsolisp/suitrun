import { Search } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { CommandPalette } from './CommandPalette'
import { ProjectSwitcher } from './ProjectSwitcher'
import { ThemeToggle } from './ThemeToggle'
import { UserMenu } from './UserMenu'
import { useEffect, useState } from 'react'

export function TopBar() {
  const { t } = useTranslation()
  const [paletteOpen, setPaletteOpen] = useState(false)

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setPaletteOpen(true)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  return (
    <>
      <header className="flex h-12 shrink-0 items-center gap-3 border-b border-border bg-bg-elevated px-3">
        <ProjectSwitcher />
        <div className="flex-1" />
        <Button
          variant="outline"
          className="min-w-[220px] justify-between text-fg-muted"
          onClick={() => setPaletteOpen(true)}
        >
          <span className="inline-flex items-center gap-2">
            <Search className="h-3.5 w-3.5" />
            {t('common.search')}
          </span>
          <kbd className="rounded border border-border bg-bg px-1.5 text-[10px] font-mono">
            ⌘K
          </kbd>
        </Button>
        <ThemeToggle />
        <UserMenu />
      </header>
      <CommandPalette open={paletteOpen} onOpenChange={setPaletteOpen} />
    </>
  )
}
