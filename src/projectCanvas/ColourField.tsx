import { fieldKeys, useFieldDraft } from '../CompactField';
import { colourHex } from '../colourValue';

/** Colour swatch plus hex text in one row; an empty value means no colour unless it is required. */
export function ColourField({ label, value, commit, fallback = '#ffffff', disabled, optional = true, valid, mixed = false }: {
  label: string; value: string; commit: (value: string) => void; fallback?: string; disabled?: boolean;
  /** An optional colour clears to no colour; a required one rejects an empty draft. */
  optional?: boolean;
  /** A multi-selection with different colours reads as "Mixed" rather than "None". */
  mixed?: boolean;
  /** A final check on the normalised hex value, for models with a narrower colour format. */
  valid?: (value: string) => boolean;
}) {
  const state = useFieldDraft(value, draft => commit(colourHex(draft.trim()) ?? (draft.trim() ? draft : '')), draft => {
    const trimmed = draft.trim();
    if (!trimmed) return optional;
    const hex = colourHex(trimmed);
    return !!hex && (!valid || valid(hex));
  }, undefined, `Enter a hex colour, such as #ff8800${optional ? ', or leave empty' : ''}.`);
  const current = colourHex(value.trim()) ?? value.trim();
  const picker = /^#[0-9a-f]{6}$/i.test(current) ? current : fallback;
  return <div className="props-colour" style={{ position: 'relative' }}>
    <label className={`props-swatch${current ? '' : ' is-empty'}`} title={`${label} colour`} style={current ? { background: current } : undefined}>
      <input type="color" value={picker} disabled={disabled} aria-label={`${label} colour`} onChange={event => commit(event.target.value)} />
    </label>
    <input className="props-hex" type="text" aria-label={label} placeholder={mixed ? 'Mixed' : 'None'} spellCheck={false}
      {...state.validation}
      value={state.draft} disabled={disabled} onChange={event => state.setDraft(event.target.value)}
      onBlur={state.settle} onKeyDown={fieldKeys(state.settle, state.cancel)} />
    {state.feedback}
  </div>;
}
