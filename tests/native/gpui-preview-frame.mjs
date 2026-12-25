// Run via gpui-editor.mjs --preview-frame --entry at 125% on a private display.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words} from './gpui-floating-panel.mjs';

const width = 620, height = 440;
const paint = [38,181,117];
const tabFocusedPaint = [220,160,30];
const activatedPaint = [40,95,215];
const mainLayer = randomUUID();
export const previewFrameFixture = {
  name:'Preview frame fixture',
  // The legacy mirror corresponds to a real document node. An orphaned
  // model layer is deliberately not a migratable Preview fixture.
  shape:{id:mainLayer,name:'Preview main',color:'#944550',
    pageWidth:width,pageHeight:height,rect:{x:0,y:0,width,height}},
  code:{
    html:`<!doctype html><html><body><main data-d="${mainLayer}"><input id="a" type="text" style="position:absolute;left:20px;top:20px;width:180px;height:40px"><button id="b" type="button" style="position:absolute;left:20px;top:80px;width:180px;height:40px">Go</button></main></body></html>`,
    css:'html,body,main{margin:0;width:100%;height:100%;position:relative;background:#944550}',
    js:`const main = document.querySelector('main');
    const a = document.getElementById('a');
    const b = document.getElementById('b');
    if (innerWidth === ${width} && innerHeight === ${height}) {
      main.style.background = 'rgb(${paint})';
    }
    b.addEventListener('focus', () => { main.style.background = 'rgb(${tabFocusedPaint})'; });
    b.addEventListener('click', () => {
      if (a.value === 'ac') main.style.background = 'rgb(${activatedPaint})';
    });`,
  },
};

export async function verifyPreviewFrame({folder,input,shot,key,window,pixelBounds}) {
  await key('Return',['Control']);
  const until = Date.now()+8500;
  let art;
  do {
    [art] = await pixelBounds([paint],{
      left:window.x+40,top:window.y+60,right:window.x+window.width-200,bottom:window.y+window.height-30,tolerance:4,
    });
    if (art && art.width > 500 && art.height > 400) break;
    art = null;
    await delay(100);
  } while (Date.now()<until);
  await shot('centered-preview');
  const children = (await input({action:'inspect'})).children;
  assert.equal(children.length, 0, 'CEF OSR preview must composite inside GPUI without a native child window');
  assert.ok(art,'The real exported page must see the displayed viewport dimensions');
  const metrics=await words(join(folder,'centered-preview.png'),
    {left:art.x,top:art.y-36,right:art.x+art.width,bottom:art.y-1});
  assert.match(metrics.map(word=>word.text).join(' '),/620\s*(?:×|x)\s*440\s*px/i,
    'Preview must label the real CSS viewport size');

  // Click center of input #a (CSS 110, 40 mapped to displayed art rect), type "acd", Backspace -> "ac", Tab -> focus #b (amber), Return -> activate #b (blue).
  await input({action:'click',point:{
    x:Math.round(art.x + art.width * (110 / width)),
    y:Math.round(art.y + art.height * (40 / height)),
  }});
  await delay(150);
  await input({action:'text',text:'acd'});
  await delay(150);
  await key('BackSpace');
  await delay(150);
  await key('Tab');
  const waitColor = async (rgb, msg) => {
    const end = Date.now() + 3000;
    while (Date.now() < end) {
      const [hit] = await pixelBounds([rgb], {
        left:art.x, top:art.y, right:art.x+art.width, bottom:art.y+art.height, tolerance:6,
      });
      if (hit && hit.width > 300) return hit;
      await delay(100);
    }
    assert.fail(msg);
  };
  await waitColor(tabFocusedPaint, 'Tab inside Preview must move focus from input #a to button #b');
  await key('Return');
  await waitColor(activatedPaint, 'Return on Tab-focused button #b must activate it with input value "ac"');

  await key('Escape');
  await delay(400);
  const [afterClose] = await pixelBounds([activatedPaint],{
    left:window.x+40,top:window.y+60,right:window.x+window.width-200,bottom:window.y+window.height-30,tolerance:6,
  });
  assert.ok(!afterClose || afterClose.width < 500,'Escape must close the preview back to the editor');
  console.log('CEF OSR preview frame centered inside GPUI at 125%, with typing, Backspace, Tab focus traversal, Return activation, and Escape close verified.');
}
