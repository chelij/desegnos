import { runInBrowser, tauriStub } from './browserFixture.mjs';

const script = `
  import React, { useState } from 'react';
  import { createRoot } from 'react-dom/client';
  import { flushSync } from 'react-dom';
  import { CompactNumberField, CompactTextField } from '/src/CompactField.tsx';
  import { PropertyField, validHttpUrl } from '/src/dock/controls.tsx';
  import { ColourField } from '/src/projectCanvas/ColourField.tsx';
  import { FontField } from '/src/projectCanvas/FontField.tsx';
  globalThis.__invoke = async () => ['Archivo'];
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 20));
  const commits = [];
  function Fields() {
    const [values, setValues] = useState({ Width: '50', Minimum: '5', Name: 'Home', Address: 'https://example.com', Colour: '#ffffff', Font: 'Archivo' });
    const props = label => ({ label, value: values[label], commit: value => {
      commits.push([label, value]); setValues(previous => ({ ...previous, [label]: value }));
    } });
    return <>
      <CompactNumberField {...props('Width')} prefix="W" min={1} max={100} />
      <CompactNumberField {...props('Minimum')} prefix="Min" min={0} optional />
      <CompactTextField {...props('Name')} valid={name => !!name.trim()} constraint="Enter a name." />
      <PropertyField {...props('Address')} valid={validHttpUrl} constraint="Enter an http or https address." />
      <ColourField {...props('Colour')} optional={false} />
      <FontField {...props('Font')} />
    </>;
  }
  const root = createRoot(document.getElementById('root'));
  const field = label => document.querySelector('input[aria-label="' + label + '"]');
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  async function type(label, draft) {
    const input = field(label);
    flushSync(() => input.focus());
    flushSync(() => { setter.call(input, draft); input.dispatchEvent(new Event('input', { bubbles: true })); });
    await tick();
    return input;
  }
  async function edit(label, draft) {
    const input = await type(label, draft);
    flushSync(() => input.blur()); await tick();
    return input;
  }
  function invalid(input, draft, message) {
    check(input.value === draft && input.getAttribute('aria-invalid') === 'true', 'Invalid draft was lost or unmarked: ' + draft);
    const description = document.getElementById(input.getAttribute('aria-describedby'));
    check(description?.textContent.includes(message), 'Missing constraint: ' + message);
  }
  try {
    flushSync(() => root.render(<Fields />)); await tick();
    for (const draft of ['abc', '1/0', '', '200', '-1']) {
      invalid(await edit('Width', draft), draft, 'from 1 to 100');
      check(commits.length === 0, 'Invalid number committed');
    }
    // The constraint disappears, while the invalid draft and marking remain.
    await new Promise(resolve => setTimeout(resolve, 2600));
    check(!document.querySelector('[role="alert"]'), 'Constraint did not disappear');
    check(field('Width').value === '-1' && field('Width').getAttribute('aria-invalid') === 'true', 'Timed feedback reset the invalid draft');
    const width = await edit('Width', '12*2');
    check(width.value === '24' && !width.hasAttribute('aria-invalid'), 'Corrected arithmetic did not resolve');
    check(commits.length === 1 && commits[0].join() === 'Width,24', 'Corrected number did not commit once');
    await edit('Minimum', '');
    check(commits.at(-1).join() === 'Minimum,', 'Optional number did not clear');
    invalid(await edit('Name', '   '), '   ', 'Enter a name');
    invalid(await edit('Address', 'not a URL'), 'not a URL', 'http or https');
    invalid(await edit('Colour', 'purple-ish'), 'purple-ish', '#ff8800');
    invalid(await edit('Font', ''), '', 'font family');
    const count = commits.length;
    const name = await type('Name', 'still a draft');
    flushSync(() => name.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })));
    await tick();
    check(name.value === 'Home' && !name.hasAttribute('aria-invalid') && commits.length === count, 'Escape did not discard the draft');
    await edit('Colour', 'abc');
    check(commits.at(-1).join() === 'Colour,#aabbcc', 'Valid shorthand colour did not normalise');
    await edit('Font', '  Arial  ');
    check(commits.at(-1).join() === 'Font,Arial', 'Valid font did not trim and commit');
    document.getElementById('result').textContent = 'PASS: property drafts, constraints, corrections and Escape';
  } catch (error) { document.getElementById('result').textContent = 'FAIL: ' + error.stack; }
  finally { root.unmount(); }
`;

console.log(await runInBrowser({ name: 'property-fields', script, plugins: [tauriStub] }));
