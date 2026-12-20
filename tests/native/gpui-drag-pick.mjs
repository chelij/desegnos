// Run through gpui-editor.mjs --drag-pick --entry on a private display.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {setTimeout as delay} from 'node:timers/promises';

const paint = [28,207,130];
const paper = [34,37,53];
const shape = {
  id:randomUUID(), name:'Authored drag target', color:'#1ccf82',
  rect:{x:130,y:130,width:140,height:100},
};
export const dragPickFixture = {
  name:'Drag pick fixture', shape,
  code:{
    html:`<!doctype html><html><body><div id="target" data-d="${shape.id}"></div></body></html>`,
    css:`html,body{margin:0;background:rgb(${paper})}#target{position:absolute;left:490px;top:470px;width:140px;height:100px;background:rgb(${paint})}`,
    js:`const pick = document.elementsFromPoint.bind(document);
      document.elementsFromPoint = (x,y) => {
        if (pick(x,y).includes(document.getElementById('target'))) {
          const until = performance.now()+145;
          while (performance.now()<until) {} // Busy renderer, but only for artwork picks.
        }
        return pick(x,y);
      };`,
  },
};

export async function verifyDragPick({input,shot,key,visibleArtboard,pixelBounds,canvasPixel,cefBrowser}) {
  const base = await visibleArtboard(paint,{tolerance:3});
  const worker = await cefBrowser();
  const from = {x:base.x+Math.round(base.width/2),y:base.y+Math.round(base.height/2)};
  const to = {x:from.x+74,y:from.y+15};
  const drag = (hold = 0) => input({action:'drag',from,to,hold,
    path:[from,{x:from.x+5,y:from.y+1},to]});
  const position = async () => (await pixelBounds([paint],{tolerance:3}))[0];
  const shifted = (box,px) => box && Math.abs(box.x-base.x-px)<=5;
  const wait = async (predicate,why,timeout = 3000) => {
    const until = Date.now()+timeout;
    for (;;) {
      const actual = await position();
      if (predicate(actual)) return;
      if (Date.now()>=until) {
        await shot('drag-pick-failure');
        assert.fail(`${why}: ${JSON.stringify({base,actual})}`);
      }
      await delay(75);
    }
  };
  const moving = drag(1200);
  try {
    await wait(box=>shifted(box,74),'The held drag must move visible authored artwork before release',1000);
    await shot('delayed-drag-preview');
  } finally { await moving; }
  await wait(box=>shifted(box,74),'Releasing must commit the move');
  await delay(450);
  await key('z',['Control']);
  await wait(box=>shifted(box,0),'Undo must return the artwork to its start');
  await drag();
  await wait(box=>shifted(box,74),'A quick release before the DOM reply must still move the artwork');
  await delay(450);
  await key('z',['Control']);
  await wait(box=>shifted(box,0),'The quick drag must also be one Undo');
  // A real press on empty canvas must still show the marquee while held.
  await key('Escape');
  const blank = {x:from.x-85,y:from.y-55}, corner = {x:from.x-20,y:from.y-12};
  const sample = {x:blank.x+21,y:blank.y+13};
  const bare = await canvasPixel(sample);
  assert.ok(bare.every((c,i)=>Math.abs(c-paper[i])<=3),'The marquee probe must start on blank page');
  const selecting = input({action:'drag',from:blank,to:corner,hold:900});
  try {
    await delay(625);
    assert.notDeepEqual(await canvasPixel(sample),bare,'Dragging blank canvas must still show the marquee fill');
  } finally { await selecting; }
  await cefBrowser(worker);
  console.log('Delayed authored hits moved both before release and after a fast release; blank drags still marquee, and one Undo restores each move.');
}
