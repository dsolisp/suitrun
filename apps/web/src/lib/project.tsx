import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import type { Schemas } from '@suitrun/api-client'
import { useProjects } from '@/api/queries'

type Project = Schemas['Project']

type ProjectContextValue = {
  projects: Project[]
  projectId: string
  project: Project | null
  isLoading: boolean
  setProjectId: (id: string) => void
}

const ProjectContext = createContext<ProjectContextValue | null>(null)

export function ProjectProvider({ children }: { children: ReactNode }) {
  const { data, isLoading } = useProjects()
  const projects = data?.items
  const [pickedId, setPickedId] = useState('')

  const setProjectId = useCallback((id: string) => {
    setPickedId(id)
  }, [])

  const project = useMemo(() => {
    const list = projects ?? []
    return list.find((p) => p.id === pickedId) ?? list[0] ?? null
  }, [pickedId, projects])

  return (
    <ProjectContext.Provider
      value={{
        projects: projects ?? [],
        projectId: project?.id ?? '',
        project,
        isLoading,
        setProjectId,
      }}
    >
      {children}
    </ProjectContext.Provider>
  )
}

export function useProject() {
  const ctx = useContext(ProjectContext)
  if (!ctx) throw new Error('useProject must be used within ProjectProvider')
  return ctx
}
