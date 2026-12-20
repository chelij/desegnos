// Run via gpui-editor.mjs --preview-frame --entry at 125% on a private display.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words} from './gpui-floating-panel.mjs';

const width = 620, height = 440;
const paint = [38,181,117];
export const previewFrameFixture = {
  name:'Preview frame fixture',
  shape:{id:randomUUID(),name:'Boundary fixture',color:'#5181eb',
    pageWidth:width,pageHeight:height,rect:{x:12,y:12,width:20,height:20}},
  code:{
    html:'<!doctype html><html><body><main></main></body></html>',
    css:'html,body,main{margin:0;width:100%;height:100%;background:#944550}',
    js:`if (innerWidth === ${width} && innerHeight === ${height}) {
      document.querySelector('main').style.background = 'rgb(${paint})';
    }`,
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
  await key('Escape');
  await delay(400);
  const [afterClose] = await pixelBounds([paint],{
    left:window.x+40,top:window.y+60,right:window.x+window.width-200,bottom:window.y+window.height-30,tolerance:4,
  });
  assert.ok(!afterClose || afterClose.width < 500,'Escape must close the preview back to the editor');
  console.log('CEF OSR preview frame centered inside GPUI at 125%, with a visible 620 × 440 px label matching the exported page viewport.');
}
