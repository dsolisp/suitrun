import { Paperclip } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import type { Attachment } from '@/api/types'
import { Badge } from '@/components/ui/badge'
import { cn } from '@/lib/utils'

function isImage(file: Attachment) {
  return file.mimeType.startsWith('image/') && Boolean(file.url) && file.url !== '#'
}

type CaseAttachmentsProps = {
  attachments: Attachment[]
  className?: string
  /** Image previews only (hide non-image files). */
  imagesOnly?: boolean
  compact?: boolean
}

export function CaseAttachments({
  attachments,
  className,
  imagesOnly = false,
  compact = false,
}: CaseAttachmentsProps) {
  const { t } = useTranslation()

  if (attachments.length === 0) {
    return imagesOnly ? null : (
      <p className="text-sm text-fg-muted">{t('common.empty')}</p>
    )
  }

  const images = attachments.filter(isImage)
  const other = imagesOnly ? [] : attachments.filter((file) => !isImage(file))

  if (imagesOnly && images.length === 0) {
    return null
  }

  return (
    <div className={cn('space-y-3', className)}>
      {images.length > 0 && (
        <ul
          className={cn(
            'grid gap-3',
            compact ? 'grid-cols-1' : 'sm:grid-cols-2',
          )}
        >
          {images.map((file) => (
            <li
              key={file.id}
              className="overflow-hidden rounded-md border border-border bg-bg-elevated"
            >
              <a
                href={file.url}
                target="_blank"
                rel="noreferrer"
                className="block focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
              >
                <img
                  src={file.url}
                  alt={file.name}
                  className={cn(
                    'w-full object-cover object-top bg-bg',
                    compact ? 'aspect-[16/10]' : 'aspect-video',
                  )}
                />
              </a>
              <div className="flex items-center gap-2 border-t border-border px-2 py-1.5">
                <span className="truncate text-xs">{file.name}</span>
                <Badge className="ml-auto shrink-0">
                  {(file.sizeBytes / 1024).toFixed(0)} KB
                </Badge>
              </div>
            </li>
          ))}
        </ul>
      )}

      {other.length > 0 && (
        <ul className="space-y-1">
          {other.map((file) => (
            <li
              key={file.id}
              className="flex h-8 items-center gap-2 rounded-md border border-border px-2"
            >
              <Paperclip className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
              {file.url && file.url !== '#' ? (
                <a
                  href={file.url}
                  target="_blank"
                  rel="noreferrer"
                  className="truncate text-sm text-accent hover:underline"
                >
                  {file.name}
                </a>
              ) : (
                <span className="truncate text-sm">{file.name}</span>
              )}
              <Badge className="ml-auto shrink-0">
                {(file.sizeBytes / 1024).toFixed(0)} KB
              </Badge>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}
