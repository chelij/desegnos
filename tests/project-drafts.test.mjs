import assert from 'node:assert/strict';
import test from 'node:test';
import { compileModules } from './typescript.mjs';

const modules = await compileModules(['src/session/useProjectDraft.ts']);
try {
  await modules.rewrite('useProjectDraft.js', source => source.replace(/^import .* from 'react';$/m,
    'const useState = initial => [typeof initial === "function" ? initial() : initial, () => {}];'));
  const { useProjectDraft } = await modules.load('useProjectDraft.js');
  await test('drafts survive remounts and remain isolated by project and form field', () => {
    const [, change] = useProjectDraft('first', 'rule', '');
    change('Keep this rule');
    assert.equal(useProjectDraft('first', 'rule', '')[0], 'Keep this rule');
    assert.equal(useProjectDraft('second', 'rule', '')[0], '');
    assert.equal(useProjectDraft('first', 'aiReply', '')[0], '');
    change(previous => `${previous}!`);
    assert.equal(useProjectDraft('first', 'rule', '')[0], 'Keep this rule!');
    change('');
    assert.equal(useProjectDraft('first', 'rule', '')[0], '', 'submit/discard clears the retained draft');
  });
} finally { await modules.cleanup(); }
