import { useEffect, useRef } from 'react';
import { useDraftText } from '../DraftText';
import { MAX_PROMPT_CHARS } from '../generated/limits';
import type { PendingRequest, RequestAttachment } from '../types';

export type RequestData = { text: string; attachments: RequestAttachment[] } | null;

export function RequestBox({ request, commit, busy, focus }: {
  request: PendingRequest | null; commit: (data: RequestData) => void; busy: boolean; focus?: number | null;
}) {
  const field = useRef<HTMLTextAreaElement>(null);
  const [draft, change, flush] = useDraftText(request?.text ?? '', (_value, latest) => {
    const text = latest();
    const attachments = request?.attachments ?? [];
    commit(text.trim() || attachments.length ? { text, attachments } : null);
    return Promise.resolve(text);
  }, 400);
  useEffect(() => { if (focus != null) field.current?.focus(); }, [focus]);
  return <label className="dock-field">Request
    <textarea ref={field} aria-label="Request" value={draft} rows={3} maxLength={MAX_PROMPT_CHARS}
      disabled={busy} placeholder="What should happen here?"
      onChange={event => change(event.target.value)} onBlur={flush} />
  </label>;
}
