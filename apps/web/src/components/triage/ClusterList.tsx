import { useTranslation } from 'react-i18next'
import type { Schemas } from '@suitrun/api-client'
import { cn } from '@/lib/utils'
import { flakeSignal, labelCaption } from '@/components/triage/labels'

type Cluster = Schemas['ClusterRecord']

function snippet(text: string, n = 160) {
  const t = text.trim()
  return t.length <= n ? t : `${t.slice(0, n)}…`
}

type Props = {
  clusters: Cluster[]
  activeId: string | null
  onSelect: (id: string) => void
}

export function ClusterList({ clusters, activeId, onSelect }: Props) {
  const { t } = useTranslation()
  return (
    <aside className="min-h-0 overflow-auto border-r border-border">
      {clusters.map((c) => {
        const flake = flakeSignal(c.flake_stats, t)
        return (
          <button
            key={c.id}
            type="button"
            onClick={() => onSelect(c.id)}
            className={cn(
              'w-full border-b border-border px-3 py-2 text-left hover:bg-border/30',
              c.id === activeId && 'bg-accent/10',
            )}
          >
            <div className="flex items-center justify-between gap-2">
              <span className="font-mono text-[11px] text-fg-muted">
                {c.signature.slice(0, 12)}
              </span>
              <span className="text-[11px] text-fg-muted">×{c.size}</span>
            </div>
            <div className="mt-0.5 text-xs font-medium">
              {labelCaption(c, t)}
            </div>
            {flake && (
              <div className="mt-0.5 text-[11px] text-status-retest">{flake}</div>
            )}
            <p className="mt-1 line-clamp-2 font-mono text-[11px] text-fg-muted">
              {snippet(c.representative_text)}
            </p>
          </button>
        )
      })}
    </aside>
  )
}
