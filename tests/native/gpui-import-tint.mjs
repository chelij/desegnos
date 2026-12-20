import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase, words} from './gpui-floating-panel.mjs';

const logo = '<svg xmlns="http://www.w3.org/2000/svg" width="220" height="140">'
  + '<rect width="110" height="140" fill="#f02040"/></svg>';
export const importTintFixture = {
  name:'Imported Tint Fixture',
  shape:{
    id:randomUUID(), kind:'image', name:'Imported logo',
    color:null, rect:{x:225,y:200,width:220,height:140}, pageBackground:'#102030',
    pictureDataUri:`data:image/svg+xml;base64,${Buffer.from(logo).toString('base64')}`,
  },
};

export async function verifyImportTint({folder,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser}) {
  const original = [240,32,64], background = [16,32,48], tint = [32,160,96];
  const art = await visibleArtboard(original);
  const target = {x:Math.round(art.x+art.width/2),y:Math.round(art.y+art.height/2)};
  const clear = {x:Math.round(art.x+art.width*1.5),y:target.y};
  const worker = await cefBrowser();
  const right = window.x+window.width;
  const dock = {left:right-265,right,top:window.y+65,bottom:window.y+window.height-28};
  const click = (x,y) => input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
  const readPanel = async name => {
    await shot(name);
    return words(join(folder,name+'.png'),dock);
  };
  const needed = (labels,label) => {
    const found = phrase(labels,label);
    assert.ok(found,`Missing ${label} in ${labels.map(word=>word.text).join(' ')}`);
    return found;
  };
  const choose = async value => {
    const filter = needed(await readPanel('image-filter'), 'Filter');
    await click(filter.left+122,filter.top+filter.height/2);
    await delay(250);
    await shot('image-filter-popup');
    const options = await words(join(folder,'image-filter-popup.png'),{
      ...dock,top:Math.round(filter.top+filter.height+7),
    });
    const choice = needed(options,value);
    await click(choice.left+choice.width/2,choice.top+choice.height/2);
  };
  const changeField = async (label,offset,value) => {
    await delay(250);
    const row = needed((await readPanel('image-tint-controls')).filter(word=>word.left<dock.left+78), label);
    await click(row.left+offset,row.top+row.height/2);
    await key('a',['Control']);
    await input({action:'text',text:value});
    await key('Return');
  };

  await click(target.x,target.y);
  await delay(400);
  const layers = needed(await readPanel('image-properties'), 'Layers');
  await click(right-18,layers.top+layers.height/2);
  await delay(260);
  await choose('Tint');
  await waitForCanvasPixel(target,[67,133,255],'The Tint option must immediately recolor the imported image',4500,2);
  // The active dropdown also says Tint. Use the label column to find the color row.
  await changeField('Tint',130,'#20a060');
  await waitForCanvasPixel(target,tint,'An entered tint must change the original RGB pixels',4500,2);
  await waitForCanvasPixel(clear,background,'Transparent pixels must keep showing the page behind them',4500,2);
  await changeField('Strength',105,'50');
  await waitForCanvasPixel(target,[136,96,80],'50% must blend the original and tint colors',4500,2);
  await click(target.x,target.y);
  await key('z',['Control']);
  await waitForCanvasPixel(target,tint,'One Undo must revert the strength change',4500,2);
  await choose('No filter');
  await waitForCanvasPixel(target,original,'No filter must restore the original source colors',4500,2);
  await cefBrowser(worker);
  console.log('Imported SVG recolored in live CEF; alpha, blend strength, Undo and original source verified.');
}
