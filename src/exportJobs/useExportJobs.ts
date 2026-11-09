import { createBehaviourWriter, previewCodeJob } from './previewCodeJob';
import { errorValue, type ErrorValue } from '../errorMessage.js';
import { readJsonPreference, writeJsonPreference } from '../preferences';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { defaultExportFolder } from './exportFolder';
import { native } from '../api';
import type { Command, PointerStateView, Project, WorkspaceView, ExportCheck, ExportJobView, PickDestination } from '../types';
import { idlePlay, playIsActive, type PlayState } from '../projectCanvas/play';
import type { PreviewState } from '../ProjectCanvas';
import { errorMessage } from '../errorMessage.js';
import { browserOpenUrl } from '../userErrors.js';
import { projectHasPreviewPages } from '../visibleActions';
import type { EditorPanel, OpenPanel } from '../session/editorPanel';

type Context = {
  view: WorkspaceView | null;
  panel: EditorPanel;
  openPanel: (panel: OpenPanel) => void;
  closePanel: (kind: EditorPanel['kind']) => void;
  current: import("react").RefObject<WorkspaceView | null>;
  panels: import("../dock/panelState").PanelState;
  panelActions: import("../dock/panelState").PanelActions;
  accept: (next: WorkspaceView) => void;
  setNotice: (message: string, undo?: () => void, key?: string) => void;
  settle: () => Promise<void>;
  setError: import("react").Dispatch<import("react").SetStateAction<ErrorValue>>;
  setOpenFailure: import("react").Dispatch<import("react").SetStateAction<{ message: string; url: string; } | null>>;
  mutate: (command: Command | ((project: Project) => Command | null)) => Promise<WorkspaceView | null>;
  canvasFocus: string | null;
  selectedElementPageId: string | null;
  play: PlayState;
  setPlay: import("react").Dispatch<import("react").SetStateAction<PlayState>>;
  aiConnected: boolean;
  /** The AI spending limit; a Preview starts behaviour code by itself only within it. */
  spendingLimitUsd: number | null;
};

const EXPORT_FOLDERS_KEY = 'desegnos.export-folders';

const readExportFolders = (): Record<string, string> => readJsonPreference(EXPORT_FOLDERS_KEY, raw => !raw || typeof raw !== 'object' ? {}
  : Object.fromEntries(Object.entries(raw).filter((entry): entry is [string, string] => typeof entry[1] === 'string')));

export function useExportJobs(context: Context) {
  const latest = useRef(context);
  latest.current = context;
  const behaviourWriter = useRef<ReturnType<typeof createBehaviourWriter> | null>(null);
  if (!behaviourWriter.current) behaviourWriter.current = createBehaviourWriter(native, () => ({
    ...latest.current, project: latest.current.current.current?.project ?? null,
    setNotice: message => latest.current.setNotice(message, undefined, 'behaviour'),
  }));
  const buildBehaviours = useCallback((workspace: WorkspaceView) => {
    if (workspace.project) void behaviourWriter.current!(workspace);
  }, []);
  const { current, view, panel, setPlay, openPanel, closePanel } = context;
  const [exportFolders, setExportFolders] = useState<Record<string, string>>(readExportFolders);
  const projectId = view?.project?.id ?? null;
  const exportDestination = projectId ? exportFolders[projectId] ?? null : null;
  const [exportJob, setExportJob] = useState<ExportJobView | null>(null);
  const [exportError, setExportError] = useState('');
  const [exportSending, setExportSending] = useState(false);
  const operation = useRef<{ kind: 'export' | 'preview'; jobId: string | null } | null>(null);
  const previewEpoch = useRef(0);
  const [playingPreview, setPlayingPreview] = useState(false);
  const [checkedStates, setCheckedStates] = useState<PointerStateView[] | null>(null);
  const [checkedProject, setCheckedProject] = useState<string | null>(null);
  const [previewResult, setPreview] = useState<(Omit<PreviewState, 'stale'> & { revision: number | null }) | null>(null);
  const preview = useMemo<PreviewState | null>(() => previewResult ? {
    pageId: previewResult.pageId, url: previewResult.url,
    stale: previewResult.revision !== null && view?.project?.revision !== undefined && previewResult.revision !== view.project.revision } : null, [previewResult, view?.project?.revision]);
  const checkTimer = useRef<number | null>(null);

  const recheckExport = useCallback(async () => {
    const project = current.current?.project;
    if (!project) { setCheckedStates(null); setCheckedProject(null); return; }
    try {
      const check = await native<ExportCheck>('recheck_export', { projectId: project.id });
      setCheckedStates(check.states); setCheckedProject(project.id);
    } catch (error) { setCheckedStates(null); setCheckedProject(null); setExportError(errorMessage(error)); }
  }, []);
  const scheduleExportCheck = useCallback(() => {
    if (checkTimer.current !== null) window.clearTimeout(checkTimer.current);
    checkTimer.current = window.setTimeout(() => { checkTimer.current = null; void recheckExport(); }, 250);
  }, [recheckExport]);
  useEffect(() => { const currentProject = current.current?.project; if (!currentProject) { setCheckedStates(null); setCheckedProject(null); return; } scheduleExportCheck(); }, [view?.project?.id, view?.project?.revision, view?.project?.lastExport?.id, scheduleExportCheck]);
  useEffect(() => {
    const onFocus = () => scheduleExportCheck();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [scheduleExportCheck]);
  useEffect(() => { if (panel.kind === 'history') scheduleExportCheck(); }, [panel.kind, scheduleExportCheck]);
  useEffect(() => { closePanel('export'); setExportJob(null); setExportError(''); closePreview(); setPlay(idlePlay); }, [view?.project?.id]);
  // An error about a boundary that was added or removed no longer describes the current export.
  const pageIds = view?.project?.pages.map(page => page.id).join() ?? '';
  useEffect(() => { setExportError(''); }, [pageIds]);
  useEffect(() => { writeJsonPreference(EXPORT_FOLDERS_KEY, exportFolders); }, [exportFolders]);
  // A new export creates one project folder inside Documents/Desegnos.
  useEffect(() => {
    const project = view?.project;
    if (!project) return;
    let live = true;
    void defaultExportFolder(exportFolders[project.id]).then(path => {
      if (live) setExportFolders(current => current[project.id] === exportFolders[project.id] ? { ...current, [project.id]: path } : current);
    }).catch(error => { if (live) setExportError(errorMessage(error)); });
    return () => { live = false; };
  }, [view?.project?.id, view?.project?.name]);

  function openExportPanel(restore = true) {
    const { current, panels, panelActions } = context;
    const project = current.current?.project;
    if (!project) return;
    openPanel({ kind: 'export' });
    const epoch = previewEpoch.current;
    if (restore && !exportJob) void native<ExportJobView | null>('get_export_job', { projectId: project.id }).then(job => { if (job && previewEpoch.current === epoch && latest.current.current.current?.project?.id === project.id && !operation.current) setExportJob(job); }).catch(error => { if (latest.current.current.current?.project?.id === project.id) setExportError(errorMessage(error)); });
    if (panels.hidden) panelActions.toggleHidden();
    if (panels.collapsed) panelActions.setCollapsed(false);
  }

  async function ensureExportDestination(project: Project): Promise<string | null> {
    const saved = exportFolders[project.id];
    const path = await defaultExportFolder(saved).catch(error => { setExportError(errorMessage(error)); return saved ?? null; });
    if (!path) return null;
    setExportFolders(current => current[project.id] === saved ? { ...current, [project.id]: path } : current);
    return path;
  }

  async function chooseExportDestination() {
    const project = current.current?.project;
    if (!project) return;
    try {
      const picked = await native<PickDestination | null>('pick_export_destination');
      if (!picked) return;
      setExportFolders(current => ({ ...current, [project.id]: picked.path }));
    } catch (error) { setExportError(errorMessage(error)); }
  }

  /** A typed folder. Export itself checks it is safe to write; only its shape is checked here. */
  function setExportDestination(path: string) {
    const project = current.current?.project;
    const trimmed = path.trim();
    if (!project || !trimmed) return;
    if (!/^(\/|[A-Za-z]:[\\/]|\\\\)/.test(trimmed)) { setExportError('Enter the full path of the folder.'); return; }
    setExportError('');
    setExportFolders(current => ({ ...current, [project.id]: trimmed.replace(/[\\/]+$/, '') || trimmed }));
  }

  async function showJobResult(job: ExportJobView, previewPageId?: string | null, currentRequest = () => true) {
    if (!currentRequest() || latest.current.current.current?.project?.id !== job.projectId) return;
    let revision = latest.current.current.current?.project?.revision ?? null;
    if (job.status === 'ready') {
      const workspace = await native<WorkspaceView>('get_workspace');
      if (!currentRequest() || workspace.project?.id !== job.projectId || latest.current.current.current?.project?.id !== job.projectId) return;
      latest.current.accept(workspace);
      revision = workspace.project.revision;
    }
    if (previewPageId && job.result?.previewUrl) setPreview({ pageId: previewPageId, url: job.result.previewUrl, revision });
    if (!previewPageId && job.status === 'ready' && latest.current.panel.kind !== 'export') latest.current.setNotice(job.message);
  }

  async function runExport(previewPageId: string | null = null, playing = false) {
    if (operation.current?.kind === 'export' || operation.current && !previewPageId) return;
    if (previewPageId) closePreview();
    const turn = ++previewEpoch.current;
    const projectId = current.current?.project?.id;
    const active = { kind: previewPageId ? 'preview' as const : 'export' as const, jobId: null as string | null };
    operation.current = active;
    setExportSending(true);
    if (previewPageId) { setPlayingPreview(playing); setPreview({ pageId: previewPageId, url: null, revision: null }); }
    const currentRequest = () => operation.current === active && (!previewPageId || previewEpoch.current === turn)
      && latest.current.current.current?.project?.id === projectId;
    try {
      await context.settle();
      if (!currentRequest()) return;
      const project = current.current?.project;
      if (!project) return;
      if (previewPageId) {
        const job = await previewCodeJob(native, project, previewPageId, {
          aiConnected: context.aiConnected, spendingLimitUsd: context.spendingLimitUsd, current: currentRequest,
          onJob: async job => {
            active.jobId = job.jobId;
            await showJobResult(job, previewPageId, currentRequest);
          },
        });
        if (currentRequest() && job.status !== 'ready') {
          latest.current.setNotice(job.message);
          setPlayingPreview(false); setPreview(null);
        }
      } else {
        const destination = await ensureExportDestination(project);
        if (!currentRequest()) return;
        if (!destination) { await chooseExportDestination(); return; }
        setExportError(''); setExportJob(null);
        const job = await native<ExportJobView>('prepare_export', {
          projectId: project.id, revision: project.revision, destination,
          pageIds: null, preview: false, buildBehaviours: false,
        });
        if (!currentRequest()) return;
        active.jobId = job.jobId;
        setExportJob(job); await showJobResult(job, null, currentRequest);
      }
    } catch (error) {
      if (currentRequest()) {
        if (previewPageId) { latest.current.setNotice(errorMessage(error)); setPlayingPreview(false); setPreview(null); }
        else setExportError(errorMessage(error));
      }
    } finally {
      if (operation.current === active) { operation.current = null; setExportSending(false); }
    }
  }

  async function sendExport(prepared: ExportJobView | null = null) {
    const target = prepared && typeof prepared === 'object' && 'jobId' in prepared ? prepared : exportJob;
    if (!target || operation.current) return;
    const active = { kind: 'export' as const, jobId: target.jobId };
    operation.current = active;
    const currentRequest = () => operation.current === active && latest.current.current.current?.project?.id === target.projectId;
    setExportSending(true); setExportError('');
    try {
      const job = await native<ExportJobView>('start_export', { jobId: target.jobId });
      if (!currentRequest()) return;
      setExportJob(job);
      await showJobResult(job, null, currentRequest);
      if (job.status === 'failed' || job.status === 'cancelled') setExportError(job.message);
    } catch (error) { if (currentRequest()) setExportError(errorMessage(error)); }
    finally { if (operation.current === active) { operation.current = null; setExportSending(false); } }
  }

  async function cancelExport() {

    if (!exportJob || operation.current?.kind === 'preview') return;
    const target = exportJob;
    try {
      const job = await native<ExportJobView>('cancel_export', { jobId: target.jobId });
      if (latest.current.current.current?.project?.id === target.projectId) setExportJob(job);
    }
    catch (error) { setExportError(errorMessage(error)); }
  }

  function openExportFolder(path: string) {
    const { current, setError } = context;
    const project = current.current?.project;
    if (!project) return;
    void native('open_export_folder', { projectId: project.id, path }).catch(error => setError(errorValue(error)));
  }

  async function openInBrowser() {
    const { current, setError, setOpenFailure } = context;
    const project = current.current?.project;
    if (!project) return;
    try { await native<string>('open_in_browser', { projectId: project.id }); }
    catch (error) {
      const url = browserOpenUrl(error);
      setError(errorValue(error));
      if (url) setOpenFailure({ message: errorMessage(error), url });
    }
  }

  async function keepPointerCode(pointerId: string) {
    const { current, setError } = context;
    const project = current.current?.project;
    if (!project) return;
    try {
      const job = await native<ExportJobView>('keep_pointer_code', { projectId: project.id, pointerId });
      setExportJob(job); openExportPanel(false);
    } catch (error) { setError(errorValue(error)); }
  }

  function forgetExportPointer(pointerId: string) {
    const { mutate } = context;
    void mutate({ type: 'forget_export_pointer', pointer_id: pointerId });
  }

  function previewSelectedBoundary(preferredPageId?: string | null, playing = false) {
    const { canvasFocus, selectedElementPageId, current, play, setPlay } = context;
    const project = current.current?.project;
    if (!project || !projectHasPreviewPages(project)) return;
    const previewable = (pageId: string | null | undefined) => project.pages.find(page =>
      page.id === pageId && (page.output === 'webpage'))?.id;
    const target = previewable(preferredPageId) ?? previewable(canvasFocus) ?? previewable(selectedElementPageId) ?? previewable(project.homePageId)
      ?? project.pages.find(page => page.output === 'webpage')?.id;
    if (!target) return;
    if (playIsActive(play)) setPlay(idlePlay);
    void runExport(target, playing);
  }

  function closePreview() {
    previewEpoch.current += 1;
    const active = operation.current;
    if (active?.kind === 'preview') {
      operation.current = null;
      setExportSending(false);
      if (active.jobId) void native('cancel_export', { jobId: active.jobId }).catch(() => {});
    }
    setPlayingPreview(false);
    setPreview(null);
    void native('close_preview').catch(error => latest.current.setNotice(errorMessage(error)));
  }

  function refreshPreview() {

    const pageId = preview?.pageId;
    if (!pageId) return;
    void runExport(pageId, playingPreview);
  }

  return {
    destination: exportDestination, job: exportJob, error: exportError, sending: exportSending,
    previewBusy: exportSending && operation.current?.kind === 'preview',
    checkedStates, checkedProject, preview, playingPreview,
    openPanel: openExportPanel, chooseDestination: chooseExportDestination, setDestination: setExportDestination,
    /** Exports the included boundaries, or previews one page when given its id. */
    buildBehaviours, run: runExport, send: sendExport, cancel: cancelExport,
    openFolder: openExportFolder, openInBrowser, keepPointerCode, forgetPointer: forgetExportPointer,
    previewBoundary: previewSelectedBoundary, closePreview, refreshPreview };
}

/** Export and Preview: the job, its folder and every action on it. */
export type ExportJobs = ReturnType<typeof useExportJobs>;
