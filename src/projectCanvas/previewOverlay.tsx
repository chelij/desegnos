import { useLayoutEffect, useRef, useState } from 'react';
import type { PreviewState } from './interactionTypes';

export function PreviewOverlay({ preview, close, refresh }: { preview: PreviewState; close: () => void; refresh: () => void }) {
  const onClose = useRef(close);
  onClose.current = close;
  const frame = useRef<HTMLIFrameElement>(null);
  const [status, setStatus] = useState<'loading' | 'ready' | 'failed'>('loading');
  useLayoutEffect(() => {
    if (!preview.url) return;
    // The sandbox gives preview scripts an opaque origin. Match the exact window as well.
    const message = (event: MessageEvent) => {
      if (event.source !== frame.current?.contentWindow || event.origin !== 'null') return;
      if (event.data === 'desegnos:preview-escape') onClose.current();
      if (event.data === 'desegnos:preview-ready') { window.clearTimeout(timer); setStatus('ready'); }
    };
    const timer = window.setTimeout(() => setStatus('failed'), 15000);
    window.addEventListener('message', message);
    return () => { window.clearTimeout(timer); window.removeEventListener('message', message); };
  }, [preview.url]);
  return <div className="preview-overlay" onPointerDown={event => event.stopPropagation()}>
    <div className="preview-overlay-bar">
      <span className="preview-overlay-title">Preview</span>
      {preview.stale && <><span className="preview-outdated">Preview is out of date</span><button type="button" className="dock-action" onClick={refresh}>Refresh</button></>}
      <button type="button" className="dock-action" onClick={close}>Close (Esc)</button>
    </div>
    <div className="preview-overlay-content" aria-busy={status === 'loading'}>
      {status !== 'ready' && <div className="preview-overlay-status" role="status">{status === 'loading' ? 'Loading…' : <button type="button" className="dock-action" onClick={refresh}>Retry</button>}</div>}
      {preview.url && <iframe ref={frame} className="preview-overlay-frame" title="Preview export" src={preview.url}
        style={{ visibility: status === 'ready' ? 'visible' : 'hidden' }} onError={() => setStatus('failed')}
        sandbox="allow-scripts allow-forms allow-popups allow-modals" />}
    </div>
  </div>;
}
