import { ImagePlus, X } from 'lucide-react'
import { useRef, type ChangeEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { Attachment } from '@/api/types'
import { cn } from '@/lib/utils'

type StepFieldImagesProps = {
  attachments: Attachment[]
  compact?: boolean
  editable?: boolean
  onAdd?: (file: Attachment) => void
  onRemove?: (attachmentId: string) => void
}

function isRenderableImage(file: Attachment) {
  return file.mimeType.startsWith('image/') && Boolean(file.url) && file.url !== '#'
}

export function StepFieldImages({
  attachments,
  compact = false,
  editable = false,
  onAdd,
  onRemove,
}: StepFieldImagesProps) {
  const { t } = useTranslation()
  const inputRef = useRef<HTMLInputElement>(null)
  const images = attachments.filter(isRenderableImage)

  function onFileChange(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0]
    e.target.value = ''
    if (!file || !onAdd) return
    if (!file.type.startsWith('image/')) return

    const reader = new FileReader()
    reader.onload = () => {
      const url = typeof reader.result === 'string' ? reader.result : ''
      if (!url) return
      onAdd({
        id: `local-${Date.now()}`,
        name: file.name,
        mimeType: file.type || 'image/png',
        sizeBytes: file.size,
        url,
        createdAt: new Date().toISOString(),
      })
    }
    reader.readAsDataURL(file)
  }

  if (!editable && images.length === 0) {
    return null
  }

  return (
    <div className={cn('mt-2 space-y-2', compact && 'mt-1')}>
      {images.map((file) => (
        <div
          key={file.id}
          className="group relative overflow-hidden rounded-md border border-border bg-bg"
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
                'w-full object-cover object-top',
                compact ? 'max-h-24' : 'max-h-48',
              )}
            />
          </a>
          {editable && onRemove && (
            <button
              type="button"
              onClick={() => onRemove(file.id)}
              className="absolute right-1.5 top-1.5 inline-flex h-6 w-6 items-center justify-center rounded-md bg-bg/90 text-fg border border-border hover:bg-border/40"
              aria-label={t('caseEditor.removeImage')}
            >
              <X className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      ))}

      {editable && (
        <>
          <input
            ref={inputRef}
            type="file"
            accept="image/*"
            className="sr-only"
            onChange={onFileChange}
          />
          <button
            type="button"
            onClick={() => inputRef.current?.click()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-dashed border-border px-2 text-[11px] text-fg-muted hover:border-accent hover:text-accent"
          >
            <ImagePlus className="h-3.5 w-3.5" />
            {t('caseEditor.addImage')}
          </button>
        </>
      )}
    </div>
  )
}
