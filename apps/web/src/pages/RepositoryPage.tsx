import { useMemo, useRef, useState } from 'react'
import { Link } from '@tanstack/react-router'
import {
  createColumnHelper,
  tableFeatures,
  useTable,
} from '@tanstack/react-table'
import { useVirtualizer } from '@tanstack/react-virtual'
import { ChevronDown, ChevronRight, Folder } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { MOCK_FOLDERS } from '@/api/mock'
import type { Folder as FolderType, TestCase } from '@/api/types'
import { Badge } from '@/components/ui/badge'
import { buttonVariants } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select } from '@/components/ui/select'
import { useWorkspace } from '@/lib/useWorkspace'
import { cn } from '@/lib/utils'

const features = tableFeatures({})
const helper = createColumnHelper<typeof features, TestCase>()
const columns = helper.columns([
  helper.accessor('key', {
    header: 'Key',
    cell: (info) => (
      <span className="font-mono text-xs text-accent">{info.getValue()}</span>
    ),
  }),
  helper.accessor('title', {
    header: 'Title',
    cell: (info) => <span className="truncate">{info.getValue()}</span>,
  }),
  helper.accessor('priority', {
    header: 'P',
  }),
  helper.accessor('status', {
    header: 'Status',
    cell: (info) => <Badge>{info.getValue()}</Badge>,
  }),
])

function FolderTree({
  folders,
  selectedId,
  onSelect,
}: {
  folders: FolderType[]
  selectedId: string | null
  onSelect: (id: string | null) => void
}) {
  const { t } = useTranslation()
  const [expanded, setExpanded] = useState<Set<string>>(
    () => new Set(folders.map((f) => f.id)),
  )
  const roots = folders.filter((f) => f.parentId === null)
  const byParent = (parentId: string) =>
    folders.filter((f) => f.parentId === parentId)

  function toggleExpand(id: string) {
    setExpanded((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  function Node({ folder, depth }: { folder: FolderType; depth: number }) {
    const children = byParent(folder.id)
    const isOpen = expanded.has(folder.id)
    return (
      <div>
        <div
          className={cn(
            'flex h-8 w-full items-center gap-1 rounded-md pr-2 text-left text-[13px] hover:bg-border/40',
            selectedId === folder.id && 'bg-accent/12 text-accent',
          )}
          style={{ paddingLeft: 8 + depth * 12 }}
        >
          {children.length > 0 ? (
            <button
              type="button"
              className="inline-flex h-6 w-6 items-center justify-center"
              onClick={() => toggleExpand(folder.id)}
              aria-label={isOpen ? t('repository.collapse') : t('repository.expand')}
            >
              {isOpen ? (
                <ChevronDown className="h-3.5 w-3.5 shrink-0" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5 shrink-0" />
              )}
            </button>
          ) : (
            <span className="w-6" />
          )}
          <button
            type="button"
            onClick={() => onSelect(folder.id)}
            className="flex min-w-0 flex-1 items-center gap-1.5"
          >
            <Folder className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">{folder.name}</span>
            <span className="ml-auto text-[11px] text-fg-muted">
              {folder.caseCount}
            </span>
          </button>
        </div>
        {isOpen &&
          children.map((child) => (
            <Node key={child.id} folder={child} depth={depth + 1} />
          ))}
      </div>
    )
  }

  return (
    <div className="space-y-0.5 p-2">
      <button
        type="button"
        onClick={() => onSelect(null)}
        className={cn(
          'flex h-8 w-full items-center rounded-md px-2 text-left text-[13px] hover:bg-border/40',
          selectedId === null && 'bg-accent/12 text-accent',
        )}
      >
        {t('repository.allCases')}
      </button>
      {roots.map((folder) => (
        <Node key={folder.id} folder={folder} depth={0} />
      ))}
    </div>
  )
}

export function RepositoryPage() {
  const { t } = useTranslation()
  const { cases } = useWorkspace()
  const [folderId, setFolderId] = useState<string | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [query, setQuery] = useState('')
  const [priority, setPriority] = useState('')
  const [status, setStatus] = useState('')
  const parentRef = useRef<HTMLDivElement>(null)

  const data = useMemo(() => {
    let rows = cases
    if (folderId) {
      const folder = MOCK_FOLDERS.find((f) => f.id === folderId)
      const descendantIds = new Set(
        MOCK_FOLDERS.filter(
          (f) =>
            f.id === folderId ||
            (folder && f.path.startsWith(`${folder.path}/`)),
        ).map((f) => f.id),
      )
      rows = rows.filter((c) => descendantIds.has(c.folderId))
    }
    if (query.trim()) {
      const q = query.toLowerCase()
      rows = rows.filter(
        (c) =>
          c.title.toLowerCase().includes(q) ||
          c.key.toLowerCase().includes(q),
      )
    }
    if (priority) rows = rows.filter((c) => c.priority === priority)
    if (status) rows = rows.filter((c) => c.status === status)
    return rows
  }, [cases, folderId, query, priority, status])

  const selected = data.find((c) => c.id === selectedId) ?? data[0] ?? null

  const table = useTable({
    features,
    columns,
    data,
  })

  const rows = table.getRowModel().rows
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 32,
    overscan: 12,
    getItemKey: (index) => rows[index]!.id,
  })

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 flex-wrap items-center justify-between gap-2 border-b border-border px-4">
        <h1 className="text-sm font-semibold">{t('repository.title')}</h1>
        <div className="flex flex-wrap items-center gap-2">
          <Select
            className="h-8 w-[88px]"
            value={priority}
            onChange={(e) => setPriority(e.target.value)}
            aria-label={t('repository.filterPriority')}
          >
            <option value="">{t('repository.anyPriority')}</option>
            {['P0', 'P1', 'P2', 'P3'].map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </Select>
          <Select
            className="h-8 w-[110px]"
            value={status}
            onChange={(e) => setStatus(e.target.value)}
            aria-label={t('repository.filterStatus')}
          >
            <option value="">{t('repository.anyStatus')}</option>
            {['draft', 'ready', 'deprecated'].map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </Select>
          <Input
            className="max-w-xs"
            placeholder={`${t('common.search')} cases…`}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>
      <div className="grid min-h-0 flex-1 grid-cols-[220px_minmax(0,1fr)_300px]">
        <section className="min-h-0 overflow-auto border-r border-border">
          <div className="px-3 py-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('repository.folders')}
          </div>
          <FolderTree
            folders={MOCK_FOLDERS}
            selectedId={folderId}
            onSelect={setFolderId}
          />
        </section>

        <section className="flex min-h-0 flex-col border-r border-border">
          <div className="grid h-8 grid-cols-[100px_minmax(0,1fr)_48px_88px] items-center border-b border-border bg-bg px-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            <span>Key</span>
            <span>Title</span>
            <span>P</span>
            <span>Status</span>
          </div>
          <div ref={parentRef} className="min-h-0 flex-1 overflow-auto">
            {rows.length === 0 ? (
              <p className="p-3 text-sm text-fg-muted">{t('common.empty')}</p>
            ) : (
              <div
                style={{
                  height: virtualizer.getTotalSize(),
                  position: 'relative',
                }}
              >
                {virtualizer.getVirtualItems().map((vRow) => {
                  const row = rows[vRow.index]!
                  const active = selected?.id === row.original.id
                  return (
                    <button
                      type="button"
                      key={row.id}
                      onClick={() => setSelectedId(row.original.id)}
                      className={cn(
                        'absolute left-0 grid w-full grid-cols-[100px_minmax(0,1fr)_48px_88px] items-center border-b border-border px-2 text-left hover:bg-border/30',
                        active && 'bg-accent/10',
                      )}
                      style={{
                        height: 32,
                        transform: `translateY(${vRow.start}px)`,
                      }}
                    >
                      {row.getAllCells().map((cell) => (
                        <div key={cell.id} className="min-w-0 truncate">
                          <table.FlexRender cell={cell} />
                        </div>
                      ))}
                    </button>
                  )
                })}
              </div>
            )}
          </div>
        </section>

        <section className="min-h-0 overflow-auto p-3">
          <div className="mb-2 text-[11px] font-medium uppercase tracking-wide text-fg-muted">
            {t('repository.detail')}
          </div>
          {selected ? (
            <div className="space-y-3">
              <div>
                <Link
                  to="/cases/$caseId"
                  params={{ caseId: selected.id }}
                  className="font-mono text-xs text-accent hover:underline"
                >
                  {selected.key}
                </Link>
                <Link
                  to="/cases/$caseId"
                  params={{ caseId: selected.id }}
                  className="block text-sm font-semibold hover:underline"
                >
                  {selected.title}
                </Link>
              </div>
              <div className="flex flex-wrap gap-1">
                <Badge>{selected.priority}</Badge>
                <Badge>{selected.status}</Badge>
                {selected.tags.map((tag) => (
                  <Badge key={tag}>{tag}</Badge>
                ))}
              </div>
              <p className="line-clamp-3 text-xs text-fg-muted">
                {selected.precondition}
              </p>
              <p className="text-xs text-fg-muted">
                {t('repository.stepCount', { count: selected.steps.length })}
              </p>
              <div className="flex flex-wrap gap-2">
                <Link
                  to="/cases/$caseId"
                  params={{ caseId: selected.id }}
                  className={buttonVariants()}
                >
                  {t('caseDetail.open')}
                </Link>
                <Link
                  to="/cases/$caseId/edit"
                  params={{ caseId: selected.id }}
                  className={buttonVariants({ variant: 'outline' })}
                >
                  {t('common.edit')}
                </Link>
              </div>
            </div>
          ) : (
            <p className="text-fg-muted">{t('common.empty')}</p>
          )}
        </section>
      </div>
    </div>
  )
}
