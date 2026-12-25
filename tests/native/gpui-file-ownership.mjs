import assert from 'node:assert/strict';
import {copyFile,readFile} from 'node:fs/promises';
import {join} from 'node:path';

// Use actual .desegnos files and edits through the native service. A backup
// may not be open beside the original, but it may never silently activate it.
export async function verifyFileOwnership({call,folder}) {
  const original=join(folder,'Working.desegnos');
  const backup=join(folder,'Backup.desegnos');
  let view=await call('new_untitled_project',{template:'website',appearance:'light'});
  const save=async()=>{
    const result=await call('save_project_checked',{saveAs:false});
    assert.equal(result.status,'saved');
    view=result.workspace;
  };
  const rename=async name=>{
    view=await call('edit_project',{revision:view.project.revision,command:{type:'rename_project',name}});
  };
  const first=await call('save_untitled_project',{name:'Original baseline',path:original});
  assert.equal(first.status,'saved');
  view=first.workspace;
  await copyFile(original,backup);
  const backupBefore=await readFile(backup);
  await rename('Working file newer');
  await save();

  const previousSession=view.history.sessionId;
  assert.equal(view.canUndo,true,'A saved edit must still be undoable');
  view=await call('open_recent_project',{path:original});
  assert.equal(view.path,original);
  assert.equal(view.history.sessionId,previousSession,'Reopen must focus the existing session');
  assert.equal(view.canUndo,true,'Reopen of the same file cannot clear Undo');
  view=await call('undo_project');
  assert.equal(view.project.name,'Original baseline');
  view=await call('redo_project');
  assert.equal(view.project.name,'Working file newer');
  await save();
  const originalBefore=await readFile(original);

  let opened;
  try {
    opened=await call('open_project',{path:backup});
  } catch (error) {
    assert.match(error.message,/cop(y|ied)|already open|same project/i);
    const current=await call('get_workspace');
    assert.equal(current.path,original,'A refusal leaves the original session intact');
    assert.deepEqual(await readFile(original),originalBefore);
    assert.deepEqual(await readFile(backup),backupBefore);
    await call('close_project',{projectId:current.project.id,discard:false});
    opened=await call('open_project',{path:backup});
  }
  assert.equal(opened.path,backup,'Success must refer to the exact file requested');
  assert.equal(opened.project.name,'Original baseline','The backup shows its own content');
  view=opened;
  await rename('Edit on the backup only');
  await save();
  assert.equal(view.path,backup);
  assert.deepEqual(await readFile(original),originalBefore,'Saving B must not write any bytes to A');
  assert.notDeepEqual(await readFile(backup),backupBefore,'The requested backup receives the save');
  console.log('PASS: Recent preserves Undo; opening and saving a copied file never redirects the write to the original.');
}
