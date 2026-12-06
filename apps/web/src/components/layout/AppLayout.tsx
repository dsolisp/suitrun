import { Suspense } from 'react'
import { QueryClientProvider } from '@tanstack/react-query'
import { Outlet } from '@tanstack/react-router'
import { AppShell } from '@/components/layout/AppShell'
import { RouteFallback } from '@/components/layout/RouteFallback'
import '@/lib/i18n'
import { ProjectProvider } from '@/lib/project'
import { queryClient } from '@/lib/query-client'

/** Authenticated chrome — kept out of the login chunk via lazy import. */
export function AppLayout() {
  return (
    <QueryClientProvider client={queryClient}>
      <ProjectProvider>
        <AppShell>
          <Suspense fallback={<RouteFallback />}>
            <Outlet />
          </Suspense>
        </AppShell>
      </ProjectProvider>
    </QueryClientProvider>
  )
}
