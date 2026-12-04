import { useSyncExternalStore } from 'react'
import {
  getWorkspace,
  subscribeWorkspace,
  type WorkspaceState,
} from '@/lib/store'

export function useWorkspace(): WorkspaceState {
  return useSyncExternalStore(subscribeWorkspace, getWorkspace, getWorkspace)
}

export function useWorkspaceSelector<T>(
  selector: (state: WorkspaceState) => T,
): T {
  return useSyncExternalStore(
    subscribeWorkspace,
    () => selector(getWorkspace()),
    () => selector(getWorkspace()),
  )
}
