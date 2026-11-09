import { useState, type Dispatch, type SetStateAction } from 'react';

// In-memory only: closing a panel or changing projects must not discard unfinished input.
const drafts = new Map<string, unknown>();
export function useProjectDraft<T>(projectId: string, field: string, initial: T): [T, Dispatch<SetStateAction<T>>] {
  const key = `${projectId}:${field}`;
  const [value, setValue] = useState<T>(() => drafts.has(key) ? drafts.get(key) as T : initial);
  return [value, next => {
    const previous = drafts.has(key) ? drafts.get(key) as T : initial;
    const updated = typeof next === 'function' ? (next as (previous: T) => T)(previous) : next;
    drafts.set(key, updated);
    setValue(updated);
  }];
}
