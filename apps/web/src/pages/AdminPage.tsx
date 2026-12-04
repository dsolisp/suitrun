import { useState, type FormEvent } from 'react'
import { ExternalLink } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import {
  MOCK_CUSTOM_FIELDS,
  MOCK_DEFECT_TEMPLATES,
  MOCK_INTEGRATIONS,
  MOCK_ROLES,
  MOCK_USERS,
} from '@/api/mock'
import type { CustomField, DefectUrlTemplate } from '@/api/types'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogBody,
  DialogClose,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select } from '@/components/ui/select'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Textarea } from '@/components/ui/textarea'

export function AdminPage() {
  const { t } = useTranslation()
  const [tab, setTab] = useState('users')
  const [fields, setFields] = useState<CustomField[]>(MOCK_CUSTOM_FIELDS)
  const [templates, setTemplates] =
    useState<DefectUrlTemplate[]>(MOCK_DEFECT_TEMPLATES)
  const [fieldOpen, setFieldOpen] = useState(false)
  const [templateOpen, setTemplateOpen] = useState(false)
  const [fieldName, setFieldName] = useState('')
  const [fieldType, setFieldType] =
    useState<CustomField['type']>('text')
  const [templateName, setTemplateName] = useState('')
  const [templateUrl, setTemplateUrl] = useState('')

  function createField(e: FormEvent) {
    e.preventDefault()
    setFields((prev) => [
      ...prev,
      {
        id: `cf-${Date.now()}`,
        projectId: 'p-1',
        name: fieldName,
        entity: 'case',
        type: fieldType,
        required: false,
      },
    ])
    setFieldName('')
    setFieldType('text')
    setFieldOpen(false)
  }

  function createTemplate(e: FormEvent) {
    e.preventDefault()
    setTemplates((prev) => [
      ...prev,
      {
        id: `dt-${Date.now()}`,
        name: templateName,
        template: templateUrl,
        enabled: true,
      },
    ])
    setTemplateName('')
    setTemplateUrl('')
    setTemplateOpen(false)
  }

  return (
    <div className="space-y-4 p-4">
      <div>
        <h1 className="text-lg font-semibold">{t('admin.title')}</h1>
        <p className="text-xs text-fg-muted">{t('admin.localNote')}</p>
      </div>

      <Tabs value={tab} onValueChange={setTab}>
        <TabsList>
          <TabsTrigger value="users">{t('admin.users')}</TabsTrigger>
          <TabsTrigger value="roles">{t('admin.roles')}</TabsTrigger>
          <TabsTrigger value="fields">{t('admin.customFields')}</TabsTrigger>
          <TabsTrigger value="integrations">
            {t('admin.integrations')}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="users" className="mt-3">
          <div className="overflow-hidden rounded-lg border border-border">
            {MOCK_USERS.map((user) => (
              <div
                key={user.id}
                className="flex h-10 items-center justify-between border-b border-border px-3 last:border-b-0"
              >
                <div>
                  <div className="font-medium">{user.displayName}</div>
                  <div className="text-xs text-fg-muted">{user.email}</div>
                </div>
                <div className="flex gap-1">
                  {(user.roleIds ?? []).map((roleId) => {
                    const role = MOCK_ROLES.find((r) => r.id === roleId)
                    return (
                      <Badge key={roleId}>{role?.name ?? roleId}</Badge>
                    )
                  })}
                </div>
              </div>
            ))}
          </div>
        </TabsContent>

        <TabsContent value="roles" className="mt-3 space-y-2">
          {MOCK_ROLES.map((role) => (
            <div
              key={role.id}
              className="rounded-lg border border-border bg-bg-elevated p-3"
            >
              <div className="font-medium">{role.name}</div>
              <div className="mt-1 flex flex-wrap gap-1">
                {role.permissions.map((perm) => (
                  <Badge key={perm} className="font-mono">
                    {perm}
                  </Badge>
                ))}
              </div>
            </div>
          ))}
        </TabsContent>

        <TabsContent value="fields" className="mt-3 space-y-3">
          <div className="flex justify-end">
            <Button onClick={() => setFieldOpen(true)}>
              {t('common.create')}
            </Button>
          </div>
          <div className="overflow-hidden rounded-lg border border-border">
            {fields.map((field) => (
              <div
                key={field.id}
                className="flex h-10 items-center justify-between border-b border-border px-3 last:border-b-0"
              >
                <div>
                  <div className="font-medium">{field.name}</div>
                  <div className="text-xs text-fg-muted">
                    {field.entity} · {field.type}
                  </div>
                </div>
                {field.required && <Badge variant="accent">required</Badge>}
              </div>
            ))}
          </div>
        </TabsContent>

        <TabsContent value="integrations" className="mt-3 space-y-4">
          <section className="space-y-2">
            <h2 className="text-sm font-semibold">
              {t('admin.defectTemplates')}
            </h2>
            <div className="flex justify-end">
              <Button onClick={() => setTemplateOpen(true)}>
                {t('common.create')}
              </Button>
            </div>
            {templates.map((tpl) => (
              <div
                key={tpl.id}
                className="rounded-lg border border-border p-3"
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="font-medium">{tpl.name}</div>
                  <Badge variant={tpl.enabled ? 'accent' : 'default'}>
                    {tpl.enabled ? 'enabled' : 'disabled'}
                  </Badge>
                </div>
                <code className="mt-1 block break-all font-mono text-[11px] text-fg-muted">
                  {tpl.template}
                </code>
              </div>
            ))}
          </section>

          <section className="space-y-2">
            <h2 className="text-sm font-semibold">SSO / IdP</h2>
            {MOCK_INTEGRATIONS.map((integration) => (
              <div
                key={integration.id}
                className="flex items-center justify-between rounded-lg border border-border px-3 py-2"
              >
                <div>
                  <div className="font-medium">{integration.name}</div>
                  <div className="text-xs uppercase text-fg-muted">
                    {integration.type}
                  </div>
                </div>
                <Badge variant={integration.enabled ? 'accent' : 'default'}>
                  {integration.enabled ? 'enabled' : 'disabled'}
                </Badge>
              </div>
            ))}
            <div className="flex flex-wrap gap-3 pt-1">
              <a
                href="https://openid.net/developers/how-connect-works/"
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-xs text-accent hover:underline"
              >
                {t('admin.oidcDocs')}
                <ExternalLink className="h-3 w-3" />
              </a>
              <a
                href="https://docs.oasis-open.org/security/saml/Post2.0/sstc-saml-tech-overview-2.0.html"
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-xs text-accent hover:underline"
              >
                {t('admin.samlDocs')}
                <ExternalLink className="h-3 w-3" />
              </a>
            </div>
          </section>
        </TabsContent>
      </Tabs>

      <Dialog open={fieldOpen} onOpenChange={setFieldOpen}>
        <DialogHeader>
          <DialogTitle>Create custom field</DialogTitle>
          <DialogClose onClose={() => setFieldOpen(false)} />
        </DialogHeader>
        <form onSubmit={createField}>
          <DialogBody className="space-y-3">
            <div className="space-y-1">
              <Label htmlFor="cf-name">Name</Label>
              <Input
                id="cf-name"
                value={fieldName}
                onChange={(e) => setFieldName(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="cf-type">Type</Label>
              <Select
                id="cf-type"
                value={fieldType}
                onChange={(e) =>
                  setFieldType(e.target.value as CustomField['type'])
                }
              >
                {[
                  'text',
                  'number',
                  'select',
                  'multiselect',
                  'date',
                  'checkbox',
                ].map((type) => (
                  <option key={type} value={type}>
                    {type}
                  </option>
                ))}
              </Select>
            </div>
          </DialogBody>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => setFieldOpen(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit">{t('common.create')}</Button>
          </DialogFooter>
        </form>
      </Dialog>

      <Dialog open={templateOpen} onOpenChange={setTemplateOpen}>
        <DialogHeader>
          <DialogTitle>Defect URL template</DialogTitle>
          <DialogClose onClose={() => setTemplateOpen(false)} />
        </DialogHeader>
        <form onSubmit={createTemplate}>
          <DialogBody className="space-y-3">
            <div className="space-y-1">
              <Label htmlFor="dt-name">Name</Label>
              <Input
                id="dt-name"
                value={templateName}
                onChange={(e) => setTemplateName(e.target.value)}
                required
              />
            </div>
            <div className="space-y-1">
              <Label htmlFor="dt-url">Template</Label>
              <Textarea
                id="dt-url"
                value={templateUrl}
                onChange={(e) => setTemplateUrl(e.target.value)}
                placeholder="https://…?title={{title}}"
                required
              />
            </div>
          </DialogBody>
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => setTemplateOpen(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit">{t('common.create')}</Button>
          </DialogFooter>
        </form>
      </Dialog>
    </div>
  )
}
