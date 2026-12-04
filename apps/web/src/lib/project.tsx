import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from 'react'
import { MOCK_PROJECTS } from '@/api/mock'
import type { Project } from '@/api/types'

type ProjectContextValue = {
  projects: Project[]
  projectId: string
  project: Project
  setProjectId: (id: string) => void
}

const ProjectContext = createContext<ProjectContextValue | null>(null)

export function ProjectProvider({ children }: { children: ReactNode }) {
  const projects = MOCK_PROJECTS
  const [projectId, setProjectIdState] = useState(
    () => localStorage.getItem('suitrun.projectId') ?? projects[0]!.id,
  )

  const setProjectId = useCallback((id: string) => {
    localStorage.setItem('suitrun.projectId', id)
    setProjectIdState(id)
  }, [])

  const project = useMemo(
    () => projects.find((p) => p.id === projectId) ?? projects[0]!,
    [projectId, projects],
  )

  return (
    <ProjectContext.Provider
      value={{ projects, projectId: project.id, project, setProjectId }}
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
