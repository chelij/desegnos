import { useProjectDraft } from './session/useProjectDraft';
import type { ProjectEdits } from './session/projectEdits';
import { useId, useState, type FormEvent } from 'react';
import { DraftText } from './DraftText';
import type { Brief, Decision, Project, Scope } from './types';
import { Icon } from './icons';
import { MAX_NAME_CHARS, MAX_PROMPT_CHARS } from './generated/limits';

export function scopeLabel(project: Project, scope: Scope) {
  if (scope.kind === 'project') return 'Whole project';
  if (scope.kind === 'page') return project.pages.find(page => page.id === scope.id)?.name ?? 'Missing boundary';
  const page = project.pages.find(page => findElement(page.elements, scope.id));
  const element = page ? findElement(page.elements, scope.id) : null;
  return page && element ? `${page.name} · ${element.name || element.text.trim().split('\n')[0] || element.kind}` : 'Missing layer';
}

function findElement(elements: Project['pages'][number]['elements'], id: string): Project['pages'][number]['elements'][number] | null {
  for (const element of elements) {
    if (element.id === id) return element;
    const found = findElement(element.children, id);
    if (found) return found;
  }
  return null;
}

function encodeScope(scope: Scope) { return scope.kind === 'project' ? 'project' : `${scope.kind}:${scope.id}`; }
function decodeScope(value: string): Scope {
  if (value === 'project') return { kind: 'project' };
  const [kind, id] = value.split(':');
  return { kind: kind === 'page' ? 'page' : 'element', id };
}

function ScopeSelect({ project, value, change, disabled = false }: { project: Project; value: Scope; change: (scope: Scope) => void; disabled?: boolean }) {
  return <label>Applies to<select value={encodeScope(value)} onChange={event => change(decodeScope(event.target.value))} disabled={disabled}>
    <option value="project">Whole project</option>
    {project.pages.map(page => <optgroup key={page.id} label={page.name}><option value={`page:${page.id}`}>Boundary: {page.name}</option>
      {page.elements.map(element => <option key={element.id} value={`element:${element.id}`}>{page.name} · {element.name || element.text.trim().split('\n')[0] || element.kind}</option>)}
    </optgroup>)}
  </select></label>;
}

export type DossierSection = 'overview' | 'brief' | 'decisions' | 'exceptions';

export function Notes({ project, initialSection = 'overview', edits, changeBrief, reviewGeneration }: {
  project: Project; initialSection?: DossierSection; reviewGeneration?: () => void; edits: Pick<ProjectEdits, 'setDecision' | 'removeDecision' | 'addException' | 'removeException'>; changeBrief: (patch: Partial<Brief>) => Promise<Brief>;
}) {
  const [tab, setTab] = useState<DossierSection>(initialSection);
  const tabId = useId();
  const sections = [{ id: 'overview', label: 'Overview' }, { id: 'brief', label: 'Brief' }, { id: 'decisions', label: 'Rules' }, { id: 'exceptions', label: 'Exceptions' }] as const;
  const latest = project.latestGeneration;
  const brief = ([['Purpose', project.brief.purpose], ['Audience', project.brief.audience], ['Brand name', project.brief.brandName], ['Voice and tone', project.brief.tone]] as const)
    .filter(([, value]) => value.trim());
  const [editing, setEditing] = useProjectDraft<Decision | null>(project.id, 'editing', null);
  const [topic, setTopic] = useProjectDraft(project.id, 'topic', '');
  const [value, setValue] = useProjectDraft(project.id, 'value', '');
  const [scope, setScope] = useProjectDraft<Scope>(project.id, 'scope', { kind: 'project' });
  const [protectedDecision, setProtectedDecision] = useProjectDraft(project.id, 'protectedDecision', false);
  const [rule, setRule] = useProjectDraft(project.id, 'rule', '');
  const [reason, setReason] = useProjectDraft(project.id, 'reason', '');
  const [exceptionScope, setExceptionScope] = useProjectDraft<Scope>(project.id, 'exceptionScope', { kind: 'project' });
  const [busy, setBusy] = useState(false);
  function resetDecision() { setEditing(null); setTopic(''); setValue(''); setScope({ kind: 'project' }); setProtectedDecision(false); }
  function editDecision(decision: Decision) {
    setEditing(decision); setTopic(decision.topic); setValue(decision.value); setScope(decision.scope); setProtectedDecision(decision.protected);
  }
  async function saveDecision(event: FormEvent) {
    event.preventDefault(); setBusy(true);
    try { if (await edits.setDecision({ topic: topic.trim(), value: value.trim(), scope, protected: protectedDecision }) !== null) resetDecision(); }
    finally { setBusy(false); }
  }
  async function saveException(event: FormEvent) {
    event.preventDefault(); setBusy(true);
    try { if (await edits.addException({ rule: rule.trim(), reason: reason.trim(), scope: exceptionScope }) !== null) { setRule(''); setReason(''); } }
    finally { setBusy(false); }
  }
  return <div className="notes">
    <div className="dossier-navigation"><div className="tabs" role="tablist" aria-label="Project brief sections">
      {sections.map((item, index) => <button key={item.id} id={`${tabId}-${item.id}`} role="tab" aria-selected={tab === item.id} aria-controls={`${tabId}-panel`} tabIndex={tab === item.id ? 0 : -1}
        onClick={() => setTab(item.id)} onKeyDown={event => {
          if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
          event.preventDefault();
          const next = event.key === 'Home' ? 0 : event.key === 'End' ? sections.length - 1 : (index + (event.key === 'ArrowRight' ? 1 : -1) + sections.length) % sections.length;
          setTab(sections[next].id); document.getElementById(`${tabId}-${sections[next].id}`)?.focus();
        }}>{item.label}</button>)}
    </div></div>
    <div id={`${tabId}-panel`} role="tabpanel" aria-labelledby={`${tabId}-${tab}`}>
    {tab === 'overview' && <div className="notes-section dossier-overview">
      {brief.length > 0 && <section aria-label="Project brief"><h3>Project brief</h3>
        <dl className="brief-summary">{brief.map(([label, value]) => <div key={label}><dt>{label}</dt><dd className="preserve-text">{value}</dd></div>)}</dl>
      </section>}
      {project.importedIdentity && <section aria-label="Imported brand"><h3>Imported brand</h3><p className="preserve-text">{project.importedIdentity.summary}</p><p className="field-help">From {project.importedIdentity.sourceName}</p>{project.importedIdentity.assets.length > 0 && <div className="dossier-identity-logos">{project.importedIdentity.assets.map(asset => <figure key={asset.id}><img src={asset.dataUri} alt={asset.name} /><figcaption>{asset.name}</figcaption></figure>)}</div>}</section>}
      {latest && reviewGeneration && <button className="conversation-link" onClick={reviewGeneration}>Latest generation · AI conversation <Icon name="chevron-right" size={14} /></button>}
      {!latest && !project.importedIdentity && brief.length === 0 && <p className="empty-message">No brief yet.</p>}
    </div>}
    {tab === 'brief' && <div className="notes-section brief-form">
      <DraftText label="Purpose" value={project.brief.purpose} commit={value => changeBrief({ purpose: value }).then(brief => brief.purpose)} multiline />
      <DraftText label="Audience" value={project.brief.audience} commit={value => changeBrief({ audience: value }).then(brief => brief.audience)} multiline />
      <DraftText label="Brand name" value={project.brief.brandName} commit={value => changeBrief({ brandName: value }).then(brief => brief.brandName)} />
      <DraftText label="Voice and tone" value={project.brief.tone} commit={value => changeBrief({ tone: value }).then(brief => brief.tone)} multiline />
    </div>}
    {tab === 'decisions' && <div className="notes-section">
      <div className="record-list">{project.decisions.length === 0 ? <p className="empty-message">No rules yet.</p> : project.decisions.map(decision => <article className="note-record" key={decision.id}>
        <div className="record-heading"><h3>{decision.topic}</h3>{decision.protected && <span className="badge">Fixed</span>}</div>
        <p className="preserve-text">{decision.value}</p><p className="small muted">{scopeLabel(project, decision.scope)}</p>
        <div className="inline-actions">{editing?.id !== decision.id && <button onClick={() => editDecision(decision)}>Edit rule</button>}<button className="subtle danger" onClick={() => { void edits.removeDecision(decision.id); if (editing?.id === decision.id) resetDecision(); }}>Remove rule</button></div>
      </article>)}</div>
      <form className="notes-entry" onSubmit={saveDecision}><h3>{editing ? 'Edit choice' : 'Add a choice'}</h3>
        <label>Topic<input required maxLength={MAX_NAME_CHARS} value={topic} onChange={event => setTopic(event.target.value)} disabled={!!editing} /></label>
        <label>Rule<textarea required rows={3} maxLength={MAX_PROMPT_CHARS} value={value} onChange={event => setValue(event.target.value)} /></label>
        <ScopeSelect project={project} value={scope} change={setScope} disabled={!!editing} />
        <label className="check-label"><input type="checkbox" checked={protectedDecision} onChange={event => setProtectedDecision(event.target.checked)} />Never change this rule</label>
        <div className="form-actions">{(editing || topic || value) && <button type="button" disabled={busy} onClick={resetDecision}>Discard draft</button>}<button className="primary" disabled={busy || !topic.trim() || !value.trim()}>{editing ? 'Save choice' : 'Add choice'}</button></div>
      </form>
    </div>}
    {tab === 'exceptions' && <div className="notes-section">
      <div className="record-list">{project.exceptions.length === 0 ? <p className="empty-message">No exceptions yet.</p> : project.exceptions.map(exception => <article className="note-record" key={exception.id}>
        <h3>{exception.rule}</h3><p className="preserve-text">{exception.reason}</p><p className="small muted">{scopeLabel(project, exception.scope)}</p>
        <button className="subtle danger" onClick={() => { void edits.removeException(exception.id); }}>Remove exception</button>
      </article>)}</div>
      <form className="notes-entry" onSubmit={saveException}><h3>Add an exception</h3>
        <label>Which rule?<input required maxLength={MAX_NAME_CHARS} value={rule} onChange={event => setRule(event.target.value)} /></label>
        <label>Why make an exception?<textarea required rows={3} maxLength={MAX_PROMPT_CHARS} value={reason} onChange={event => setReason(event.target.value)} /></label>
        <ScopeSelect project={project} value={exceptionScope} change={setExceptionScope} />
        <button className="primary" disabled={busy || !rule.trim() || !reason.trim()}>Add exception</button>
      </form>
    </div>}
    </div>
  </div>;
}
