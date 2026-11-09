import type { CommandName } from '../generated/commands';
import type { ExportJobView, Project, WorkspaceView } from '../types';
import { errorMessage } from '../errorMessage.js';

type Call = <T>(command: CommandName, args?: Record<string, unknown>) => Promise<T>;

/** Preview and Generate share the same prepare, estimate and automatic-send rule. */
export async function previewCodeJob(call: Call, project: Project, pageId: string, options: {
  aiConnected: boolean; spendingLimitUsd: number | null; background?: boolean;
  onJob?: (job: ExportJobView) => void | Promise<void>;
  current?: () => boolean;
}) {
  let job = await call<ExportJobView>('prepare_export', {
    projectId: project.id, revision: project.revision, destination: null,
    pageIds: [pageId], preview: true, buildBehaviours: options.aiConnected,
    background: options.background ?? false,
  });
  if (options.current && !options.current()) {
    await call('cancel_export', { jobId: job.jobId });
    return job;
  }
  await options.onJob?.(job);
  if (options.current && !options.current()) {
    await call('cancel_export', { jobId: job.jobId });
    return job;
  }
  if (job.status === 'prepared' && job.kind === 'code' && options.aiConnected
    && options.spendingLimitUsd !== null && job.estimateUsd <= options.spendingLimitUsd) {
    job = await call<ExportJobView>('start_export', { jobId: job.jobId });
    if (!options.current || options.current()) await options.onJob?.(job);
  }
  return job;
}

function unbuiltBehaviourPages(workspace: WorkspaceView): string[] {
  const project = workspace.project;
  if (!project) return [];
  const unbuilt = new Set(workspace.pointerStates.filter(pointer =>
    ['unwired', 'needsGenerating', 'needsExporting'].includes(pointer.state)).map(pointer => pointer.id));
  return project.pages.filter(page => page.output === 'webpage'
    && project.pointers.some(pointer => pointer.kind === 'change' && unbuilt.has(pointer.id)
      && pointer.from.pageId === page.id && pointer.comment.trim())).map(page => page.id);
}

/** Serialize page jobs; a later apply cancels the old send and replaces its remaining work. */
export function createBehaviourWriter(call: Call, context: () => {
  project: Project | null; aiConnected: boolean; spendingLimitUsd: number | null;
  accept: (workspace: WorkspaceView) => void; setNotice: (message: string) => void;
}) {
  let epoch = 0;
  let active: string | null = null;
  let pending: WorkspaceView | null = null;
  let running: Promise<void> | null = null;

  async function drain() {
    while (pending) {
      const requested = pending;
      pending = null;
      const project = requested.project;
      if (!project) continue;
      const turn = epoch;
      const current = () => turn === epoch && context().project?.id === project.id;
      const pages = unbuiltBehaviourPages(requested);
      if (!current()) continue;
      if (!pages.length) { context().setNotice('Generated result applied.'); continue; }
      const problems = new Set<string>();
      context().setNotice('Writing behaviour…');
      for (const pageId of pages) {
        if (!current()) break;
        try {
          // Earlier page jobs can update project metadata and its revision.
          const workspace = await call<WorkspaceView>('get_workspace');
          if (!current() || workspace.project?.id !== project.id) break;
          if (!unbuiltBehaviourPages(workspace).includes(pageId)) continue;
          const job = await previewCodeJob(call, workspace.project, pageId, {
            ...context(), background: true, current,
            onJob: job => { active = job.jobId; },
          });
          active = null;
          if (!current()) break;
          if (job.status === 'prepared') problems.add('Behaviour left unbuilt: automatic writing is outside the spending limit.');
          else if (job.status !== 'ready') problems.add(job.message);
          else if (job.warnings.includes('Connect AI to build behaviours.')) problems.add('Behaviour left unbuilt: AI is not connected.');
          else for (const warning of job.warnings) problems.add(warning);
        } catch (error) { if (current()) problems.add(errorMessage(error)); }
        finally { active = null; }
      }
      if (current()) {
        try {
          const workspace = await call<WorkspaceView>('get_workspace');
          if (current() && workspace.project?.id === project.id) context().accept(workspace);
        } catch (error) { problems.add(errorMessage(error)); }
        if (current()) context().setNotice(problems.size ? [...problems].join(' ') : 'Behaviour written.');
      }
    }
  }

  return (workspace: WorkspaceView) => {
    epoch += 1;
    pending = workspace;
    if (active) void call('cancel_export', { jobId: active }).catch(() => {});
    if (!running) running = drain().finally(() => { running = null; });
    return running;
  };
}
