// Focused GPUI controls should activate exactly once on Enter/Space. The
// platform already produces a keyboard click on key-up.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';

export async function verifyHomeKeyboard({folder,input,shot,key,window}){
 const region={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const scan=async name=>{await shot(name);return words(join(folder,name+'.png'),region);};
 const showsStart=rows=>!!phrase(rows,'Show start page')||!!phrase(rows,'on launch');
 const prefs=phrase(await scan('keyboard-home-before'),'Preferences');
 assert.ok(prefs,'Visible Home Preferences');
 await input({action:'click',point:{x:Math.round(prefs.left+prefs.width/2),y:Math.round(prefs.top+prefs.height/2)}});
 await delay(400);
 assert.ok(showsStart(await scan('keyboard-home-open')),'Mouse activates Preferences');
 await key('space');await delay(450);
 assert.ok(!showsStart(await scan('keyboard-home-space')),'One focused Space must close Preferences, not toggle twice');
 await key('Return');await delay(450);
 assert.ok(showsStart(await scan('keyboard-home-return')),'One focused Enter opens Preferences');
 const settings=join(process.env.DESEGNOS_DATA_DIR,'project-settings.json');
 const read=async()=>JSON.parse(await readFile(settings,'utf8')).showStartPage!==false;
 const waitValue=async expected=>{const deadline=Date.now()+2500;let value;
   do{value=await read();if(value===expected)break;await delay(100);}while(Date.now()<deadline);
   assert.equal(value,expected,'Keyboard preference action must persist exactly one toggle');
 };
 const original=await read();
 await key('Tab');await delay(200);await key('space');await waitValue(!original);
 await key('Return');await waitValue(original);
 assert.ok(showsStart(await scan('keyboard-home-preference-restored')),'Preferences remains on Home after two explicit toggles');
 console.log('Home keyboard: real one-step Preferences toggle, Tab, Space/Enter checkbox persistence');
}
