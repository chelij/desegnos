import {playFixture,playTemplate,verifyPlayRuntime} from './gpui-play-runtime.mjs';
import {slideTransitionsFixture,verifySlideTransitions} from './gpui-slide-transitions.mjs';
import {scrollSectionFixture,verifyScrollSection} from './gpui-scroll-section.mjs';
import {codeCleanupFindFixture,verifyCodeCleanupFind} from './gpui-code-cleanup-find.mjs';
import {colourModesFixture,verifyColourModes} from './gpui-colour-modes.mjs';
import {scrollEntranceFixture,verifyScrollEntrance} from './gpui-scroll-entrance.mjs';
import {shortcutFixture,verifyCanonicalShortcuts} from './gpui-shortcuts.mjs';
import {stackReorderFixture,verifyStackReorder} from './gpui-stack-reorder.mjs';
import {overlayActionsFixture,verifyOverlayActions} from './gpui-overlay-actions.mjs';
import {pointsFixture,verifyVectorPoints} from './gpui-vector-points.mjs';
import assert from 'node:assert/strict';
import {logoProjectName,logoFixture,verifyHugPicture} from './gpui-hug-picture.mjs';
import {eyedropperFixture, verifyEyedropper} from './gpui-eyedropper.mjs';
import {propertySlidersFixture, verifyPropertySliders} from './gpui-property-sliders.mjs';
import {fillOverlaysFixture, verifyFillOverlays} from './gpui-fill-overlays.mjs';
import {maskFixture,verifyMaskModifier} from './gpui-mask-modifier.mjs';
import {booleanFixture,verifyVectorBoolean} from './gpui-vector-boolean.mjs';
import {parametricFixture,verifyParametricShapes} from './gpui-parametric-shapes.mjs';
import {iconFixture,verifyUIIcons} from './gpui-ui-icons.mjs';
import {strokeFixture,verifyStrokeGeometry} from './gpui-stroke-geometry.mjs';
import {photoFiltersFixture, verifyPhotoFilters} from './gpui-photo-filters.mjs';
import {boundaryBackgroundFixture, verifyBoundaryBackground} from './gpui-boundary-background.mjs';
import {authoredOpacityFixture, verifyAuthoredOpacity} from './gpui-authored-opacity.mjs';
import {importTintFixture, verifyImportTint} from './gpui-import-tint.mjs';
import {sideResizeFixture, verifySideResize} from './gpui-side-resize.mjs';
import {dragPickFixture, verifyDragPick} from './gpui-drag-pick.mjs';
import {smartSpacingFixture, verifySmartSpacing} from './gpui-smart-spacing.mjs';
import {deepSelectionFixture, verifyDeepSelection} from './gpui-deep-selection.mjs';
import {richInlineFixture, verifyRichInline} from './gpui-inline-rich.mjs';
import {typographyFixture,verifyTypography} from './gpui-typography.mjs';
import {prepareCrashNotice,verifyCrashNotice} from './gpui-crash-notice.mjs';
import {verifyHomeKeyboard} from './gpui-keyboard-home.mjs';
import {verifyKeyboardPen} from './gpui-keyboard-pen.mjs';
import {verifyKeyboardControls} from './gpui-keyboard-controls.mjs';
import {passiveDragFixture, verifyPassiveDrag} from './gpui-passive-drag.mjs';
import {previewFrameFixture, verifyPreviewFrame} from './gpui-preview-frame.mjs';
import {documentLayerStackCode, layerStackFixture, verifyLayerStack} from './gpui-layer-reorder.mjs';
import {spawn,execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {promisify} from 'node:util';
import {createWriteStream} from 'node:fs';
import {createInterface} from 'node:readline';
import {mkdir,mkdtemp,rm,writeFile,readdir,readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from '../../scripts/native-guard.mjs';
import {codePaneFixture, codePaneTarget, mobileCodePaneFixture, verifyCodePane} from './gpui-code-pane.mjs';
import {codeAssistFixture,verifyCodeAssist} from './gpui-code-assist.mjs';
import {verifyRequestComposer, verifySelectedRequestDrafts, composerProjectName, otherProjectName, requestComposerCode, selectedRequestDesktop, selectedRequestPhone} from './gpui-request-composer.mjs';
import {verifyAuthoredCanvas,verifySavedAuthoredEdits,authoredGroup,authoredGroupCode,authoredNestedGroupCode,authoredFlatGroupCode,flatGroupMembers,authoredPaintedGroupCode,authoredRightAnchoredGroupCode,paintedGroupMembers,verifyAuthoredGroupDrag} from './gpui-authored-edits.mjs';
import {verifyWorkflows, workflowCode, workflowTarget} from './gpui-workflow-regressions.mjs';
import {verifyCefLifecycle} from './gpui-cef-lifecycle.mjs';
import {verifyContextDismissal} from './gpui-context-dismissal.mjs';
import {floatingPanelCode, floatingPanelTarget, prepareFloatingPanel, verifyFloatingPanel, words, phrase, clipboardText} from './gpui-floating-panel.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from '../../scripts/xvfb.mjs';
const nestedLogicalGroup=process.env.GPUI_TEST_LOGICAL_NESTED_GROUP==='1' ? randomUUID() : null;
const nestedLogicalCode=nestedLogicalGroup ? {
  ...authoredFlatGroupCode,
  html:authoredFlatGroupCode.html.replace('</main>', `<div data-d="${nestedLogicalGroup}" data-d-kind="group" data-d-name="Nested screenshot"></div></main>`),
  css:authoredFlatGroupCode.css+`[data-d="${nestedLogicalGroup}"]{display:contents}`,
} : authoredFlatGroupCode;

const exec=promisify(execFile),root=fileURLToPath(new URL('../../',import.meta.url));

async function seedProject(path, name, code, secondPage = false, appearanceFixture, shapeFixture, otherLayoutCode, withAlternative = false, includeRequestOwner = false) {
  const native = spawn(process.env.DESEGNOS_NATIVE_BINARY ?? join(root,'target/debug/desegnos'), ['--gpui-backend'],
    // This helper authors the on-disk control fixture before the editor's
    // optional open-time migration. New in the GUI can still use the probe.
    {stdio:['pipe','pipe','inherit'], env:{...Object.fromEntries(Object.entries(process.env)
      .filter(([key]) => key !== 'DESEGNOS_QA_DOCUMENT_CUTOVER')),DESEGNOS_QA_LEGACY_NEW:'1'}});
  const lines = createInterface({input:native.stdout});
  const replies = lines[Symbol.asyncIterator]();
  let id = 0;
  const call = async (command, args) => {
    native.stdin.write(JSON.stringify({id:++id,command,args})+'\n');
    for (;;) {
      const row = await Promise.race([
        replies.next(),
        delay(10000, null, {ref:false}).then(() => { throw Error(`Timed out waiting for ${command}`); }),
      ]);
      assert.ok(!row.done, 'Native host closed before returning the fixture');
      const reply = JSON.parse(row.value);
      if (reply.id !== id) continue;
      assert.equal(reply.error, undefined);
      return reply.value;
    }
  };
  try {
    let {project} = await call('new_untitled_project', {template:code===playFixture.code?playTemplate:code===slideTransitionsFixture.code?'slideDeck':'website',appearance:'light'});
    const edit = async command => {
      ({project} = await call('edit_project', {revision:project.revision,command}));
    };
    if (shapeFixture) {
      const page = project.pages[0];
      if (shapeFixture.pageBackground) await edit({type:'update_page',page_id:page.id,
        name:page.name,path:page.path,background:shapeFixture.pageBackground,included:page.included});
      if (shapeFixture.pageWidth || shapeFixture.pageHeight) await edit({type:'update_page_size',page_id:page.id,
        size_id:page.sizes[0].id,width:shapeFixture.pageWidth??page.sizes[0].width,
        height:shapeFixture.pageHeight??page.sizes[0].height});
      if (shapeFixture.id) await edit({type:'insert_elements',page_id:page.id,size_id:page.sizes[0].id,parent_id:null,index:0,
        picture_data_uri:shapeFixture.pictureDataUri,
        elements:[{
          id:shapeFixture.id,kind:shapeFixture.kind??'box',name:shapeFixture.name,rect:shapeFixture.rect,
          rotation:0,visible:true,locked:false,
          style:{fill:shapeFixture.color,stroke:{color:null,width:0},radius:0,opacity:1,
            sizing:shapeFixture.sizing,
            colorFilter:shapeFixture.colorFilter,
            shadow:{x:0,y:0,blur:0,color:null},
            textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,
              lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
          text:'',image:null,url:null,layout:{kind:'free'},children:shapeFixture.children??[],meta:{requests:[],context:[]},
        }],
      });
    }
    if (shapeFixture?.withReference) {
      await edit({type:'add_reference_item',item:{
        id:randomUUID(),rect:{x:640,y:700,width:40,height:40},kind:{kind:'note',text:'Reference fixture'},
      }});
    }
    if (code) await edit({type:'set_layout_code',page_id:project.pages[0].id,size_id:project.pages[0].sizes[0].id,code});
    if(code===codeAssistFixture.other)await edit({type:'add_colour_style',style:{...codeAssistFixture.pin,name:'Other Brand',value:'#239c76'}});
    if(code===codeAssistFixture.code){
      await edit({type:'add_colour_style',style:codeAssistFixture.pin});
      await edit({type:'add_text_style',style:codeAssistFixture.textStyle});
      await edit({type:'update_design_tokens',tokens:codeAssistFixture.tokens});
      await edit({type:'set_colour_style_dark',id:codeAssistFixture.pin.id,value:'#267dc1'});
    }
    if(code===playFixture.code){
      const page=project.pages[0],sizeId=page.sizes[0].id;
      for(const [from,to,kind] of [['toggle','panel','toggle'],['show','panel','show'],['hide','panel','hide'],['swap','swapped','swap']]){
        await edit({type:'add_pointer',pointer:{id:randomUUID(),kind:'change',
          from:{kind:'element',pageId:page.id,sizeId,elementId:playFixture.ids[from]},
          to:{kind:'element',pageId:page.id,sizeId,elementId:playFixture.ids[to]},
          comment:'',play:{kind,element:playFixture.ids[to],...(kind==='swap'?{withElement:playFixture.ids.donor}:{})}}});
      }
      if(playTemplate==='website'){
        const {width,height,x,y,kind,label}=page.sizes[0];
        await edit({type:'add_canvas_page',name:'Second runtime',path:'/second',size:{id:randomUUID(),width,height,x:x-width-120,y,kind,label}});
      }
      if(playTemplate!=='socialImage'){
        const next=project.pages[1];
        await edit({type:'set_layout_code',page_id:next.id,size_id:next.sizes[0].id,code:playFixture.second});
      }
    }
    if(code===slideTransitionsFixture.code){
      await edit({type:'set_layout_code',page_id:project.pages[1].id,size_id:project.pages[1].sizes[0].id,code:slideTransitionsFixture.second});
      await edit({type:'set_layout_code',page_id:project.pages[2].id,size_id:project.pages[2].sizes[0].id,code:slideTransitionsFixture.third});
      if(slideTransitionsFixture.thirdWidth){
        await edit({type:'update_page_size',page_id:project.pages[2].id,size_id:project.pages[2].sizes[0].id,width:slideTransitionsFixture.thirdWidth,height:project.pages[2].sizes[0].height});
      }
    }
    if (code === smartSpacingFixture.code) {
      await edit({type:'set_grid_settings',settings:{spacing:64,unit:'pixels',snap:true,kind:'dots',snapGrid:false,snapElements:true,snapGuides:false,snapPage:false}});
    }
    if (code === richInlineFixture.code) await edit({type:"add_colour_style",style:richInlineFixture.pin});
    if (code === importTintFixture.code) {
      await edit({type:'add_colour_style',style:{id:importTintFixture.pin.id,name:'Tint Test Violet',value:importTintFixture.pin.hex}});
    }
    if (otherLayoutCode) {
      const page = project.pages[0];
      const mobile = page.sizes.find(layout=>layout.label==='Phone');
      assert.ok(mobile,'The website fixture needs a Phone layout');
      await edit({type:'set_layout_code',page_id:page.id,size_id:mobile.id,code:otherLayoutCode});
    }
    if (code===colourModesFixture.code) {
      await edit({type:'add_colour_style',style:name==='Colour modes second'?{...colourModesFixture.pin,value:'#d07142'}:colourModesFixture.pin});
      await edit({type:'add_colour_style',style:colourModesFixture.ink});
      if(colourModesFixture.archive){
        await edit({type:'add_colour_style',style:colourModesFixture.archive});
        await edit({type:'set_colour_style_dark',id:colourModesFixture.archive.id,value:'#c4a294'});
      }
      if(name==='Colour modes second')await edit({type:'set_colour_style_dark',id:colourModesFixture.pin.id,value:'#7327a0'});
      const day=project.pages[0];
      await edit({type:'set_page_appearance',page_id:day.id,appearance:'light'});
      await edit({type:'update_page',page_id:day.id,name:'Day',path:day.path,background:day.background,included:day.included});
      const {width,height,x,y,kind,label}=day.sizes[0];
      await edit({type:'add_canvas_page',name:'Night',path:'/night',size:{id:randomUUID(),width,height,x:x-width-120,y,kind,label}});
      const night=project.pages[1];
      await edit({type:'set_page_appearance',page_id:night.id,appearance:'dark'});
      await edit({type:'set_layout_code',page_id:night.id,size_id:night.sizes[0].id,code:colourModesFixture.night});
    }
    if (appearanceFixture) {
      const {mode,svg} = appearanceFixture;
      const page = project.pages[0];
      await edit({type:'set_page_appearance',page_id:page.id,appearance:mode});
      for (const layout of page.sizes) await edit({type:'insert_elements',page_id:page.id,size_id:layout.id,parent_id:null,index:0,
        picture_data_uri:`data:image/svg+xml;base64,${svg}`,
        elements:[{
          id:randomUUID(),kind:'image',name:'Appearance SVG',
          rect:{x:0,y:0,width:576,height:360},rotation:0,visible:true,locked:false,
          style:{
            fill:null,stroke:{color:null,width:0},radius:0,opacity:1,
            shadow:{x:0,y:0,blur:0,color:null},
            textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,
              lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'},
          },
          text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
        }],
      });
    }
    if (secondPage) {
      const {width,height,x,y,kind,label} = project.pages[0].sizes[0];
      await edit({type:'add_canvas_page',name:'Second page',path:'/second',size:{
        id:randomUUID(),width,height,x:x-width-120,y,kind,label,
      }});
      await edit({type:'set_layout_code',page_id:project.pages[1].id,size_id:project.pages[1].sizes[0].id,code:{
        ...code,css:'html,body{margin:0;background:#25d181}main{height:900px}',
      }});
    }
    const saved = await call('save_untitled_project', {name,path});
    assert.equal(saved.status, 'saved');
    if (withAlternative) {
      await call('create_alternative',{name:'Staging'});
      await call('switch_alternative',{branch:'Main'});
    }
    const requestOwner = includeRequestOwner ? (await call('get_workspace',{})).requestOwner : undefined;
    native.stdin.end(JSON.stringify({id:++id,command:'__quit'})+'\n');
    assert.equal(await childExit(native), 0);
    return includeRequestOwner ? {...project,requestOwner} : project;
  } finally {
    lines.close();
    if (native.exitCode === null && native.signalCode === null) native.kill('SIGTERM');
  }
}

if(!process.argv.includes('--isolated')){
 const evidence=await mkdtemp(join(root,'test-results/gpui-editor-')),scratch=join(evidence,'session');await mkdir(scratch);const before=await desktopState();const env=xvfbEnvironment({...process.env,...(process.argv.includes('--entry')?{GPUI_EDITOR_BINARY:process.env.GPUI_EDITOR_BINARY ?? join(root,'target/debug/desegnos'),GPUI_EDITOR_WRAPPER:'1'}:{}),...(process.argv.includes('--dark')?{GPUI_EDITOR_THEME:'dark'}:{}),...(process.argv.includes('--menu-only')?{GPUI_EDITOR_MENU_ONLY:'1'}:{}),GPUI_EDITOR_EVIDENCE:evidence,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',WEBKIT_DISABLE_DMABUF_RENDERER:'1',DESEGNOS_SOFTWARE_RENDERING:'1',LIBGL_ALWAYS_SOFTWARE:'1',GALLIUM_DRIVER:'llvmpipe'}, !process.argv.includes('--hardware'));await createPrivateXdg(scratch,env);env.DESEGNOS_DATA_DIR=join(scratch,"app-data");await mkdir(env.DESEGNOS_DATA_DIR);await mkdir(join(evidence,"projects"));await writeFile(join(env.DESEGNOS_DATA_DIR,"project-settings.json"),JSON.stringify({defaultProjectLocation:join(evidence,"projects"),editorTheme:env.GPUI_EDITOR_THEME??'light',...((process.argv.includes('--mask-text')||process.argv.includes('--mask-shape')||process.argv.includes('--mask-text-stack')||process.argv.includes('--mask-vector')||process.argv.includes('--mask-invalid-vector')||process.argv.includes('--mask-invalid-source')||process.argv.includes('--mask-opacity-animation')||process.argv.includes('--mask-geometry-animation')||process.argv.includes('--stroke-geometry')||process.argv.includes('--ui-icons')||process.argv.includes('--parametric-shapes')||process.argv.includes('--vector-boolean')||process.argv.includes('--vector-points')||process.argv.includes('--overlay-actions')||process.argv.includes('--scroll-section')||process.argv.includes('--slide-transitions')||process.argv.includes('--stack-reorder')||process.argv.includes('--canonical-shortcuts')||process.argv.includes('--scroll-entrance')||process.argv.includes('--colour-modes'))?{editorLayout:{dockWidth:264,codeWidth:480,propertiesHeight:504,propertiesCollapsed:false,layersCollapsed:true,panelWeights:{},collapsedPanels:[]}}:{})}));
 if (process.argv.includes('--hardware')) {
  delete env.DESEGNOS_SOFTWARE_RENDERING;
  delete env.LIBGL_ALWAYS_SOFTWARE;
  delete env.GALLIUM_DRIVER;
 }
 if (env.GPUI_EDITOR_MENU_ONLY==='1') {
  await writeFile(join(env.DESEGNOS_DATA_DIR,'recent-projects.json'), JSON.stringify([
   {path:join(evidence,'projects','recent-fixture.desegnos'), name:'Menu test project'},
  ]));
 }
 if (process.argv.includes('--selected-undo')) env.GPUI_EDITOR_SELECTED_UNDO='1';
 if (process.argv.includes('--guides')) env.GPUI_EDITOR_GUIDES='1';
 if (process.argv.includes('--hug-picture')) { env.GPUI_EDITOR_HUG_PICTURE='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (['--nudge','--property-wheel','--undo-router','--history-labels'].some(flag=>process.argv.includes(flag))) env.GPUI_EDITOR_NUDGE='1';
 if (process.argv.includes('--history-labels')) env.GPUI_EDITOR_HISTORY_LABELS='1';
 if (process.argv.includes('--undo-router')) env.GPUI_EDITOR_UNDO_ROUTER='1';
 if (process.argv.includes('--property-wheel')) env.GPUI_EDITOR_PROPERTY_WHEEL='1';
 if (process.argv.includes('--reopen-appearance')) env.GPUI_EDITOR_REOPEN_APPEARANCE='1';
 if (process.argv.includes('--pan-appearance')) env.GPUI_EDITOR_PAN_APPEARANCE='1';
 if (process.argv.includes('--boundary-outline')) env.GPUI_EDITOR_BOUNDARY_OUTLINE='1';
 if (process.argv.includes('--canvas-context')) env.GPUI_EDITOR_CANVAS_CONTEXT='1';
 if (process.argv.includes('--duplicate-layout')) {
  env.GPUI_EDITOR_CANVAS_CONTEXT='1';
  env.GPUI_EDITOR_DUPLICATE_LAYOUT='1';
 }
 if (process.argv.includes('--live-menus')) env.GPUI_EDITOR_LIVE_MENUS='1';
 if (process.argv.includes('--eyedropper')) { env.GPUI_EDITOR_EYEDROPPER='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--property-sliders') || process.argv.includes('--property-sliders-125')) {
   env.GPUI_EDITOR_PROPERTY_SLIDERS='1';
   env.GPUI_X11_SCALE_FACTOR=process.argv.includes('--property-sliders-125') ? '1.25' : '1';
   // The delayed-reply assertion pauses only this isolated backend child.
   env.DESEGNOS_OUT_OF_PROCESS_BACKEND='1';
 }
 if (process.argv.includes('--boundary-background')) { env.GPUI_EDITOR_BOUNDARY_BACKGROUND='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--authored-opacity')) { env.GPUI_EDITOR_AUTHORED_OPACITY='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--document-import-tint')) env.GPUI_EDITOR_DOCUMENT_IMPORT_TINT='1';
 if (process.argv.includes('--import-tint') || env.GPUI_EDITOR_DOCUMENT_IMPORT_TINT === '1') {
   env.GPUI_EDITOR_IMPORT_TINT='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1';
 }
 if (process.argv.includes('--side-resize') || process.argv.includes('--guide-priority')) {
   env.GPUI_EDITOR_SIDE_RESIZE='1'; env.GPUI_X11_SCALE_FACTOR='1';
   if (process.argv.includes('--guide-priority')) env.GPUI_EDITOR_GUIDE_PRIORITY='1';
 }
 if (process.argv.includes('--keyboard-home')) env.GPUI_EDITOR_KEYBOARD_HOME='1';
 if (process.argv.includes('--keyboard-pen')) env.GPUI_EDITOR_KEYBOARD_PEN='1';
 if (process.argv.includes('--keyboard-controls')) env.GPUI_EDITOR_KEYBOARD_CONTROLS='1';
 if (process.argv.includes('--crash-notice')) env.GPUI_EDITOR_CRASH_NOTICE='1';
 if (process.argv.includes('--typography') || env.GPUI_EDITOR_CRASH_NOTICE==='1' || env.GPUI_EDITOR_KEYBOARD_PEN==='1' || env.GPUI_EDITOR_KEYBOARD_CONTROLS==='1') {env.GPUI_EDITOR_TYPOGRAPHY='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--mask-text')||process.argv.includes('--mask-shape')||process.argv.includes('--mask-text-stack')||process.argv.includes('--mask-vector')||process.argv.includes('--mask-invalid-vector')||process.argv.includes('--mask-invalid-source')||process.argv.includes('--mask-opacity-animation')||process.argv.includes('--mask-geometry-animation')||process.argv.includes('--stroke-geometry')||process.argv.includes('--ui-icons')||process.argv.includes('--parametric-shapes')||process.argv.includes('--vector-boolean')||process.argv.includes('--vector-points')||process.argv.includes('--overlay-actions')||process.argv.includes('--stack-reorder')||process.argv.includes('--canonical-shortcuts')||process.argv.includes('--scroll-entrance')) {env.GPUI_EDITOR_MASK_MODE=process.argv.includes('--scroll-entrance')?'scroll-entrance':process.argv.includes('--canonical-shortcuts')?'canonical-shortcuts':process.argv.includes('--stack-reorder')?'stack-reorder':process.argv.includes('--overlay-actions')?'overlay-actions':process.argv.includes('--vector-points')?'points':process.argv.includes('--vector-boolean')?'boolean':process.argv.includes('--parametric-shapes')?'parametric':process.argv.includes('--ui-icons')?'icons':process.argv.includes('--stroke-geometry')?'stroke':process.argv.includes('--mask-opacity-animation')?'animated-opacity':process.argv.includes('--mask-geometry-animation')?'animated-geometry':process.argv.includes('--mask-invalid-source')?'invalid-source':process.argv.includes('--mask-invalid-vector')?'invalid-vector':process.argv.includes('--mask-vector')?'vector':process.argv.includes('--mask-shape')?'mask':process.argv.includes('--mask-text-stack')?'image-stack':'text';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--play-runtime')) {env.GPUI_EDITOR_MASK_MODE='play-runtime';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR=process.env.GPUI_PLAY_DPI??'1';}
 if (process.argv.includes('--slide-transitions')) {env.GPUI_EDITOR_MASK_MODE='slide-transitions';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR=process.env.GPUI_SLIDE_DPI??'1';}
 if (process.argv.includes('--scroll-section')) {env.GPUI_EDITOR_MASK_MODE='scroll-section';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR=process.env.GPUI_SCROLL_DPI??'1';}
 if (process.argv.includes('--colour-modes')) {env.GPUI_EDITOR_MASK_MODE='colour-modes';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--fill-overlays')) {env.GPUI_EDITOR_FILL_OVERLAYS='1';env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--photo-filters')) {env.GPUI_EDITOR_PHOTO_FILTERS='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--inline-rich')) {env.GPUI_EDITOR_INLINE_RICH='1';env.GPUI_EDITOR_OSR='1';env.GPUI_X11_SCALE_FACTOR='1';}
 if (process.argv.includes('--deep-selection')) { env.GPUI_EDITOR_DEEP_SELECTION='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--smart-spacing')) { env.GPUI_EDITOR_SMART_SPACING='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--drag-pick')) { env.GPUI_EDITOR_DRAG_PICK='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--passive-drag')) { env.GPUI_EDITOR_PASSIVE_DRAG='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--preview-frame')) { env.GPUI_EDITOR_PREVIEW_FRAME='1'; env.GPUI_X11_SCALE_FACTOR='1.25'; }
 if (process.argv.includes('--document-layer-reorder')) env.GPUI_EDITOR_DOCUMENT_LAYER_REORDER='1';
 if (process.argv.includes('--layer-reorder') || env.GPUI_EDITOR_DOCUMENT_LAYER_REORDER === '1') {
   env.GPUI_EDITOR_LAYER_REORDER='1'; env.GPUI_X11_SCALE_FACTOR='1';
 }
 if (process.argv.includes('--live-zoom')) env.GPUI_EDITOR_LIVE_ZOOM='1';
 if (process.argv.includes('--osr') || process.argv.includes('--osr-request')) env.GPUI_EDITOR_OSR='1';
 if (process.argv.includes('--osr-request')) env.GPUI_EDITOR_OSR_REQUEST='1';
 if (process.argv.includes('--cef-lifecycle')) {
  assert.ok(process.argv.includes('--entry'),'The CEF lifecycle probe must use the native launcher (--entry)');
  env.GPUI_EDITOR_CEF_LIFECYCLE='1';
  env.GPUI_X11_SCALE_FACTOR='1';
  // Exercise the real launcher with an inherited path too long for CEF's
  // singleton socket. The worker, not the caller, owns the short fallback.
  env.TMPDIR=join(scratch,'cef-long-temp-'+'x'.repeat(108));
  await mkdir(env.TMPDIR,{mode:0o700});
 }
 if (process.argv.includes('--floating-panel')) {
  env.GPUI_EDITOR_FLOATING_PANEL='1';
  env.GPUI_EDITOR_OSR='1';
  env.GPUI_X11_SCALE_FACTOR='1';
 }
 if (process.argv.includes('--selected-requests')) env.GPUI_EDITOR_SELECTED_REQUESTS='1';
 if (process.argv.includes('--request-composer') || env.GPUI_EDITOR_SELECTED_REQUESTS==='1') { env.GPUI_EDITOR_COMPOSER='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--authored-group-drag')) {
  env.GPUI_EDITOR_AUTHORED_GROUP='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1';
  env.DESEGNOS_OUT_OF_PROCESS_BACKEND='1';
 }
 if (process.argv.includes('--authored-edits')) {
   env.GPUI_EDITOR_AUTHORED_EDITS='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1';
   if (env.GPUI_TEST_STALE_ARTBOARD_PICK==='1') {
     env.DESEGNOS_OUT_OF_PROCESS_BACKEND='1';
     env.DESEGNOS_FRAME_TIMING='1';
   }
 }
 if (process.argv.includes('--workflow-regressions')) { env.GPUI_EDITOR_WORKFLOWS='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--code-pane')||process.argv.includes('--code-assist')||process.argv.includes('--code-cleanup-find')) { env.GPUI_EDITOR_CODE_PANE='1'; env.GPUI_EDITOR_OSR='1'; if(process.argv.includes('--code-assist'))env.GPUI_EDITOR_CODE_ASSIST='1'; if(process.argv.includes('--code-cleanup-find'))env.GPUI_EDITOR_CODE_CLEANUP_FIND='1'; }
 if (process.argv.includes('--width-preview')) { env.GPUI_EDITOR_WIDTH_PREVIEW='1'; env.GPUI_EDITOR_OSR='1'; env.GPUI_X11_SCALE_FACTOR='1'; }
 if (process.argv.includes('--osr-crop')) {
  env.GPUI_EDITOR_OSR='1';
  env.GPUI_EDITOR_OSR_CROP='1';
  env.GPUI_X11_SCALE_FACTOR='1.5';
  env.DESEGNOS_FRAME_TIMING='1';
 }
 if (process.argv.includes('--osr-timing')) env.GPUI_EDITOR_OSR_TIMING='1';
 if (process.argv.includes('--osr-baseline')) {
  assert.ok(process.env.GPUI_EDITOR_BINARY, 'Set GPUI_EDITOR_BINARY to the pre-CEF editor build');
  env.GPUI_EDITOR_OSR='1';
  env.GPUI_EDITOR_OSR_BASELINE='1';
  env.DESEGNOS_CANVAS_BACKEND='webkit';
 }
 const screen = env.GPUI_EDITOR_OSR_CROP === '1' || env.GPUI_EDITOR_PREVIEW_FRAME === '1'
   || ((env.GPUI_EDITOR_PAN_APPEARANCE === '1' || env.GPUI_EDITOR_PROPERTY_SLIDERS === '1' || env.GPUI_EDITOR_CODE_CLEANUP_FIND === '1' || env.GPUI_EDITOR_MASK_MODE === 'slide-transitions' || env.GPUI_EDITOR_MASK_MODE === 'scroll-section') && Number(env.GPUI_X11_SCALE_FACTOR) > 1)
   ? '2048x1440x24' : '1600x1100x24';
 const child=spawn(resolveXvfbRun(),['-d','-e',join(evidence,'xvfb.log'),'-s',`-screen 0 ${screen}`,resolveDbusRunSession(),'--','node',fileURLToPath(import.meta.url),'--isolated'],{cwd:root,env,stdio:'inherit',detached:true});
 try{process.exitCode=await childExit(child);}finally{await stopGroup(child.pid);if(env.GPUI_EDITOR_CEF_LIFECYCLE==='1') await rm(env.TMPDIR,{recursive:true,force:true});await writeFile(join(evidence,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));}
 console.log(`Editor evidence: ${evidence}`);
}else{
 assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
 const folder=process.env.GPUI_EDITOR_EVIDENCE,log=createWriteStream(join(folder,'editor.log'));
 const lifecycle = process.env.GPUI_EDITOR_CEF_LIFECYCLE === '1';
 const panAppearance = process.env.GPUI_EDITOR_PAN_APPEARANCE === '1';
 const reopenAppearance = process.env.GPUI_EDITOR_REOPEN_APPEARANCE === '1';
 const nudge = process.env.GPUI_EDITOR_NUDGE === '1';
 const boundaryOutline = process.env.GPUI_EDITOR_BOUNDARY_OUTLINE === '1';
 const canvasContext = process.env.GPUI_EDITOR_CANVAS_CONTEXT === '1';
 const contextTarget = canvasContext ? {id:randomUUID(),name:'Context target',color:'#e03d31',
   pageBackground:process.env.GPUI_EDITOR_DUPLICATE_LAYOUT==='1'
     ? (process.env.GPUI_EDITOR_THEME==='dark' ? '#305f95' : '#e03d31') : undefined,
   rect:{x:120,y:200,width:140,height:90}} : undefined;
 const liveMenus = process.env.GPUI_EDITOR_LIVE_MENUS === '1';
 const eyedropper = process.env.GPUI_EDITOR_EYEDROPPER === '1';
 const boundaryBackground = process.env.GPUI_EDITOR_BOUNDARY_BACKGROUND === '1';
 const authoredOpacity = process.env.GPUI_EDITOR_AUTHORED_OPACITY === '1';
 const importTint = process.env.GPUI_EDITOR_IMPORT_TINT === '1';
 const documentImportTint = process.env.GPUI_EDITOR_DOCUMENT_IMPORT_TINT === '1';
 const eyedropperPath = join(folder,'projects','eyedropper.desegnos');
 const propertySliders = process.env.GPUI_EDITOR_PROPERTY_SLIDERS === '1';
 const propertySlidersPath = join(folder,'projects','sliders.desegnos');
 const fillOverlays=process.env.GPUI_EDITOR_FILL_OVERLAYS==='1';
 const maskModifier=!!process.env.GPUI_EDITOR_MASK_MODE;
 const strokeModifier=process.env.GPUI_EDITOR_MASK_MODE==='stroke';
 const iconModifier=process.env.GPUI_EDITOR_MASK_MODE==='icons';
 const overlayActions=process.env.GPUI_EDITOR_MASK_MODE==='overlay-actions';
 const scrollEntrance=process.env.GPUI_EDITOR_MASK_MODE==='scroll-entrance';
 const canonicalShortcuts=process.env.GPUI_EDITOR_MASK_MODE==='canonical-shortcuts';
 const stackReorder=process.env.GPUI_EDITOR_MASK_MODE==='stack-reorder';
 const pointsModifier=process.env.GPUI_EDITOR_MASK_MODE==='points';
 const booleanModifier=process.env.GPUI_EDITOR_MASK_MODE==='boolean';
 const parametricModifier=process.env.GPUI_EDITOR_MASK_MODE==='parametric';
 const playRuntime=process.env.GPUI_EDITOR_MASK_MODE==='play-runtime';
 const slideTransitions=process.env.GPUI_EDITOR_MASK_MODE==='slide-transitions';
 const scrollSection=process.env.GPUI_EDITOR_MASK_MODE==='scroll-section';
 const colourModes=process.env.GPUI_EDITOR_MASK_MODE==='colour-modes';
 const filterFixture=playRuntime?playFixture:slideTransitions?slideTransitionsFixture:scrollSection?scrollSectionFixture:colourModes?colourModesFixture:scrollEntrance?scrollEntranceFixture:canonicalShortcuts?shortcutFixture:stackReorder?stackReorderFixture:overlayActions?overlayActionsFixture:pointsModifier?pointsFixture:booleanModifier?booleanFixture:parametricModifier?parametricFixture:iconModifier?iconFixture:strokeModifier?strokeFixture:maskModifier?maskFixture:fillOverlays?fillOverlaysFixture:photoFiltersFixture;
 const photoFilters=process.env.GPUI_EDITOR_PHOTO_FILTERS==='1';
 const photoFiltersPath=join(folder,'projects','photo-filters.desegnos');
 const sideResize = process.env.GPUI_EDITOR_SIDE_RESIZE === '1';
 const sideResizePath = join(folder,'projects','side-resize.desegnos');
 const typography=process.env.GPUI_EDITOR_TYPOGRAPHY==='1';
 const crashNotice=process.env.GPUI_EDITOR_CRASH_NOTICE==='1';
 const keyboardHome=process.env.GPUI_EDITOR_KEYBOARD_HOME==='1';
 const keyboardPen=process.env.GPUI_EDITOR_KEYBOARD_PEN==='1';
 const keyboardControls=process.env.GPUI_EDITOR_KEYBOARD_CONTROLS==='1';
 const typographyPath=join(folder,'projects','typography.desegnos');
 const richInline=process.env.GPUI_EDITOR_INLINE_RICH==='1';
 const richInlinePath=join(folder,'projects','inline-rich.desegnos');
 const deepSelection = process.env.GPUI_EDITOR_DEEP_SELECTION === '1';
 const deepSelectionPath = join(folder,'projects','deep-selection.desegnos');
 const smartSpacing = process.env.GPUI_EDITOR_SMART_SPACING === '1';
 const smartSpacingPath = join(folder,'projects','smart-spacing.desegnos');
 const dragPick = process.env.GPUI_EDITOR_DRAG_PICK === '1';
 const dragPickPath = join(folder,'projects','drag-pick.desegnos');
 const passiveDrag = process.env.GPUI_EDITOR_PASSIVE_DRAG === '1';
 const passiveDragPath = join(folder,'projects','passive-drag.desegnos');
 const previewFrame = process.env.GPUI_EDITOR_PREVIEW_FRAME === '1';
 const layerStack = process.env.GPUI_EDITOR_LAYER_REORDER === '1';
 const documentLayerStack = process.env.GPUI_EDITOR_DOCUMENT_LAYER_REORDER === '1';
 const layerStackPath = join(folder,'projects','layer-reorder.desegnos');
 const liveZoom = process.env.GPUI_EDITOR_LIVE_ZOOM === '1';
 const osr = process.env.GPUI_EDITOR_OSR === '1';
 const osrRequest = process.env.GPUI_EDITOR_OSR_REQUEST === '1';
 const codePane = process.env.GPUI_EDITOR_CODE_PANE === '1';
 const codeAssist = process.env.GPUI_EDITOR_CODE_ASSIST === '1';
 const codeCleanupFind = process.env.GPUI_EDITOR_CODE_CLEANUP_FIND === '1';
 const composer = process.env.GPUI_EDITOR_COMPOSER === '1';
 const selectedRequests = process.env.GPUI_EDITOR_SELECTED_REQUESTS === '1';
 let composerProject;
 const workflows = process.env.GPUI_EDITOR_WORKFLOWS === '1';
 const authoredGroupDrag = process.env.GPUI_EDITOR_AUTHORED_GROUP === '1';
 const dormantFixture = authoredGroupDrag && process.env.GPUI_TEST_DORMANT_LEGACY==='1'
   ? {id:randomUUID(),name:'RecoveredBadge',color:'#27c387',rect:{x:320,y:245,width:160,height:105}} : null;
 const dormantParent = dormantFixture && process.env.GPUI_TEST_DORMANT_NESTED==='1' ? randomUUID() : null;
 const authoredEdits = process.env.GPUI_EDITOR_AUTHORED_EDITS === '1';
 const guideFixture = process.env.GPUI_EDITOR_GUIDES === '1';
 const guidePath = join(folder,'projects','guides.desegnos');
 const hugPicture=process.env.GPUI_EDITOR_HUG_PICTURE==='1';
 const hugPath=join(folder,'projects','hug-logo.desegnos');
 const workflowPath = join(folder,'projects','workflow-regressions.desegnos');
 let workflowProject;
 const widthPreview = process.env.GPUI_EDITOR_WIDTH_PREVIEW === '1';
 const floatingPanel = process.env.GPUI_EDITOR_FLOATING_PANEL === '1';
 let floatingFixture;
 const cropFixture = process.env.GPUI_EDITOR_OSR_CROP === '1'
   ? {id:randomUUID(),name:'Crop hover target',color:'#f46932',pageHeight:3200,rect:{x:350,y:1100,width:38,height:32}}
   : null;
 const baseline = process.env.GPUI_EDITOR_OSR_BASELINE === '1';
 const timing = process.env.GPUI_EDITOR_OSR_TIMING === '1';
 // This visual fixture uses no AI credentials. Do not let a freshly created
 // desktop keyring steal focus in the private Xvfb session.
 let motionPortal;
 if ((scrollEntrance && process.env.DES292_NATIVE_PHASE === 'motion') || (slideTransitions && process.env.DES294_NATIVE_PHASE === 'motion')) {
   assert.ok(process.env.DBUS_SESSION_BUS_ADDRESS, 'private dbus-run-session');
   await writeFile(join(folder,'mock-reduced-motion'), process.env.DES292_REDUCED_INITIAL === '0' ? '0' : '1');
   motionPortal = spawn('/usr/bin/python3',[join(root,'tests/native/mock-motion-portal.py'),folder],{stdio:['ignore','pipe','pipe']});
   let ready = ''; motionPortal.stdout.on('data',data=>{ready+=data;console.log('Private portal:',String(data))});
   motionPortal.stderr.on('data',data=>console.error(String(data)));
   process.once('exit',()=>motionPortal.kill());
   for(let i=0;i<30&&!ready.includes('ready');i++)await delay(100);
   assert.ok(ready.includes('ready'),'private portal ready');
 } else process.env.DBUS_SESSION_BUS_ADDRESS = 'unix:path=' + join(folder, 'unused-session-bus');
 const styledCanvas = lifecycle || panAppearance || canvasContext || liveMenus || liveZoom || boundaryOutline || osr;
 const nudgePath = join(folder,'projects','nudge.desegnos');
 if (nudge) await seedProject(nudgePath, 'Nudge fixture');
 if (reopenAppearance) {
   const svg = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="1440" height="900">
     <style>rect{fill:#f59e0b}@media(prefers-color-scheme:dark){rect{fill:#25d181}}</style>
     <rect width="1440" height="900"/>
   </svg>`).toString('base64');
   for (const mode of ['light','dark']) {
     await seedProject(join(folder,'projects',mode+'.desegnos'), `Saved ${mode} page`, null, false, {mode,svg});
   }
 }
 if (cropFixture) {
   const stripes = Array.from({length:96},(_,i)=>`<rect x="${2*i}" width="1" height="24" fill="#fff"/>`).join('');
   await seedProject(join(folder,'projects','crop.desegnos'), 'Native-density crop fixture', {
     html:`<!doctype html><html><body><main><div id="crop-target" data-d="${cropFixture.id}"></div><div id="live-marker"></div><svg id="pattern" viewBox="0 0 192 24" shape-rendering="crispEdges">${stripes}</svg><span id="glyph-check">HHHHHHHHHH</span></main></body></html>`,
     // Exercise an IPC arrival after the old 40 ms budget and the actual
     // mouse release. The selection must come from CEF, not model fallback.
     js:`const hitTest = document.elementsFromPoint.bind(document);
       document.elementsFromPoint = (x, y) => {
         const until = performance.now() + 85;
         while (performance.now() < until) {} // Reproduce a busy renderer only at pick time.
         return hitTest(x, y);
       };`,
     css:'html,body{margin:0;background:#39415a}main{height:3200px}'
       + '#crop-target{position:absolute;left:350px;top:1100px;width:38px;height:32px;background:#f46932}'
       + '#crop-target:hover{background:#1fd0ef}'
       + '#live-marker{position:absolute;left:405px;top:1108px;width:10px;height:22px;background:#11dd88;animation:ink .64s steps(1) infinite}@keyframes ink{50%{background:#aa11ff}}'
       + '#pattern{position:absolute;left:344px;top:1082px;width:32px;height:4px;background:#101010}'
       + '#glyph-check{position:absolute;left:344px;top:1072px;width:32px;height:7px;background:#080808;color:white;font:700 3.7px/6px monospace;white-space:nowrap}',
   }, false, undefined, cropFixture);
 } else if (floatingPanel) {
   const project = await seedProject(join(folder,'projects','floating-panel.desegnos'), 'Floating panel fixture', floatingPanelCode, false, undefined, floatingPanelTarget, undefined, false, true);
   floatingFixture = await prepareFloatingPanel(project);
 } else if (lifecycle) await seedProject(join(folder,'projects','cef-lifecycle.desegnos'), 'Lifecycle probe', {
   html:'<!doctype html><html><body><main></main></body></html>',js:'',
   css:'html,body{margin:0;background:#e03d31}main{height:900px}'
     +'main::after{content:"";position:absolute;left:685px;top:385px;width:70px;height:50px;background:#fee32b}',
 },true);
 else if (widthPreview) await seedProject(join(folder,'projects','width-preview.desegnos'), 'Width preview fixture', codePaneFixture,
   false, undefined, undefined, {
     html: mobileCodePaneFixture.html,
     css: 'html,body,main{margin:0;height:100%;background:#a53c23}'
       +'@media(max-width:550px){html,body,main{background:#9255a1}}'
       +'html.moved main{background:#2146ca}',
     js: 'addEventListener("pointermove",()=>document.documentElement.classList.add("moved"));',
   });
 else if (composer) {
   await seedProject(join(folder,'projects','composer-second.desegnos'),otherProjectName);
   composerProject=await seedProject(join(folder,'projects','composer.desegnos'),composerProjectName,selectedRequests ? selectedRequestDesktop : requestComposerCode,
     false,undefined,undefined,selectedRequests ? selectedRequestPhone : undefined,true,selectedRequests);
   floatingFixture=await prepareFloatingPanel(composerProject);
 }
 else if (hugPicture) await seedProject(hugPath,logoProjectName,undefined,false,undefined,logoFixture);
 else if (eyedropper) await seedProject(eyedropperPath,eyedropperFixture.name,eyedropperFixture.code,
   false,undefined,eyedropperFixture.shape);
 else if (propertySliders) await seedProject(propertySlidersPath,propertySlidersFixture.name,undefined,
   false,undefined,propertySlidersFixture.shape);
 else if (boundaryBackground) await seedProject(join(folder,'projects','boundary-background.desegnos'),boundaryBackgroundFixture.name,boundaryBackgroundFixture.code);
 else if (authoredOpacity) await seedProject(join(folder,'projects','authored-opacity.desegnos'),authoredOpacityFixture.name,authoredOpacityFixture.code,false,undefined,authoredOpacityFixture.shape);
 else if (importTint) await seedProject(join(folder,'projects','import-tint.desegnos'),importTintFixture.name,
   documentImportTint ? importTintFixture.code : undefined, false, undefined,
   documentImportTint ? undefined : importTintFixture.shape);
 else if (sideResize) await seedProject(sideResizePath,sideResizeFixture.name,undefined,
   false,undefined,sideResizeFixture.shape);
 else if (photoFilters) {
   if(colourModes)await seedProject(join(folder,'projects','colour-modes-second.desegnos'),'Colour modes second',filterFixture.code,false,undefined,undefined,filterFixture.phone);
   await seedProject(photoFiltersPath,filterFixture.name,filterFixture.code,false,undefined,undefined,filterFixture.phone);
 }
 else if (typography) await seedProject(typographyPath,typographyFixture.name,typographyFixture.code,false,undefined,undefined,typographyFixture.phone);
 else if (richInline) await seedProject(richInlinePath,richInlineFixture.name,richInlineFixture.code,false,undefined,undefined,richInlineFixture.phone);
 else if (deepSelection) await seedProject(deepSelectionPath,deepSelectionFixture.name,deepSelectionFixture.code,false,undefined,undefined,deepSelectionFixture.phone);
 else if (smartSpacing) await seedProject(smartSpacingPath,smartSpacingFixture.name,smartSpacingFixture.code);
 else if (dragPick) await seedProject(dragPickPath,dragPickFixture.name,dragPickFixture.code,
   false,undefined,dragPickFixture.shape);
 else if (passiveDrag) await seedProject(passiveDragPath,passiveDragFixture.name,passiveDragFixture.code,
   false,undefined,passiveDragFixture.shape);
 else if (previewFrame) await seedProject(join(folder,'projects','preview-frame.desegnos'),
   previewFrameFixture.name,previewFrameFixture.code,false,undefined,previewFrameFixture.shape);
 else if (layerStack) await seedProject(layerStackPath,layerStackFixture.name,documentLayerStack ? documentLayerStackCode : layerStackFixture.code,
   false,undefined,documentLayerStack ? undefined : layerStackFixture.shape);
 else if (guideFixture) {
   await seedProject(join(folder,'projects','no-guides.desegnos'),'No Guides Fixture');
   await seedProject(guidePath,'Ruler Guides Fixture');
 }
 else if (dormantFixture) {
   assert.equal(process.env.DESEGNOS_QA_DOCUMENT_CUTOVER,'1');
   const holder=dormantParent ? `<section id="recovery-host" data-d="${dormantParent}"></section>` : '';
   const shape=dormantParent ? {
     id:dormantParent,name:'RecoveredFrame',color:null,rect:{x:250,y:200,width:365,height:235},
     children:[{
       id:dormantFixture.id,kind:'box',name:dormantFixture.name,rect:{x:70,y:45,width:160,height:105},
       rotation:0,visible:true,locked:false,
       style:{fill:dormantFixture.color,stroke:{color:null,width:0},radius:0,opacity:1,
         shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',size:16,weight:400,
           italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},text:'',
       image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
     }],
   } : dormantFixture;
   const fixture=await seedProject(workflowPath,'Authored group fixture',{
     html:`<!doctype html><html><body><main><p id='keep'></p>${holder}</main></body></html>`,
     css:"body{margin:0;background:#39405a;min-height:900px}#keep{position:absolute;left:70px;top:70px;width:210px;height:100px;background:#c53d4e}"+
       "#recovery-host{position:absolute;left:250px;top:200px;width:365px;height:235px}",
     js:"document.body.dataset.children=document.querySelector('main').children.length;"
   },false,undefined,shape);
   const root=fixture.pages[0].sizes[0].elements[0];
   assert.equal(root.id,dormantParent??dormantFixture.id);
   if(dormantParent)assert.equal(root.children[0].id,dormantFixture.id);
   await writeFile(join(folder,'before-normal-open.desegnos'),await readFile(workflowPath));
 }
 else if (authoredGroupDrag) {
   const flat=process.env.GPUI_TEST_FLAT_EDITOR_GROUP==='1';
   const painted=process.env.GPUI_TEST_PAINTED_EDITOR_GROUP==='1';
   const legacyPainted=process.env.GPUI_TEST_LEGACY_PAINTED_GROUP==='1';
   const paintedCode=process.env.GPUI_TEST_GROUP_RIGHT_ANCHOR==='1' ? authoredRightAnchoredGroupCode : authoredPaintedGroupCode;
   const fixture=await seedProject(workflowPath,'Authored group fixture',flat ? (painted ? paintedCode : nestedLogicalCode) :
     process.env.GPUI_TEST_NESTED_AUTHORED_GROUP==='1' ? authoredNestedGroupCode : authoredGroupCode,
     false,undefined,legacyPainted ? {...authoredGroup,kind:'group',withReference:false} : flat ? undefined : authoredGroup);
   if(legacyPainted){
     assert.ok(flat && painted && process.env.DESEGNOS_QA_DOCUMENT_CUTOVER==='1');
     assert.equal(fixture.pages[0].sizes[0].elements[0].id,authoredGroup.id,'Fixture must start with a legacy elements tree');
     await writeFile(join(folder,'before-normal-open.desegnos'),await readFile(workflowPath));
   }
   if(flat && !legacyPainted) await exec('python3',['-c',`
import hashlib,json,sqlite3,sys
path,layout,serialized=sys.argv[1:]
groups=json.loads(serialized)
with sqlite3.connect(path) as c:
 head=c.execute("select head from branches where name='Main'").fetchone()[0]
 manifest=json.loads(c.execute('select manifest from versions where id=?',(head,)).fetchone()[0])
 layouts=json.loads(c.execute('select bytes from blobs where hash=?',(manifest['layout-documents'],)).fetchone()[0])
 data=json.dumps(dict(layouts=layouts,logicalGroups={layout:groups}),sort_keys=True,separators=(',',':')).encode()
 digest=hashlib.sha256(data).hexdigest()
 c.execute("insert or ignore into blobs(hash,kind,bytes) values(?, 'json', ?)",(digest,data))
 manifest['layout-documents']=digest
 c.execute('update versions set manifest=? where id=?',(json.dumps(manifest,sort_keys=True,separators=(',',':')).encode(),head))
`,workflowPath,fixture.pages[0].sizes[0].id,JSON.stringify(nestedLogicalGroup ? {
     [authoredGroup.id]:[nestedLogicalGroup,flatGroupMembers[1]], [nestedLogicalGroup]:[flatGroupMembers[0]],
   } : {[authoredGroup.id]:painted ? paintedGroupMembers : flatGroupMembers})]);
 }
 else if (workflows || authoredEdits) workflowProject=await seedProject(workflowPath,'Workflow fixture',workflowCode,
   false,undefined,workflowTarget,undefined,true);
 else if (codePane){
   if(codeAssist&&process.env.GPUI_CODE_ASSIST_OWNER==='1')await seedProject(join(folder,'projects','code-other.desegnos'),'Code assist second',codeAssistFixture.other);
   await seedProject(join(folder,'projects','code-pane.desegnos'), 'Code pane fixture', codeCleanupFind?codeCleanupFindFixture.code:codeAssist?codeAssistFixture.code:codePaneFixture,
     false, undefined, (codeAssist||codeCleanupFind)?undefined:codePaneTarget, codeCleanupFind?codeCleanupFindFixture.phone:codeAssist?codeAssistFixture.phone:mobileCodePaneFixture);
 }
 else if (styledCanvas) await seedProject(join(folder,'projects','theme.desegnos'), 'Styled canvas fixture', {
   html:'<!doctype html><html><body><main>' + (osrRequest ? '<button aria-label="Click trap"></button>' : '')
     + (contextTarget ? `<div data-d="${contextTarget.id}" data-d-name="Context target" data-d-kind="box"></div>` : '')
     + '</main></body></html>',
   js: osrRequest ? `
     const root = document.documentElement;
     const button = document.querySelector('button');
     button.addEventListener('pointermove', () => root.classList.add('moved'));
     button.addEventListener('pointerdown', () => root.classList.add('pressed'));
     button.addEventListener('click', () => root.classList.add('clicked'));
     document.addEventListener('keydown', () => root.classList.add('keyed'));
   ` : '',
   css:'html,body{margin:0;background:#e03d31}main{height:900px}@media(prefers-color-scheme:dark){body{background:#305f95}}'
     + (contextTarget ? `[data-d="${contextTarget.id}"]{position:absolute;left:120px;top:200px;width:140px;height:90px;background:#e03d31}` : '')
     + (panAppearance ? 'main:after{content:"";position:absolute;left:0;right:0;top:760px;height:24px;background:#2efa79}'
       + 'main:before{content:"";position:absolute;left:48%;width:24px;top:0;height:720px;background:#f9da31}' : '')
     + (osr ? 'main:before{content:"";position:absolute;left:80px;top:0;width:20px;height:900px;background:#f9da31}'
       + 'main:after{content:"";position:absolute;left:148px;top:0;width:20px;height:900px;background:#11dd88;animation:ink .64s steps(1) infinite}@keyframes ink{50%{background:#aa11ff}}' : '')
     + (osrRequest ? 'button{position:absolute;inset:0 auto 0 0;width:350px;opacity:0;z-index:2}'
       + 'html.moved main:before{background:#4de6f0}html.pressed main:before{background:#2100dd}'
       + 'html.keyed main:before{background:#fa1111}html.clicked main:before{background:#27eba7}' : ''),
 }, liveZoom, undefined, contextTarget);
 const launchEnv = {...process.env};
 const crashFixture=crashNotice ? await prepareCrashNotice(folder,launchEnv) : null;
 if (lifecycle) {
   const audit = join(process.env.TMPDIR,'cef-wait-audit.so');
   await exec('cc',['-Wall','-Wextra','-Werror','-fPIC','-shared',
     join(root,'tests/native/cef-wait-audit.c'),'-ldl','-o',audit]);
   launchEnv.LD_PRELOAD = [audit,launchEnv.LD_PRELOAD].filter(Boolean).join(':');
 }
 if (osr && !baseline && process.env.GPUI_EDITOR_WRAPPER === '1')
   Object.assign(launchEnv,{WAYLAND_DISPLAY:'unused-test-wayland',DESEGNOS_NATIVE_WAYLAND:'0'});
 const child=spawn(process.env.GPUI_EDITOR_BINARY??join(root,'target/debug/desegnos-gpui'),[],{cwd:root,env:launchEnv,stdio:['ignore','pipe','pipe']});child.stdout.pipe(log,{end:false});child.stderr.pipe(log,{end:false});
 let lifecycleStderr='';
 if (lifecycle) {
   child.stderr.setEncoding('utf8');
   child.stderr.on('data', chunk=>lifecycleStderr+=chunk);
 }
 let editorPid=child.pid;
 const input=async request=>new Promise((resolve,reject)=>{const p=spawn('python3',[join(root,'tests/native/x11-input.py')],{env:process.env,stdio:['pipe','pipe','pipe']});let out='',err='';p.stdout.on('data',v=>out+=v);p.stderr.on('data',v=>err+=v);p.on('error',reject);p.on('close',code=>code?reject(Error(err)):resolve(JSON.parse(out)));p.stdin.end(JSON.stringify({pid:editorPid,...request}));});
 const migratingAuthored = authoredEdits && process.env.DESEGNOS_QA_DOCUMENT_CUTOVER === '1';
 const bytesBeforeMigration = migratingAuthored ? await readFile(workflowPath) : null;
 const shot=async name=>exec('python3',['-c',"import os,sys; from PIL import ImageGrab; ImageGrab.grab(xdisplay=os.environ['DISPLAY']).save(sys.argv[1])",join(folder,name+'.png')]);
 try{
  let state;
  const deadline = Date.now()+30000;
  while (!state && Date.now()<deadline) {
    assert.equal(child.exitCode,null,'Editor exited during startup');
    try {
      if (process.env.GPUI_EDITOR_WRAPPER==='1') {
        const command = (await readFile(`/proc/${child.pid}/comm`,'utf8')).trim();
        if (command === 'desegnos-gpui') editorPid=child.pid; // POSIX launcher exec.
        else {
          const children = (await readFile(`/proc/${child.pid}/task/${child.pid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean);
          if (!children.length) throw Error('Waiting for editor child');
          editorPid=Number(children[0]); // Also support old launcher builds for before/after probes.
        }
      }
      state=await input({action:'inspect'});
    } catch { await delay(200); }
  }
  assert.ok(state,'Editor did not open a native window');await delay(1500);await shot('home-before-input');
  async function descendants(pid) {
    const all = [], pending = [pid];
    while (pending.length) {
      const n = pending.shift();
      try {
        const exe = (await readFile(`/proc/${n}/comm`,'utf8')).trim();
        const status = await readFile(`/proc/${n}/status`,'utf8');
        const rssKib = Number(status.match(/^VmRSS:\s+(\d+)/m)?.[1] ?? 0);
        all.push({pid:n,exe,rssKib});
        pending.push(...(await readFile(`/proc/${n}/task/${n}/children`,'utf8')).trim().split(/\s+/).filter(Boolean).map(Number));
      } catch {}
    }
    return all;
  }
  if (osr) {
    const processes = await descendants(editorPid);
    assert.ok(!processes.some(p=>p.exe.startsWith('desegnos-cef')), 'The Start screen must not start CEF');
    const rss = processes.reduce((sum,p)=>sum+p.rssKib,0)/1024;
    assert.ok(rss < 512, `Unloaded editor and backend used ${rss.toFixed(1)} MiB`);
    console.log(`OSR empty editor plus backend RSS: ${rss.toFixed(1)} MiB`);
  }
  const {x,y,width,height}=state.window;const click=(dx,dy)=>input({action:'click',point:{x:x+dx,y:y+dy}});const key=(key,modifiers=[])=>input({action:'key',key:key.length===1?key.toUpperCase():key,modifiers});
  if (keyboardHome) {
   await verifyHomeKeyboard({folder,input,shot,key,window:state.window});
   await input({action:'close'});
   assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Home test did not close')})]),0);
  } else if (lifecycle) {
   await verifyCefLifecycle({folder,child,editorPid,input,shot,key,window:state.window,stderr:()=>lifecycleStderr});
  } else {
  const panScale = panAppearance || cropFixture ? Number(process.env.GPUI_X11_SCALE_FACTOR) || 1 : 1;
  if (authoredOpacity || importTint) {
    const fixture = importTint ? importTintFixture : authoredOpacityFixture;
    const name = phrase(await words(join(folder,'home-before-input.png'),{left:x,top:y,right:x+width,bottom:y+height}),fixture.name);
    assert.ok(name,`Recent Projects shows ${fixture.name}`);
    await input({action:'click',point:{x:name.left+name.width/2,y:name.top+name.height/2}});
  } else if (cropFixture) {
    const {stdout} = await exec('tesseract',[join(folder,'home-before-input.png'),'stdout','--psm','11','tsv']);
    const title=stdout.split('\n').map(row=>row.split('\t')).find(c=>c[11]==='Native-density');
    assert.ok(title,'The tall fixture must appear in Recent Projects');
    await input({action:'click',point:{x:Number(title[6])+Math.round(Number(title[8])/2),y:Number(title[7])+Math.round(Number(title[9])/2)}});
  } else if (codePane || floatingPanel || workflows || authoredEdits || authoredGroupDrag || composer || guideFixture || hugPicture || eyedropper || propertySliders || photoFilters || boundaryBackground || layerStack || dragPick || smartSpacing || typography || richInline || deepSelection || sideResize || passiveDrag || previewFrame) {
    const label = photoFilters ? filterFixture.name : typography ? typographyFixture.name : richInline ? richInlineFixture.name : deepSelection ? deepSelectionFixture.name : smartSpacing ? smartSpacingFixture.name : propertySliders ? propertySlidersFixture.name : boundaryBackground ? boundaryBackgroundFixture.name : previewFrame ? previewFrameFixture.name : passiveDrag ? passiveDragFixture.name : sideResize ? sideResizeFixture.name : dragPick ? dragPickFixture.name : layerStack ? layerStackFixture.name : eyedropper ? eyedropperFixture.name : composer ? composerProjectName : authoredGroupDrag ? 'Authored group fixture' : hugPicture ? logoProjectName : guideFixture ? 'Ruler Guides Fixture' : workflows || authoredEdits ? 'Workflow fixture' : codePane ? 'Code pane fixture' : 'Floating panel fixture';
    const untilPainted = Date.now() + 12000;
    let recent;
    do {
      await shot('home-before-input');
      const seen = await words(join(folder,'home-before-input.png'),{
        left:x,top:y,right:x+width,bottom:y+height,
      });
      recent = phrase(seen,label);
      if (!recent) await delay(250);
    } while (!recent && Date.now() < untilPainted);
    assert.ok(recent,`Recent Projects shows ${label}`);
    await input({action:'click',point:{x:recent.left+recent.width/2,y:recent.top+recent.height/2}});
  } else {
    await (styledCanvas || nudge || reopenAppearance ? click(300*panScale,392*panScale) : click(567,190));
  }
  await delay(1200);
  await shot('website-editor');
  const canvasPixel = async point => JSON.parse((await exec('python3', ['-c',
    'import json, os, sys; from PIL import ImageGrab; print(json.dumps(ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).getpixel(tuple(map(int, sys.argv[1:])))))',
    String(point.x), String(point.y)])).stdout);
  const waitForCanvasPixel = async (point, expected, message, timeout = 2500, tolerance = 0) => {
    const deadline = Date.now() + timeout;
    let pixel;
    do {
      pixel = await canvasPixel(point);
      if (pixel.every((channel, i) => Math.abs(channel - expected[i]) <= tolerance)) return;
      await delay(80);
    } while (Date.now() < deadline);
    assert.deepEqual(pixel, expected, message);
  };
  const ink = process.env.GPUI_EDITOR_THEME==='dark' ? [48,95,149] : [224,61,49];
  // Derive the artwork geometry from GPUI's actual pixels. An X11 child
  // could move without presenting a frame, and CEF must not create one.
  const canvasX = Math.round(x+75*panScale), canvasRight = Math.round(x+width-270*panScale);
  const pixelBounds = async (colors, {left=canvasX,top=y+64,right=canvasRight,bottom=y+height-24,tolerance=0}={}) =>
    JSON.parse((await exec('python3',['-c',`
import json, os, sys
from PIL import Image, ImageChops, ImageGrab
l,t,r,b=map(int,sys.argv[1:5])
rgb=ImageGrab.grab(bbox=(l,t,r,b),xdisplay=os.environ["DISPLAY"]).convert("RGB")
bounds=[]
tolerance=int(sys.argv[6])
for color in json.loads(sys.argv[5]):
    r,g,b=ImageChops.difference(rgb, Image.new("RGB",rgb.size,tuple(color))).split()
    rect=ImageChops.lighter(ImageChops.lighter(r,g),b).point(lambda v: 255 if v <= tolerance else 0).getbbox()
    bounds.append(dict(x=l+rect[0],y=t+rect[1],width=rect[2]-rect[0],height=rect[3]-rect[1]) if rect else None)
print(json.dumps(bounds))
`,...([left,top,right,bottom,JSON.stringify(colors),tolerance].map(String))])).stdout);
  const visibleArtboard = async (color=ink, options) => {
    const deadline=Date.now()+5000;
    let rect;
    do {
      [rect]=await pixelBounds([color],options);
      if (rect && rect.width>=10 && rect.height>=10) return rect;
      await delay(80);
    } while (Date.now()<deadline);
    assert.fail(`Expected live artboard pixels of RGB ${color}; last bounds ${JSON.stringify(rect)}`);
  };
  const cefBrowser = async expected => {
    const deadline=Date.now()+4000;
    let workers;
    do {
      workers=(await descendants(editorPid)).filter(p=>p.exe.startsWith('desegnos-cef'));
      if (workers.length && (expected===undefined || workers[0].pid===expected)) break;
      await delay(85);
    } while (Date.now()<deadline);
    assert.ok(workers.length,'The live OSR canvas must have a CEF worker');
    if (expected!==undefined) assert.equal(workers[0].pid,expected,'The same live CEF worker must survive this input');
    assert.equal((await input({action:'inspect'})).children.length,0,'Live CEF must remain composited in GPUI, without an X11 child');
    return workers[0].pid;
  };
  // Shapes store #d9d9d9; on the X11 OSR canvas the opaque interior has
  // measured #d7d7d7. Keep the 2-level budget specific to that fill.
  const defaultRectangle = [217,217,217];
  const waitForDefaultRectangle = (point,message) =>
    waitForCanvasPixel(point,defaultRectangle,message,2500,2);
  const withPendingEdit=async run=>{
    const services = [];
    for (const {pid} of await descendants(editorPid)) {
      const args=(await readFile(`/proc/${pid}/cmdline`,'utf8').catch(()=> '')).split('\0');
      if (pid!==editorPid && args.includes('--gpui-backend')) services.push({pid});
    }
    assert.equal(services.length,1,'Find the synthetic editor’s backend only');
    const backendPid=services[0].pid;
    const backendArgs=(await readFile(`/proc/${backendPid}/cmdline`,'utf8')).split('\0');
    assert.ok(backendArgs.includes('--gpui-backend'),'Only the owned backend can be paused');
    // Keep the real native command pending while checking GPUI and CEF.
    process.kill(backendPid,'SIGSTOP');
    try { return await run(); }
    finally { process.kill(backendPid,'SIGCONT'); }
  };
  if (floatingPanel) {
    await verifyFloatingPanel({folder,input,shot,key,window:state.window,requests:floatingFixture.requests});
  } else if (boundaryBackground) {
    await verifyBoundaryBackground({folder,input,shot,key,window:state.window,
      visibleArtboard,pixelBounds,canvasPixel,waitForCanvasPixel,cefBrowser});
  } else if (authoredOpacity) {
    await verifyAuthoredOpacity({folder,input,shot,key,window:state.window,
      visibleArtboard,waitForCanvasPixel,cefBrowser});
  } else if (importTint) {
    await verifyImportTint({folder,input,shot,key,window:state.window,documentOnly:documentImportTint,
      visibleArtboard,waitForCanvasPixel,cefBrowser});
  } else if (eyedropper) {
    await verifyEyedropper({folder,path:eyedropperPath,input,shot,key,window:state.window,
      visibleArtboard,waitForCanvasPixel,cefBrowser});
  } else if (photoFilters) {
    await (playRuntime?verifyPlayRuntime:slideTransitions?verifySlideTransitions:scrollSection?verifyScrollSection:colourModes?verifyColourModes:scrollEntrance?verifyScrollEntrance:canonicalShortcuts?verifyCanonicalShortcuts:stackReorder?verifyStackReorder:overlayActions?verifyOverlayActions:pointsModifier?verifyVectorPoints:booleanModifier?verifyVectorBoolean:parametricModifier?verifyParametricShapes:iconModifier?verifyUIIcons:strokeModifier?verifyStrokeGeometry:maskModifier?verifyMaskModifier:fillOverlays?verifyFillOverlays:verifyPhotoFilters)({folder,path:photoFiltersPath,input,shot,key,window:state.window,pixelBounds,cefBrowser,canvasPixel,waitForCanvasPixel,
      withPendingEdit:colourModes&&process.env.DESEGNOS_OUT_OF_PROCESS_BACKEND!=='1'?(async run=>run()):withPendingEdit});
  } else if (propertySliders) {
    await verifyPropertySliders({folder,path:propertySlidersPath,input,shot,key,window:state.window,visibleArtboard,withPendingEdit});
  } else if (sideResize) {
    await verifySideResize({folder,path:sideResizePath,input,shot,key,window:state.window,pixelBounds,
      guidePriority:process.env.GPUI_EDITOR_GUIDE_PRIORITY==='1'});
  } else if (keyboardControls) {
    await verifyKeyboardControls({folder,path:typographyPath,input,shot,key,window:state.window,visibleArtboard,cefBrowser});
  } else if (keyboardPen) {
    await verifyKeyboardPen({path:typographyPath,input,shot,key,visibleArtboard,cefBrowser});
  } else if (crashNotice) {
    await verifyCrashNotice({folder,input,shot,window:state.window,visibleArtboard,cefBrowser,fixture:crashFixture});
  } else if (typography) {
    await verifyTypography({folder,path:typographyPath,input,shot,key,window:state.window,visibleArtboard,pixelBounds,cefBrowser});
  } else if (richInline) {
    await verifyRichInline({folder,path:richInlinePath,input,shot,key,window:state.window,visibleArtboard,pixelBounds,cefBrowser});
  } else if (deepSelection) {
    await verifyDeepSelection({folder,path:deepSelectionPath,input,shot,key,window:state.window,pixelBounds,visibleArtboard,cefBrowser});
  } else if (smartSpacing) {
    await verifySmartSpacing({path:smartSpacingPath,input,shot,key,pixelBounds,visibleArtboard,cefBrowser});
  } else if (dragPick) {
    await verifyDragPick({input,shot,key,window:state.window,visibleArtboard,pixelBounds,canvasPixel,cefBrowser});
  } else if (passiveDrag) {
    await verifyPassiveDrag({folder,path:passiveDragPath,input,shot,key,window:state.window,
      visibleArtboard,pixelBounds,waitForCanvasPixel,cefBrowser});
  } else if (previewFrame) {
    await verifyPreviewFrame({folder,input,shot,key,window:state.window,pixelBounds});
  } else if (layerStack) {
    await verifyLayerStack({documentOnly:documentLayerStack,folder,path:layerStackPath,input,shot,key,window:state.window,
      visibleArtboard,waitForCanvasPixel,cefBrowser});
  } else if (widthPreview) {
    const desktop = [66,66,87], phone = [146,85,161];
    const original = await visibleArtboard(desktop);
    const worker = await cefBrowser();
    await input({action:'click',point:{x:original.x+45,y:original.y+55}});
    await delay(260);
    await click(width-230,260);
    const narrow = await visibleArtboard(phone);
    await cefBrowser(worker);
    const point = {x:narrow.x+Math.round(narrow.width/2),y:narrow.y+Math.round(narrow.height/2)};
    await input({action:'move',point});
    await delay(225);
    assert.deepEqual(await canvasPixel(point),phone,'Responsive preview must not deliver editing pointer events to the page');
    await shot('width-preview-authored-phone');
    await key('Escape');
    await visibleArtboard(desktop);
    await cefBrowser(worker);
    assert.equal((await input({action:'inspect'})).window.title,'Width preview fixture — Desegnos');
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Width preview changed the project')})]),0);
    console.log('The Width slider rendered actual authored Phone CSS at a narrow browser viewport without changing the project; Escape restored Desktop.');
  } else if (composer) {
    await (selectedRequests ? verifySelectedRequestDrafts : verifyRequestComposer)({folder,path:join(folder,'projects','composer.desegnos'),project:composerProject,input,shot,key,window:state.window,pixelBounds,provider:floatingFixture});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Request composer fixture cannot close')})]),0);
  } else if (hugPicture) {
    await cefBrowser();
    await verifyHugPicture({input,shot,key,window:state.window,folder,path:hugPath,pixelBounds});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Hug picture fixture cannot close')})]),0);
  } else if (dormantFixture) {
    assert.deepEqual(await readFile(workflowPath),await readFile(join(folder,'before-normal-open.desegnos')));
    const layerRows=async count=>{
      const deadline=Date.now()+4500;
      let rows;
      do {
        await shot('dormant-layers');
        rows=(await words(join(folder,'dormant-layers.png'),{
          left:x+width-275,top:y+100,right:x+width,bottom:y+height
        })).filter(word=>word.text.toLowerCase()==='recoveredbadge');
        if(rows.length===count) return rows;
        await delay(100);
      }while(Date.now()<deadline);
      assert.equal(rows.length,count,'Recovered root count in Layers');
    };
    let [layer]=await layerRows(1);
    const keep=[197,61,78], recovered=[39,195,135];
    const before=await visibleArtboard(keep);
    assert.equal((await pixelBounds([recovered]))[0],null,'Recovered artwork must not paint before Show');
    if(process.env.GPUI_TEST_DORMANT_CLIPBOARD==='1'){
      const selectSource=async()=>{
        let row=layer;
        if(dormantParent){
          await shot('dormant-container');
          row=(await words(join(folder,'dormant-container.png'),{
            left:x+width-275,top:y+100,right:x+width,bottom:y+height
          })).find(word=>word.text.toLowerCase()==='recoveredframe');
          assert.ok(row,'The recovered child must be visible below its real Layers container');
        }
        await input({action:'click',point:{x:row.left+15,y:row.top+row.height/2}});
      };
      await selectSource();
      await key('d',['Control']);
      await layerRows(2);
      assert.equal((await pixelBounds([recovered]))[0],null,'Duplicate must also remain hidden');
      await key('z',['Control']);
      [layer]=await layerRows(1);
      await selectSource();
      await key('c',['Control']);
      await key('v',['Control']);
      await layerRows(2);
      assert.equal((await pixelBounds([recovered]))[0],null,'Paste must not mount a recovered layer');
      await key('z',['Control']);
      [layer]=await layerRows(1);
    }
    await input({action:'click',point:{x:x+width-27,y:layer.top+layer.height/2}});
    const restored=await visibleArtboard(recovered);
    assert.ok(restored.x>before.x && restored.y>before.y && restored.width>=25 && restored.height>=20);
    assert.deepEqual((await pixelBounds([keep]))[0],before,'Restoring must not restyle or move existing artwork');
    // Redo selects the restored layer, so its fill swatch can appear
    // before the artwork frame. Sample the measured art region only.
    const crop={left:restored.x-4,top:restored.y-4,
      right:restored.x+restored.width+4,bottom:restored.y+restored.height+4};
    const waitHidden=async()=>{
      const deadline=Date.now()+4200;
      do {
        if(!(await pixelBounds([recovered],crop))[0]) return;
        await delay(100);
      }while(Date.now()<deadline);
      assert.fail('One Undo must hide the recovered artwork again');
    };
    await key('z',['Control']);
    await waitHidden();
    await key('z',['Control','Shift']);
    await visibleArtboard(recovered,crop);
    // Deselect again: blue selection handles cover up to two pixels of
    // the otherwise unchanged painted outline at fractional canvas zoom.
    await input({action:'click',point:{x:restored.x+restored.width+36,y:restored.y+restored.height+35}});
    await delay(300);
    assert.deepEqual(await visibleArtboard(recovered,crop),restored,'Redo must restore the exact same paint');
    await key('z',['Control']);
    await waitHidden();
    await key('s',['Control']);
    await delay(500);
    await input({action:'close'});
    assert.equal(await childExit(child),0);
    const {stdout}=await exec('python3',['-c',`
import json,sqlite3,sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
manifest=json.loads(db.execute("select versions.manifest from versions join branches on branches.head=versions.id where branches.name='Main'").fetchone()[0])
def part(key): return db.execute('select bytes from blobs where hash=?',(manifest[key],)).fetchone()[0].decode()
m=json.loads(part('layout-documents'))
layout,archive=next(iter(m['dormantLayers'].items()))
print(json.dumps(dict(archive=archive, html=part('code/'+layout+'/index.html'))))
`,workflowPath]);
    const saved=JSON.parse(stdout);
    assert.ok(saved.archive[dormantFixture.id].html.includes('RecoveredBadge'));
    assert.equal(saved.archive[dormantFixture.id].parent??null,dormantParent);
    assert.ok(!saved.html.includes(dormantFixture.id));
    console.log('A real legacy hidden badge survived Open without rewriting the file, restored from Layers, responded to Undo/Redo, and saved again without entering live HTML.');
  } else if (authoredGroupDrag) {
    if(process.env.GPUI_TEST_LEGACY_PAINTED_GROUP==='1'){
      assert.deepEqual(await readFile(workflowPath),await readFile(join(folder,'before-normal-open.desegnos')),
        'Normal Open must not rewrite the legacy group fixture before an explicit Save');
    }
    await verifyAuthoredGroupDrag({input,shot,key,pixelBounds,withPendingEdit});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Authored group fixture cannot close')})]),0);
    if(process.env.GPUI_TEST_FLAT_EDITOR_GROUP==='1'){
      const {stdout}=await exec('python3',['-c',`
import json,sqlite3,sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
manifest=json.loads(db.execute("select versions.manifest from versions join branches on branches.head=versions.id where branches.name='Main'").fetchone()[0])
def part(name):
 return db.execute('select bytes from blobs where hash=?',(manifest[name],)).fetchone()[0]
index=json.loads(part('layout-documents'))
layout,groups=next(iter(index['logicalGroups'].items()))
texts={name:part('code/'+layout+'/'+name).decode() for name in ['index.html','styles.css','script.js']}
print(json.dumps(dict(groups=groups,texts=texts)))
`,workflowPath]);
      const saved=JSON.parse(stdout);
      const painted=process.env.GPUI_TEST_PAINTED_EDITOR_GROUP==='1';
      const paintedCode=process.env.GPUI_TEST_GROUP_RIGHT_ANCHOR==='1' ? authoredRightAnchoredGroupCode : authoredPaintedGroupCode;
      const source=painted ? paintedCode : nestedLogicalCode;
      const originals=painted ? paintedGroupMembers : flatGroupMembers;
      const expectedGroups=nestedLogicalGroup ? {
        [authoredGroup.id]:[nestedLogicalGroup,originals[1]], [nestedLogicalGroup]:[originals[0]],
      } : {[authoredGroup.id]:originals};
      const paintRoots=id=>saved.groups[id] ? saved.groups[id].flatMap(paintRoots) : [id];
      const placements=group=>painted ? [group,...paintRoots(group)] : paintRoots(group);
      assert.deepEqual(saved.groups[authoredGroup.id],expectedGroups[authoredGroup.id]);
      assert.ok(saved.texts['styles.css'].startsWith(source.css));
      if(process.env.GPUI_TEST_GROUP_CLIPBOARD==='1'){
        const newGroups=Object.keys(saved.groups).filter(id=>!(id in expectedGroups));
        assert.equal(newGroups.length,Object.keys(expectedGroups).length,'Duplicate must retain every nested group');
        const members=new Set(Object.values(saved.groups).flat());
        const copiedRoots=newGroups.filter(id=>!members.has(id));
        assert.equal(copiedRoots.length,1,'Duplicate must save one independent logical root');
        const [copy]=copiedRoots;
        assert.equal(paintRoots(copy).length,originals.length);
        assert.ok(paintRoots(copy).every(id=>!originals.includes(id)));
        assert.ok(saved.texts['index.html'].includes(copy));
        assert.ok(saved.texts['script.js'].includes("document.body.dataset.fixtureChildren=document.querySelector('main').children.length;"));
        assert.ok(saved.texts['script.js'].includes("document.querySelector('#grouped-art')?.addEventListener('click',()=>{document.querySelector('#label').dataset.touched='yes';});"));
        assert.match(saved.texts['script.js'],/querySelector\("#label-[a-f0-9]+\"\)/);
        for(const member of [...placements(authoredGroup.id),...placements(copy)]){
          assert.ok(saved.texts['styles.css'].includes(`/* desegnos-position:${member} */`));
        }
        console.log('Copy, Cut, Undo and Duplicate preserved both physical members; the saved duplicate has its own IDs and listener.');
      }else{
        assert.deepEqual(saved.groups,expectedGroups);
        if(process.env.GPUI_TEST_LEGACY_PAINTED_GROUP==='1'){
          const body=html=>html.match(/<body>[\s\S]*?<\/body>/)?.[0];
          assert.equal(body(saved.texts['index.html']),
            body(source.html).replace('id="label"', 'id="label" data-d-kind="box" data-d-name="Screenshot label"'),
            'Migration may add editor metadata and a generated head, not change authored body ancestry');
        }else{
          assert.equal(saved.texts['index.html'],source.html);
        }
        assert.equal(saved.texts['script.js'],source.js);
        for(const member of placements(authoredGroup.id)){
          assert.ok(saved.texts['styles.css'].includes(`/* desegnos-position:${member} */`));
        }
        console.log('Group memberships and both member placements saved; authored HTML and script stayed unchanged.');
      }
    }
  } else if (authoredEdits) {
    if (migratingAuthored) {
      await visibleArtboard([229,27,169]);
      assert.ok((await readFile(workflowPath)).equals(bytesBeforeMigration),
        'Ordinary Open and initial paint must leave the old file byte-identical before Save');
    }
    const sourceInsertion=migratingAuthored && process.env.GPUI_TEST_SOURCE_INSERT_ORDER==='1';
    await verifyAuthoredCanvas({input,shot,key,pixelBounds,withPendingEdit,waitForCanvasPixel,sourceInsertion});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Authored edit fixture cannot close')})]),0);
    if (process.env.GPUI_TEST_STALE_ARTBOARD_PICK==='1') {
      const trace=await readFile(join(folder,'editor.log'),'utf8');
      assert.match(trace,/desegnos-cef-pick-stale \d+ wanted=\d+ actual=Some\(\d+\)/,
        'The pending-edit probe must exercise the stale CEF reply fence');
    }
    await verifySavedAuthoredEdits({binary:join(root,'target/debug/desegnos'),path:workflowPath,folder,
      canonical:migratingAuthored,sourceInsertion});
  } else if (workflows) {
    await verifyWorkflows({folder,path:workflowPath,project:workflowProject,input,shot,key,window:state.window,pixelBounds});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Saved workflow fixture cannot close')})]),0);
  } else if (codeCleanupFind) {
    await verifyCodeCleanupFind({folder,path:join(folder,'projects','code-pane.desegnos'),input,shot,key,window:state.window,pixelBounds,cefBrowser});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Code cleanup/find fixture cannot close')})]),0);
  } else if (codeAssist) {
    await verifyCodeAssist({folder,path:join(folder,'projects','code-pane.desegnos'),input,shot,key,window:state.window,pixelBounds});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Applied Code assistance fixture cannot close')})]),0);
  } else if (codePane) {
    const {desktopDraft,phoneJs,phoneCss}=await verifyCodePane({folder,input,shot,key,window:state.window});
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{
      throw Error('Saving all Code drafts should allow the editor to close')
    })]),0);
    const reopened=spawn(join(root,'target/debug/desegnos'),['--gpui-backend'],{stdio:['pipe','pipe','inherit']});
    const lines=createInterface({input:reopened.stdout});
    try {
      const replies=lines[Symbol.asyncIterator]();
      reopened.stdin.write(JSON.stringify({id:1,command:'open_recent_project',
        args:{path:join(folder,'projects','code-pane.desegnos')}})+'\n');
      let reply;
      do { reply=JSON.parse((await replies.next()).value); } while(reply.id!==1);
      assert.equal(reply.error,undefined);
      const layouts=reply.value.project.pages[0].sizes;
      assert.equal(layouts.find(layout=>layout.label==='Desktop').code.js,desktopDraft);
      const phone=layouts.find(layout=>layout.label==='Phone');
      assert.equal(phone.code.js,phoneJs);
      assert.ok(phone.code.css.includes(phoneCss));
      console.log('Reopened saved project with all Code drafts from Desktop and Phone.');
    } finally {
      lines.close();
      reopened.stdin.end(JSON.stringify({id:2,command:'__quit'})+'\n');
      await childExit(reopened);
    }
  } else if (reopenAppearance) {
    const checkPreviewArtwork = async (mode, color) => {
      await key('Return',['Control']);
      let browser;
      const deadline = Date.now()+7000;
      while (Date.now()<deadline) {
        [browser] = (await input({action:'inspect'})).children;
        if (browser) break;
        await delay(100);
      }
      assert.ok(browser, 'Preview must open its own browser surface');
      // Sample only inside WebKit, not the matching artwork on the CEF
      // canvas behind it. The editor can be the opposite theme to the page.
      try {
        await visibleArtboard(color, {left:browser.x+2,top:browser.y+2,
          right:browser.x+browser.width-2,bottom:browser.y+browser.height-2,tolerance:3});
      } finally {
        await shot(`preview-appearance-${mode}`);
      }
      await key('Escape');
      const closed = Date.now()+4000;
      while ((await input({action:'inspect'})).children.length && Date.now()<closed) await delay(80);
      assert.equal((await input({action:'inspect'})).children.length,0,'Escape must close Preview');
    };
    const verify = async mode => {
      assert.match((await input({action:'inspect'})).window.title,new RegExp(`Saved ${mode} page`));
      const color = mode==='dark'?[37,209,129]:[245,158,11];
      const first=await visibleArtboard(color);
      const regions=JSON.parse((await exec('python3',['-c',`
import itertools, json, os, sys
from PIL import ImageGrab
left,right,y=map(int,sys.argv[1:4])
rgb=tuple(map(int,sys.argv[4:]))
row=ImageGrab.grab(bbox=(left,y,right,y+1),xdisplay=os.environ["DISPLAY"]).convert("RGB")
print(json.dumps([len(list(run)) for visible,run in itertools.groupby(v==rgb for v in row.getdata()) if visible]))
`,...([canvasX,canvasRight,first.y+Math.round(first.height/3),...color].map(String))])).stdout);
      // Desktop and Tablet start together; the authored color must have
      // a distinct painted region on both, rather than just the active view.
      assert.ok(regions.filter(width=>width>=8).length>=2,
        `Two distinct layout SVGs must retain the saved ${mode} appearance: ${JSON.stringify(regions)}`);
      await checkPreviewArtwork(mode,color);
      return cefBrowser();
    };
    let worker=await verify('dark');
    for (const mode of ['light','dark']) {
      await input({action:'move',point:{x:x+width-120,y:y+200}});
      await key('n',['Control']);
      const deadline=Date.now()+4500;
      const active=async()=> (await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef'));
      while (Date.now()<deadline && await active()) await delay(80);
      assert.ok(!(await active()),'Returning to Home before reopen must stop the old CEF worker');
      assert.equal((await input({action:'inspect'})).window.title,'Desegnos');
      await shot(`home-before-${mode}`);
      await click(300,mode==='dark'?392:438);
      await delay(800);
      const reopened=await verify(mode);
      assert.notEqual(reopened,worker,'Reopening a project must start a fresh owned CEF worker');
      worker=reopened;
    }
    console.log('Embedded SVGs matched the saved dark and light appearance on both canvas and Preview');
  } else if (guideFixture) {
    const at = (dx,dy) => ({x:x+dx,y:y+dy});
    const corner = at(10,54), target = at(425,345);
    const guideAxes = async (point) => JSON.parse((await exec('python3',['-c',`
import json, os, sys
from PIL import ImageGrab
x, y = map(int, sys.argv[1:])
image = ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
def blue(px, py):
    r, g, b = image.getpixel((px, py))
    return b - r > 55 and g - r > 40
print(json.dumps([
    any(all(blue(x+d, y+n) for n in range(30, 50)) for d in range(-2, 3)),
    any(all(blue(x+n, y+d) for n in range(30, 50)) for d in range(-2, 3)),
]))
`,String(point.x),String(point.y)])).stdout);
    assert.deepEqual(await guideAxes(target), [false,false]);
    const drag = input({action:'drag',from:corner,to:target,hold:1750});
    try {
      await delay(500);
      assert.deepEqual(await guideAxes(target), [true,true], 'Both guides must follow the corner drag');
      await shot('guides-dragging');
    } finally {
      await drag;
    }
    await delay(300);
    assert.deepEqual(await guideAxes(target), [true,true], 'Both guides must remain at the drop point');
    await shot('guides-released');
    const labelChanges = JSON.parse((await exec('python3',['-c',`
import json, sys
from PIL import Image, ImageChops
dragging, released = [Image.open(path).convert('RGB') for path in sys.argv[1:3]]
x, y, right, top = map(int, sys.argv[3:])
changed = ImageChops.difference(dragging, released)
regions = [(x + 2, top + 68, x + 100, top + 92), (right - 390, y - 18, right - 264, y - 2)]
print(json.dumps([sum(pixel != (0, 0, 0) for pixel in changed.crop(region).getdata()) for region in regions]))
`,join(folder,'guides-dragging.png'),join(folder,'guides-released.png'),
      String(target.x),String(target.y),String(x+width),String(y)])).stdout);
    assert.ok(labelChanges.every(changed => changed > 12), 'Both guide labels must disappear on release');

    await input({action:'click',point:corner,button:3});
    await delay(250);
    assert.deepEqual(await guideAxes(target), [false,false], 'Right-clicking the corner must clear the guides');

    for (const [from, grip, expected] of [
      [at(425,54),at(10,345),[false,true]],
      [at(10,345),at(425,54),[true,false]],
    ]) {
      await input({action:'drag',from,to:target});
      await delay(250);
      assert.deepEqual(await guideAxes(target), expected, 'Each ruler must still create a single guide');
      await input({action:'drag',from:grip,to:from});
      await delay(250);
      assert.deepEqual(await guideAxes(target), [false,false], 'Returning a guide to its ruler must remove it');
    }
    await input({action:'drag',from:corner,to:target});
    await delay(300);
    await key('z',['Control']);
    await delay(300);
    assert.deepEqual(await guideAxes(target), [false,false], 'One Undo removes both guides of a corner gesture');
    await key('z',['Control','Shift']);
    await delay(300);
    assert.deepEqual(await guideAxes(target), [true,true], 'Redo restores both guides');
    const movedGuidePoint={x:target.x,y:target.y+42};
    await input({action:'drag',
      from:{x:corner.x,y:target.y},
      to:{x:target.x+45,y:movedGuidePoint.y}});
    await delay(250);
    assert.deepEqual(await guideAxes(target), [true,false], 'Moving the horizontal guide leaves the vertical guide alone');
    assert.deepEqual(await guideAxes(movedGuidePoint), [true,true]);
    await key('s',['Control']);
    const savedGuides = async () => JSON.parse((await exec('python3',['-c',`
import json, sqlite3, sys
with sqlite3.connect('file:'+sys.argv[1]+'?mode=ro', uri=True) as db:
    manifest = json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id where h.branch='Main'").fetchone()[0])
    part = manifest.get("ruler-guides")
    print(db.execute("select bytes from blobs where hash=?", (part,)).fetchone()[0].decode() if part else "[]")
`,guidePath])).stdout);
    const deadline=Date.now()+5000;
    let stored;
    do {
      stored=await savedGuides();
      if (stored.length===2) break;
      await delay(120);
    } while (Date.now()<deadline);
    assert.equal(stored.length,2,'Save must put both guides on the saved file head');
    assert.deepEqual(stored.map(g=>g.horizontal).sort(),[false,true]);
    assert.ok(stored.every(g=>Number.isFinite(g.position)));

    const visit=async(name)=>{
      await key('n',['Control']);
      const untilHome=Date.now()+5000;
      let entry;
      do {
        await shot('guides-recent');
        entry=phrase(await words(join(folder,'guides-recent.png'),{
          left:x,top:y,right:x+width,bottom:y+height,
        }),name);
        if (!entry) await delay(160);
      } while (!entry&&Date.now()<untilHome);
      assert.ok(entry,'Recent project appears: '+name);
      await input({action:'click',point:{x:entry.left+entry.width/2,y:entry.top+entry.height/2}});
      await delay(700);
      assert.equal((await input({action:'inspect'})).window.title,name+' — Desegnos');
    };
    await visit('No Guides Fixture');
    assert.deepEqual(await guideAxes(movedGuidePoint),[false,false],'Guides must not leak into another project');
    await visit('Ruler Guides Fixture');
    assert.deepEqual(await guideAxes(movedGuidePoint),[true,true],'Returning to the project restores the moved guides');
    await input({action:'close'});
    assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Saved guide fixture cannot close')})]),0);
    assert.deepEqual(await savedGuides(),stored,'Closing does not discard saved guides');
    console.log('Guide placement, removal, one-step Undo/Redo, saved file head, and project isolation passed');
  } else if (cropFixture) {
    const dpr = Number(process.env.GPUI_X11_SCALE_FACTOR);
    const scan = async(name, around, z, beforePick) => {
      await shot(name);
      return JSON.parse((await exec('python3',['-c',`
import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert("RGB")
ax,ay,density=map(float,sys.argv[2:5])
reference=json.loads(sys.argv[5])
if ax:
    region=(max(0,int(ax-200)),max(0,int(ay-270)),min(im.width,int(ax+310)),min(im.height,int(ay+170)))
else:
    region=(170,99,im.width-350,im.height-30)
crop=im.crop(region); pixels=crop.load()
def hits(colors):
    pts=[(x+region[0],y+region[1]) for y in range(crop.height) for x in range(crop.width) if pixels[x,y] in colors]
    return pts
left=set(hits({(244,105,50),(31,208,239)}))
groups=[]
while left:
    component=[left.pop()]
    for x,y in component:
        for point in ((x-1,y),(x+1,y),(x,y-1),(x,y+1)):
            if point in left: left.remove(point); component.append(point)
    if len(component)>30:
        xs,ys=zip(*component)
        groups.append([min(xs),min(ys),max(xs),max(ys)])
rect=min(groups) if groups else None
live=[bool(hits({color})) for color in [(17,221,136),(170,17,255)]] if ax else []
transitions=0
glyph_edges=0
blue=[False,False]
if density and rect:
    l,t,r,b=rect
    pattern=[im.getpixel((x,round(t-16*density))) for x in range(round(l-6*density)+3,round(l+26*density)-3)]
    transitions=sum((u==(255,255,255) and v==(16,16,16)) or (u==(16,16,16) and v==(255,255,255)) for u,v in zip(pattern,pattern[1:]))
    # Probe true font glyphs at a tiny CSS size. At a full 6 physical
    # pixels/CSS px they have distinct bright stems and dark separators;
    # magnifying the full-artboard overview cannot supply that detail.
    for y in range(round(t-27*density),round(t-22*density)):
        previous=None
        edges=0
        for x in range(round(l-6*density)+1,round(l+25*density)):
            channel=im.getpixel((x,y))[0]
            ink=channel>=245 if channel>=245 or channel<=12 else None
            if ink is not None:
                if previous and previous[0]!=ink and x-previous[1]<=3:
                    edges+=1
                previous=(ink,x)
        glyph_edges=max(glyph_edges,edges)
    sky=(13,153,255)
    l,t,r,b=reference or rect
    blue=[
      any(im.getpixel((x,round(t+(b-t)/4)))==sky for x in range(l-5,l+3)),
      any(im.getpixel((round(l+(r-l)/4),y))==sky for y in range(t-5,t+3)),
    ]
print(json.dumps(dict(rect=rect, live=live, transitions=transitions, glyphEdges=glyph_edges, outline=blue)))
`,join(folder,name+'.png'),String(around?.x??0),String(around?.y??0),String(z??0),JSON.stringify(beforePick??null)])).stdout);
    };
    let first;
    const ready=Date.now()+9000;
    do { first=await scan('crop-fit'); if(first.rect)break;await delay(150); } while(Date.now()<ready);
    assert.ok(first.rect,'The tall fixture must paint real CEF artwork');
    const [l,t,r,b]=first.rect;
    const anchor={x:Math.round((l+r)/2),y:Math.round((t+b)/2)};
    const fitted=(r-l+1)/(38*dpr);
    const count=Math.max(1,Math.round(Math.log(2/fitted)/.12)-1);
    const wheel=async(n,direction='up')=>{
      while(n>0){
        const batch=Math.min(20,n);
        await input({action:'wheel',point:anchor,count:batch,direction,modifiers:['Control']});
        n-=batch;
      }
    };
    const lastView=async()=> (await readFile(join(folder,'editor.log'),'utf8')).split('\n')
      .filter(s=>s.startsWith('desegnos-cef-view ')).map(s=>JSON.parse(s.slice('desegnos-cef-view '.length))).at(-1);
    const expectZoom=async(target, notches)=>{
      await wheel(notches);
      if (target===2) {
        await delay(650);
        const seen=await lastView();
        if (seen && (seen.zoom<1.82 || seen.zoom>2.18)) {
          await wheel(Math.max(1,Math.round(Math.abs(Math.log(target/seen.zoom))/.12)),seen.zoom>target?'down':'up');
        }
      }
      const waiting=Date.now()+7000;
      let view;
      do {
        view=await lastView();
        if (view&&!view.full && Math.abs(view.zoom-target)<(target===4?.001:.25)) break;
        await delay(120);
      } while(Date.now()<waiting);
      assert.ok(view&&!view.full, 'The tall page must use a viewport crop');
      assert.ok(Math.abs(view.zoom-target)<(target===4?.001:.25), JSON.stringify(view));
      assert.equal(view.scale,view.zoom,'The crop must preserve native zoom at 150% device scale');
      assert.equal(view.dpr,1.5);
      assert.ok(view.pixels[0]*view.pixels[1]<=3700000);
      await delay(750);
      console.log(`Cropped ${view.zoom.toFixed(2)}× at ${view.dpr} DPR: ${view.pixels.join('×')} physical pixels`);
      return view;
    };
    const acceptedPicks=async()=> (await readFile(join(folder,'editor.log'),'utf8')).split('\n')
      .flatMap((line,index,all)=> {
        if (line!==`desegnos-cef-pick ${cropFixture.id}`) return [];
        const reply=all[index-1]?.match(/^desegnos-cef-pick-reply \d+ \d+ true (\d+) (true|false)$/);
        return reply ? [{elapsed:Number(reply[1]),released:reply[2]==='true'}] : [];
      });
    for (const [target, notches] of [[2,count],[4,12]]) {
      const view=await expectZoom(target,notches);
      const at=await scan(`crop-${target}x`,anchor,view.zoom*dpr);
      assert.ok(at.rect, 'The sharp image must still show the crop target');
      assert.ok(Math.abs(at.rect[2]-at.rect[0]+1-38*view.zoom*dpr)<=5,`CSS artwork must remain aligned after crop: ${JSON.stringify(at.rect)}`);
      await input({action:'move',point:anchor});
      await waitForCanvasPixel(anchor,[31,208,239], 'Hover must map into the cropped CEF viewport',3500,2);
      const previousPicks=(await acceptedPicks()).length;
      await input({action:'click',point:anchor,pressMs:40});
      const deadline=Date.now()+1500;
      while (Date.now()<deadline && (await acceptedPicks()).length===previousPicks) await delay(30);
      const picks=await acceptedPicks();
      assert.equal(picks.length,previousPicks+1,
        'The delayed pick after release must select in CEF, not via the native fallback');
      assert.ok(picks.at(-1).elapsed>=80 && picks.at(-1).released,
        `CEF must resolve this stationary click after release and the old 40 ms timeout: ${JSON.stringify(picks.at(-1))}`);
      await delay(100);
      const picked=await scan(`crop-picked-${target}x`,anchor,view.zoom*dpr,at.rect);
      assert.ok(picked.outline.every(Boolean),`Pick outline must align with artwork: ${JSON.stringify(picked)}`);
      if(target===4) {
        assert.ok(at.transitions>=130,`The vector pattern must resolve alternating physical pixels: ${at.transitions}`);
        assert.ok(at.glyphEdges>=24,`The tiny text must resolve individual glyph stems: ${at.glyphEdges}`);
        console.log(`${at.transitions} clean one-pixel vector edges and ${at.glyphEdges} resolved glyph-stem edges at 4×`);
      }
      const animated=[];
      for(let n=0;n<5;n++){
        animated.push((await scan(`crop-animation-${target}x-${n}`,anchor)).live);
        await delay(100);
      }
      assert.ok(animated.some(p=>p[0])&&animated.some(p=>p[1]),'Both CSS animation phases must stay live in the crop');
      const dragPath=Array.from({length:12},(_,i)=>({x:anchor.x+i*85/11,y:anchor.y+i*30/11}));
      const moving=input({action:'drag',from:anchor,to:dragPath.at(-1),path:dragPath,pressMs:180,hold:1600});
      try {
        const until=Date.now()+1200;
        let preview;
        do {
          await delay(105);
          preview=await scan(`crop-drag-${target}x`,anchor,view.zoom*dpr);
        } while(Date.now()<until && (!preview.rect || preview.rect[0]<=picked.rect[0]+32));
        assert.ok(preview.rect && preview.rect[0]>picked.rect[0]+32,
          `Live drag preview must move the CEF artwork before release: ${JSON.stringify(preview)}`);
      } finally { await moving; }
      await delay(220);
      await key('z',['Control']);
      await input({action:'move',point:{x:anchor.x,y:anchor.y+145}});
      await delay(450);
      await waitForCanvasPixel(anchor,[244,105,50],'Undo must restore the cropped element',2500,2);
      await key('Escape');
    }
    await click(49*dpr,396*dpr); // Hand tool.
    const far={x:anchor.x+85,y:y+height-100};
    const near={x:far.x,y:y+180};
    const base=await lastView();
    const moving=input({action:'drag',from:far,to:near,hold:500});
    const panSamples=[];
    try {
      const sample={x:anchor.x+220,y:y+height-160};
      for(let i=0;i<5;i++){
        await delay(40);
        panSamples.push(await canvasPixel(sample));
      }
    } finally { await moving; }
    assert.ok(panSamples.every(pixel=>pixel.every((channel,i)=>Math.abs(channel-[57,65,90][i])<=3)),
      `Panning beyond overscan must not expose a blank frame: ${JSON.stringify(panSamples)}`);
    const wait=Date.now()+4500;
    while(Date.now()<wait&&(await lastView()).crop.y<=base.crop.y+40) await delay(100);
    assert.ok((await lastView()).crop.y>base.crop.y+40,'A fast pan must re-center the high-DPI crop');
    console.log('Crop hit-testing, hover, animation, and coverage beyond overscan passed');
    await key('n',['Control']);
    const done=Date.now()+5000;
    while(Date.now()<done&&(await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef'))) await delay(80);
    assert.ok(!(await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef')));
  } else if (osr) {
    const readInk = async yy => JSON.parse((await exec('python3',['-c',`
import json,os,sys
from PIL import ImageGrab
left,right,y=map(int,sys.argv[1:])
im=ImageGrab.grab(bbox=(left,y,right,y+1),xdisplay=os.environ["DISPLAY"]).convert("RGB")
colors=[(224,61,49),(249,218,49),(17,221,136),(170,17,255),(39,235,167)]
p=list(im.getdata())
print(json.dumps([[left+pts[0],left+pts[-1]] if (pts:=[i for i,v in enumerate(p) if v==c]) else None for c in colors]))
`,String(x+80),String(x+width-270),String(yy)])).stdout);
    const yy=y+425;
    let ink, until=Date.now()+8000;
    do { ink=await readInk(yy); if (ink[0] && ink[1]) break; await delay(90); } while(Date.now()<until);
    assert.ok(ink[0]&&ink[1], 'CEF must paint authored CSS in the GPUI canvas');
    if (!baseline) {
      assert.equal((await input({action:'inspect'})).children.length,0,'CEF canvas must not create an X11 child window');
      assert.ok((await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef')),'Opening a page must start CEF');
    }
    if (osrRequest) {
      // The yellow stripe proves no webpage listeners ran. Green is the
      // positive control: the same button receives a click in Select mode.
      const target = {x:ink[1][0]+2,y:yy};
      await key('f');
      let phases = [];
      for (let i=0; i<6; i++) {
        const frame = await readInk(yy);
        assert.ok(frame[1], 'Request must still show the live CEF page');
        phases.push(frame);
        await delay(80);
      }
      assert.ok(phases.some(p=>p[2]) && phases.some(p=>p[3]),
        'Animations must keep playing while Request is active');
      await input({action:'move',point:target});
      await key('j');
      await input({action:'click',point:target});
      await delay(250);
      assert.ok((await readInk(yy))[1], 'Request leaked pointer or key input to the webpage');
      await key('Escape');
      const start = {x:target.x,y:target.y+110};
      await input({action:'drag',from:start,to:{x:start.x+70,y:start.y+50}});
      await delay(250);
      assert.ok((await readInk(yy))[1], 'Drawing a Request must retain CEF without interacting with the DOM');
      await input({action:'text',text:'REQUEST FIXTURE'});
      await delay(150);
      await shot('request-over-live-canvas');
      const cropped = join(folder,'request-draft.png');
      await exec('python3',['-c',`
from PIL import Image
import sys
im = Image.open(sys.argv[1])
x,y = map(int,sys.argv[3:])
crop = im.crop((x,max(0,y-160),min(im.width,x+565),min(im.height,y+315)))
crop.resize((crop.width*2,crop.height*2)).save(sys.argv[2])
`,join(folder,'request-over-live-canvas.png'),cropped,String(ink[0][0]),String(yy)]);
      const draft = await exec('tesseract',[cropped,'stdout','--psm','11']);
      assert.match(draft.stdout, /REQUEST FIXTU/, 'Typed text should reach the native Request draft');
      assert.ok((await readInk(yy))[1], 'Entering request text leaked a key to the webpage');
      await key('Escape');
      await key('v');
      await input({action:'click',point:target});
      const untilClick = Date.now()+3000;
      let clicked;
      do {
        clicked = (await readInk(yy))[4];
        if (!clicked) await delay(80);
      } while (!clicked && Date.now()<untilClick);
      assert.ok(clicked, 'The same authored button must receive clicks in Select');
      console.log('Request kept live animation and blocked DOM pointer and key input; Select delivered the click');
    } else if (!baseline && !timing) {
      await input({action:'activate',active:false});
      // Let an already in-flight frame finish, then sample over a whole CSS
      // cycle with the desktop still showing the inactive editor window.
      await delay(220);
      const held = await readInk(yy);
      assert.ok(held[2] || held[3], 'Defocus must keep the last painted artwork on screen');
      for (let i=0; i<5; i++) {
        await delay(110);
        assert.deepEqual((await readInk(yy)).slice(2),held.slice(2),
          'Canvas animation advanced in an unfocused editor');
      }
      await input({action:'activate',active:true});
      const resumeDeadline = Date.now()+2500;
      let resumed = false;
      do {
        const fresh = (await readInk(yy)).slice(2);
        if (fresh[held[2] ? 1 : 0]) { resumed = true; break; }
        await delay(65);
      } while (Date.now()<resumeDeadline);
      assert.ok(resumed, 'Canvas animation never resumed after focus returned');
      console.log('Desktop focus loss held the canvas frame; refocus resumed animation');
    }
    if (!osrRequest) {
      const anchor={x:ink[0][0]+1,y:yy};
      await click(49,396); // Hand tool.
      for (const [label, count] of [['2×',15],['4×',10]]) {
        const zooming = input({action:'wheel',point:anchor,count,direction:'up',modifiers:['Control']});
        if (!baseline && !timing) {
          for (let i=0;i<3;i++) {
            await delay(60);
            const inZoom = await readInk(yy);
            assert.ok(inZoom[0] && inZoom[1], 'Rapid zoom dropped the painted canvas or CSS stripe');
          }
        }
        await zooming;
        await delay(600);
        const before=await readInk(yy);
        assert.ok(before[0]&&before[1], `The CSS stripe must survive ${label} zoom`);
        if (!baseline) {
          const settledOffset = before[1][0]-before[0][0];
          assert.ok(Math.abs(settledOffset-80*(label==='2×'?1.96:4))<=2,
            `The settled texture must use the matching CSS placement: ${label} offset ${settledOffset}`);
        }
        const from={x:before[0][0]+230,y:yy};
        const path=Array.from({length:65},(_,i)=>({x:from.x+Math.round(90*Math.sin(Math.PI*i/32)**2),y:yy}));
        const moving=input({action:'drag',from,to:path.at(-1),path});
        if (timing) { await moving; continue; }
        const samples=[];
        try {
          await delay(200);
          for(let i=0;i<10;i++){ samples.push(await readInk(yy)); await delay(60); }
        } finally { await moving; }
        const complete=samples.filter(p=>p[0]&&p[1]);
        const offset=before[1][0]-before[0][0];
        const drift=complete.map(p=>Math.abs((p[1][0]-p[0][0])-offset));
        console.log(`${label} pan: ${complete.length} samples with artwork and boundary; max scanline drift ${Math.max(0,...drift)} px`);
        if (!baseline) {
          assert.equal(complete.length,samples.length,'OSR must keep artwork visible throughout the drag');
          assert.ok(samples.some(p=>p[2]) && samples.some(p=>p[3]),'Both CSS animation phases must paint during active pan');
          assert.ok(complete.some(p=>p[0][0]>before[0][0]+30), 'The sampled page edge must follow the active drag');
          assert.ok(drift.every(d=>d<=1), `Artboard edge and CSS stripe must move together: ${JSON.stringify({before,samples})}`);
        }
      }
      if (baseline || timing) {
        console.log('Camera timing motion recorded');
      } else {
        await input({action:'move',point:{x:x+width-80,y:y+112}});
        await key('n',['Control']);
        until=Date.now()+5000;
        while(Date.now()<until && (await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef'))) await delay(80);
        assert.ok(!(await descendants(editorPid)).some(p=>p.exe.startsWith('desegnos-cef')), 'Returning home must stop the CEF worker');
        console.log('OSR kept CSS animation live at 2×/4×, moved artwork and boundary together, and stopped CEF at home');
        if (process.env.GPUI_EDITOR_WRAPPER === '1') console.log('Mixed-session launcher stayed on X11 by default');
      }
    }
  } else if (liveZoom) {
    const page=await visibleArtboard();
    const worker=await cefBrowser();
    const at = (dx,dy) => ({x:page.x+Math.round(page.width*dx),y:page.y+Math.round(page.height*dy)});
    const from = at(0.24,0.25), to = at(0.76,0.66), sample = at(0.16,0.4);
    const cached = at(-0.55,0.4);
    const cachedColor = await canvasPixel(cached);
    assert.deepEqual(cachedColor,[255,255,255],'The inactive page must use its cached artwork');
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await waitForCanvasPixel(sample,color,'The active page must show its CSS before zoom');
    await input({action:'move',point:from});
    const gesture = input({action:'drag',from,to,hold:850,holdZoom:true});
    try {
      await delay(365);
      await cefBrowser(worker);
      await waitForCanvasPixel(sample,color,'Box zoom must preserve the active page’s CSS',500);
      assert.deepEqual(await canvasPixel(cached),cachedColor,'The inactive page must stay cached during box zoom');
    } finally {
      await gesture;
    }
    await delay(300);
    const zoomed=await visibleArtboard();
    await cefBrowser(worker);
    assert.ok(zoomed.width>page.width+20,'Releasing the box must visibly zoom in');
    const rulerDigest = async () => (await exec('python3',['-c',`
import hashlib, os, sys
from PIL import ImageGrab
x,y = map(int,sys.argv[1:])
image = ImageGrab.grab(bbox=(x+120,y+44,x+540,y+62), xdisplay=os.environ['DISPLAY'])
print(hashlib.sha256(image.tobytes()).hexdigest())
`,String(x),String(y)])).stdout;
    const ruler = await rulerDigest();
    await input({action:'drag',from,to});
    await delay(250);
    assert.equal(await rulerDigest(),ruler,'A drag after releasing Z must leave the camera still');
    await click(width-341,height-12);
    await delay(350);
    const fitted=await visibleArtboard();
    const secondLeft = fitted.x - Math.round(fitted.width*(1+120/1440));
    await input({action:'click',point:{x:secondLeft+12,y:fitted.y-12}});
    const sampleY = fitted.y+Math.round(fitted.height*0.4);
    await waitForCanvasPixel({x:secondLeft+Math.round(fitted.width/2),y:sampleY},[37,209,129],
      'Selecting the second page must make it live');
    await waitForCanvasPixel({x:fitted.x+Math.round(fitted.width/2),y:sampleY},[255,255,255],
      'The previously active page must return to cached artwork');
    await cefBrowser(); // Active green CEF art and white former active fallback asserted above.
    console.log('Box zoom preserved the active page CSS, kept the other page cached, and released the Z tool');
  } else if (liveMenus) {
    assert.match((await input({action:'inspect'})).window.title, /Styled canvas fixture/);
    const at = (dx,dy) => ({x:x+dx,y:y+dy});
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await click(49,396);
    await input({action:'drag',from:at(350,350),to:at(890,350)});
    const page = at(710,425), menu = at(width-436,306), flyout = at(1085,396);
    await waitForCanvasPixel(page,color,'The styled page must move under the top Menu');
    await waitForCanvasPixel(flyout,color,'The page must also intersect the flyout area');
    await click(width-451,22);
    await delay(400);
    await shot('top-menu-open');
    await waitForCanvasPixel(page,color,'Opening the top Menu must preserve the page');
    assert.notDeepEqual(await canvasPixel(menu),color,'The top Menu must paint over the page');
    await input({action:'move',point:at(width-436,396)});
    await delay(350);
    await shot('top-menu-flyout');
    assert.notDeepEqual(await canvasPixel(flyout),color,'The flyout must paint over the page');
    await waitForCanvasPixel(page,color,'Showing a flyout must preserve the rest of the page');
    await input({action:'click',point:page});
    await waitForCanvasPixel(menu,color,'Clicking the page must dismiss the Menu without moving the canvas');
    await click(width-49,22);
    const dimmed = color.map(channel => Math.round(channel * (255-115) / 255));
    const settingsBackdrop = at(1060,440);
    await waitForCanvasPixel(settingsBackdrop,dimmed,'Settings must dim the live page behind its dialog',2500,1);
    await input({action:'move',point:settingsBackdrop});
    await input({action:'key',key:'Escape',preserveFocus:true});
    await waitForCanvasPixel(settingsBackdrop,color,'Closing Settings must restore the original page color');
    await input({action:'move',point:at(width-451,22)});
    await key('slash',['Control']);
    await delay(400);
    await waitForCanvasPixel(settingsBackdrop,color,'The command palette must keep the page visible beside it');
    assert.notDeepEqual(await canvasPixel(page),color,'The command palette must paint over the page');
    await key('Escape');
    await waitForCanvasPixel(page,color,'Closing the palette must reveal the live page');

    const artboard=await visibleArtboard(color);
    const worker=await cefBrowser();
    await input({action:'click',point:{x:artboard.x+12,y:artboard.y-12}});
    const picker = at(1150,442); // Colour grid below the None row.
    const inspector = await canvasPixel(picker);
    await click(width-238,324);
    await delay(450);
    await shot('color-picker-open');
    assert.notDeepEqual(await canvasPixel(picker),inspector,'The color picker must paint over the inspector');
    await waitForCanvasPixel(page,color,'Opening a color picker must preserve the rest of the page');
    await input({action:'click',point:page});
    await waitForCanvasPixel(picker,inspector,'Clicking the canvas must dismiss the color picker');

    await click(width-451,22);
    await key('r');
    await key('Return');
    await delay(500);
    const besidePanel = at(670,425);
    await waitForCanvasPixel(besidePanel,color,'A side panel must preserve the page alongside it');
    await input({action:'move',point:besidePanel});
    await input({action:'key',key:'A',modifiers:['Control'],preserveFocus:true});
    await input({action:'text',text:'Renamed live canvas fixture'});
    await input({action:'key',key:'Return',preserveFocus:true});
    await delay(600);
    assert.match((await input({action:'inspect'})).window.title, /Renamed live canvas fixture/,
      'The focused side-panel field must receive keys while the pointer is over the live page');
    await cefBrowser(worker);
    console.log('Top Menu, flyout, Settings, palette, color picker, and side panel preserved the live canvas');
  } else if (canvasContext) {
    await verifyContextDismissal({folder,input,shot,canvasPixel,waitForCanvasPixel,window:state.window});
  } else if (boundaryOutline) {
    const canvas=await visibleArtboard();
    const worker=await cefBrowser();
    await input({action:'click',point:{x:canvas.x+12,y:canvas.y-12}});
    const countOutlines = async name => {
      await shot(name);
      return JSON.parse((await exec('python3',['-c',`import json, sys
from PIL import Image
rgb = Image.open(sys.argv[1]).convert('RGB')
x, y = map(int, sys.argv[2:])
bands = []
for dx in range(-8, 9):
    r, g, b = rgb.getpixel((x + dx, y))
    if b > r + 30 and b > g + 15:
        if not bands or bands[-1][-1] != dx - 1:
            bands.append([])
        bands[-1].append(dx)
print(json.dumps(bands))`, join(folder,name+'.png'), String(canvas.x), String(canvas.y+100)])).stdout);
    };
    await delay(400);
    const outlines = await countOutlines('boundary-selected');
    assert.equal(outlines.length, 1, `Selected boundary painted ${outlines.length} blue outlines at ${JSON.stringify(outlines)}`);
    assert.ok(outlines[0].every(offset => offset < 0), 'The selection outline must sit outside the artboard');
    await input({action:'move',point:{x:canvas.x + canvas.width + 14,y:canvas.y + 80}});
    await key('r');
    await delay(350);
    await cefBrowser(worker);
    await waitForCanvasPixel({x:canvas.x+30,y:canvas.y+100},ink,'The rectangle tool must retain the live authored canvas');
    assert.deepEqual(await countOutlines('boundary-drawing-tool'), outlines, 'The selection outline must stay in place when changing tools');
    console.log('Single boundary selection outline passed');
  } else if (nudge) {
    assert.match((await input({action:'inspect'})).window.title, /Nudge fixture/);
    const moveOffCanvas = () => input({action:'move',point:{x:x+850,y:y+175}});
    await moveOffCanvas();
    await key('r');
    await click(300,330);
    await delay(700);
    const point = {x:x+320,y:y+345};
    await waitForDefaultRectangle(point, 'The rectangle must be visible');
    const saveElements = async ({overCanvas = false} = {}) => {
      if (!overCanvas) await moveOffCanvas();
      await input({action:'key',key:'S',modifiers:['Control'],preserveFocus:overCanvas});
      await delay(700);
      return JSON.parse((await exec('python3',['-c',`import json, re, sqlite3, sys
c = sqlite3.connect('file:' + sys.argv[1] + '?mode=ro', uri=True)
manifest = json.loads(c.execute("select v.manifest from versions v join branches b on b.head=v.id where b.name='Main'").fetchone()[0])
digest = next(value for key, value in manifest.items() if key.startswith('boundary/'))
page = json.loads(c.execute('select bytes from blobs where hash=?', (digest,)).fetchone()[0])
size = page['sizes'][0]
if size.get('elements'):
    print(json.dumps(size['elements']))
else:
    css = c.execute('select bytes from blobs where hash=?', (manifest['code/' + size['id'] + '/styles.css'],)).fetchone()[0].decode()
    num = lambda pat, body: float(re.search(pat, body).group(1))
    layers = []
    for m in re.finditer(r'\\.rectangle-1\\{([^}]*)\\}', css):
        body = m.group(1)
        bg = re.search(r'background\\s*:\\s*([^;!]+)', body)
        rect = {
            'x': num(r'left\\s*:\\s*calc\\(([\\d.-]+)', body),
            'y': num(r'top\\s*:\\s*calc\\(([\\d.-]+)', body),
            'width': num(r'width\\s*:\\s*calc\\(([\\d.-]+)', body),
            'height': num(r'height\\s*:\\s*calc\\(([\\d.-]+)', body),
        }
        if tm := re.search(r'translate\\s*:\\s*([\\d.-]+)px\\s+([\\d.-]+)px', css):
            rect['x'] += float(tm.group(1))
            rect['y'] += float(tm.group(2))
        layers = [{
            'rect': rect,
            'style': {'fill': bg.group(1).strip() if bg else None},
        }]
    print(json.dumps(layers))`, nudgePath])).stdout);
    };
    const saveRect = async options => (await saveElements(options))[0].rect;
    const [originalLayer] = await saveElements();
    assert.equal(originalLayer.style.fill,'#d9d9d9','The saved native box retains its authored default fill');
    const original = originalLayer.rect;
    await input({action:'click',point});
    await delay(300);
    await cefBrowser();
    await input({action:'key',key:'Right',preserveFocus:true});
    await input({action:'key',key:'Down',modifiers:['Shift'],preserveFocus:true});
    await input({action:'key',key:'Up',count:3,preserveFocus:true});
    const nudged = {...original,x:original.x+1,y:original.y+7};
    assert.deepEqual(await saveRect({overCanvas:true}), nudged,
      'Ctrl+S over the live canvas must save every arrow-key nudge');
    if (process.env.GPUI_EDITOR_HISTORY_LABELS === '1') {
      const labelAt = async (name, bounds) => {
        await shot('history-labels-'+name);
        return words(join(folder,'history-labels-'+name+'.png'),bounds);
      };
      const historyAction = async (action, name) => {
        await key('slash',['Control']);
        await delay(450);
        await input({action:'text',text:action.toLowerCase()});
        await delay(380);
        const rows=await labelAt(name,{left:x+180,top:y+55,right:x+width-125,bottom:y+height-90});
        assert.ok(rows.some(row=>row.text===action), `Palette must show ${action}: ${rows.map(row=>row.text).join(' ')}`);
        return rows.map(row=>row.text).join(' ');
      };
      const projectLabel = action => new RegExp(`\\b${action}\\s+Nudge\\s+(?:elements|layers)\\b`);
      const bar = await labelAt('toolbar',{left:x+Math.round(width*.47),top:y,right:x+width,bottom:y+44});
      const pause=phrase(bar,'Pause');
      assert.ok(pause,'Locate the fixed-width history buttons next to Pause');
      const undoTool={x:Math.round(pause.left+pause.width/2-97),y:Math.round(pause.top+pause.height/2)};
      await input({action:'move',point:undoTool});
      await delay(850);
      const tip=await labelAt('toolbar-undo',{
        left:undoTool.x-150,top:undoTool.y+17,right:undoTool.x+210,bottom:undoTool.y+95,
      });
      assert.match(tip.map(row=>row.text).join(' '),projectLabel('Undo'),'Toolbar shows the concrete project Undo label');

      assert.match(await historyAction('Undo','canvas-undo'),projectLabel('Undo'),'Canvas Palette Undo names the same project step');
      await key('Return');
      assert.deepEqual(await saveRect({overCanvas:true}),original,'Canvas Palette Undo restores project geometry');
      assert.match(await historyAction('Redo','canvas-redo'),projectLabel('Redo'),'Canvas Palette Redo names the concrete project step');
      await key('Return');
      assert.deepEqual(await saveRect({overCanvas:true}),nudged,'Canvas Palette Redo restores the committed nudge');

      // Keep both project directions available while exercising the local
      // field history. The next project Undo is Add, while Redo is Nudge.
      await key('z',['Control']);
      assert.deepEqual(await saveRect({overCanvas:true}),original,'Leave a real project Redo on the stack');
      const shownX=String(Math.round(original.x*100)/100);
      const fields=await labelAt('properties',{left:x+width-250,top:y+170,right:x+width-65,bottom:y+400});
      const field=fields.find(row=>row.text===shownX);
      assert.ok(field,`Locate the committed X value ${shownX}`);
      await input({action:'click',point:{x:Math.round(field.left+field.width/2),y:Math.round(field.top+field.height/2)}});
      await key('a',['Control']);
      await input({action:'text',text:'605'});
      await delay(300);
      const copyField = async () => {
        await key('a',['Control']);
        await key('c',['Control']);
        await key('End');
        return clipboardText();
      };
      assert.equal(await copyField(),'605','Establish an actual uncommitted X text edit');
      assert.doesNotMatch(await historyAction('Undo','local-undo'),/\bUndo\s+Add\s+elements\b/,
        'Local Palette Undo must not advertise the unrelated project layer creation');
      await key('Return');
      assert.equal(await copyField(),shownX,'Local Palette Undo changes only the focused field');
      assert.doesNotMatch(await historyAction('Redo','local-redo'),projectLabel('Redo'),
        'Local Palette Redo must show a generic label');
      await key('Return');
      assert.equal(await copyField(),'605','Local Palette Redo restores the uncommitted field text');
      await historyAction('Undo','local-cleanup');
      await key('Return');
      assert.deepEqual(await saveRect({overCanvas:true}),original,'Local history never changes the committed project');
      console.log('Palette history labels match the canvas or focused text owner');
    } else if (process.env.GPUI_EDITOR_UNDO_ROUTER === '1') {
      const undo = () => input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      const redo = () => input({action:'key',key:'Z',modifiers:['Control','Shift'],preserveFocus:true});
      await input({action:'key',key:'D',preserveFocus:true});
      await click(430,350);
      await click(475,385);
      const held = input({action:'drag',from:{x:x+505,y:y+348},to:{x:x+525,y:y+326},hold:1050});
      await delay(300);
      try {
        await undo(); // Press while the third point's own gesture is held.
      } finally {
        await held;
      }
      await delay(140);
      await shot('des301-pen-three-points');
      await undo();
      await delay(140);
      await shot('des301-pen-undo-third-point');
      await redo();
      await delay(140);
      await shot('des301-pen-redo-third-point');
      for (let remaining=2;remaining>=0;remaining--) {
        await undo();
        await delay(140);
        await shot('des301-pen-remaining-'+remaining);
        assert.deepEqual(await saveRect({overCanvas:true}),nudged,
          `Pen draft at ${remaining} points must leave the project geometry unchanged`);
      }
      await undo();
      assert.deepEqual(await saveRect({overCanvas:true}), original,
        'Only the Undo after the empty draft may undo the committed nudge');
      console.log('Pen draft Undo/Redo stays local until the draft is empty');
    } else if (process.env.GPUI_EDITOR_PROPERTY_WHEEL === '1') {
      await shot('property-wheel-before');
      const positions=await words(join(folder,'property-wheel-before.png'),
        {left:x+width-250,top:y+170,right:x+width-65,bottom:y+400});
      const shownX=String(Math.round(nudged.x*100)/100);
      const value=positions.find(word=>word.text===shownX);
      assert.ok(value,`The Properties X field must display the nudged position ${nudged.x}`);
      const field={x:Math.round(value.left+value.width/2),y:Math.round(value.top+value.height/2)};
      await input({action:'click',point:field});
      await input({action:'wheel',point:field,direction:'up',count:20});
      await delay(400);
      await input({action:'move',point});
      const wheeled = await saveRect({overCanvas:true});
      assert.ok(Math.abs(wheeled.x-(Math.round(nudged.x)+20)) < 0.01,
        'Ctrl+S over the live canvas must save every wheel step in the focused X field');
      assert.deepEqual({...wheeled,x:nudged.x},nudged,
        'Wheel changes only the focused position axis');
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), wheeled,
        'Undo in a focused Properties input must not revert project history');
      await shot('property-wheel-edited-box');
      const movedPoint=JSON.parse((await exec('python3',['-c',`
from PIL import Image
from collections import deque
import json,sys
left,top,right,bottom=map(int,sys.argv[2:])
image=Image.open(sys.argv[1]).convert('RGB').crop((left,top,right,bottom))
width,height=image.size
remaining={(i%width,i//width) for i,rgb in enumerate(image.getdata()) if rgb==(217,217,217)}
largest=[]
while remaining:
    seed=remaining.pop()
    component=[seed]
    queue=deque([seed])
    while queue:
        x,y=queue.popleft()
        for p in ((x+1,y),(x-1,y),(x,y+1),(x,y-1)):
            if p in remaining:
                remaining.remove(p)
                component.append(p)
                queue.append(p)
    if len(component)>len(largest):
        largest=component
assert len(largest)>150, 'Could not identify the solid grey painted rectangle'
center=(sum(p[0] for p in largest)/len(largest),sum(p[1] for p in largest)/len(largest))
p=min(largest,key=lambda p:(p[0]-center[0])**2+(p[1]-center[1])**2)
print(json.dumps({'x':left+p[0],'y':top+p[1],'area':len(largest)}))
`,join(folder,'property-wheel-edited-box.png'),...[x+130,y+190,x+width-275,y+height-75].map(String)])).stdout);
      await waitForDefaultRectangle(movedPoint, 'Click must reach the actual wheel-edited rectangle');
      await input({action:'click',point:movedPoint});
      await delay(680); // Exceeds CEF's 520ms no-reply pick deadline.
      await shot('property-wheel-canvas-return');
      const toolbar = await words(join(folder,'property-wheel-canvas-return.png'),{
        left:x+Math.round(width*.47),top:y,right:x+width,bottom:y+44,
      });
      const pause=phrase(toolbar,'Pause');
      assert.ok(pause,'Find Pause label for undo tooltip in the independent wheel probe');
      const undoTool={x:Math.round(pause.left+pause.width/2-97),y:Math.round(pause.top+pause.height/2)};
      await input({action:'move',point:undoTool});
      await delay(860);
      await shot('property-wheel-return-undo-label');
      const tooltip=await words(join(folder,'property-wheel-return-undo-label.png'),{
        left:undoTool.x-155,top:undoTool.y+16,right:undoTool.x+200,bottom:undoTool.y+90,
      });
      assert.match(tooltip.map(word=>word.text).join(' '), /\bUndo\s+(?!Ctrl|Cmd)[A-Za-z]/,
        'After returning to the painted box, Undo advertises the project action rather than a text-buffer step');
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      await delay(450);
      await shot('property-wheel-after-project-undo');
      assert.deepEqual(await saveRect(), nudged, 'Returning to the canvas must let Undo revert the wheel burst once');
      await key('z',['Control','Shift']);
      assert.deepEqual(await saveRect(), wheeled, 'Redo must restore the wheel burst');
      console.log('Repeated wheel steps and undo/redo in Properties passed');
    } else {
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), original,
        'The consecutive arrow-key nudges must undo as one burst after Save');
      await input({action:'key',key:'Z',modifiers:['Control','Shift'],preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), nudged,
        'One redo must restore the complete arrow-key burst');
      await input({action:'key',key:'Right',preserveFocus:true});
      await delay(560);
      await input({action:'key',key:'Right',preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), {...nudged,x:nudged.x+2});
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), {...nudged,x:nudged.x+1},
        'A nudge after a pause must be its own Undo step');
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      assert.deepEqual(await saveRect({overCanvas:true}), nudged);
      await shot('layers-nudge-before');
      const layers=await words(join(folder,'layers-nudge-before.png'),
        {left:x+width-255,top:y+588,right:x+width-25,bottom:y+height-28});
      const row=phrase(layers,'Rectangle 1')??layers.find(word=>word.text==='Rectangle1');
      assert.ok(row,'The selected rectangle must appear in the Layers tree');
      await input({action:'click',point:{x:Math.round(row.left+row.width/2),y:Math.round(row.top+row.height/2)}});
      await input({action:'key',key:'Right',preserveFocus:true});
      await input({action:'key',key:'Down',modifiers:['Shift'],preserveFocus:true});
      assert.deepEqual(await saveRect(), {...nudged,x:nudged.x+1,y:nudged.y+10},
        'Arrow keys must nudge the element after clicking its Layers row');
      await input({action:'click',point});
      await delay(250);
      await input({action:'key',key:'C',modifiers:['Control'],preserveFocus:true});
      await input({action:'key',key:'V',modifiers:['Control'],preserveFocus:true});
      const elements = await saveElements({overCanvas:true});
      assert.equal(elements.length, 2, 'Pasting with the source box selected must create a sibling');
      assert.notEqual(elements[0].id, elements[1].id, 'The pasted layer must have a new identity');
      assert.deepEqual(elements[1].rect, {...elements[0].rect,x:elements[0].rect.x+16,y:elements[0].rect.y+16},
        'Paste must place the copied rectangle at the standard offset');
      console.log('Live canvas copy and paste, Layers nudging, and saving passed');
    }
  } else if (panAppearance) {
    assert.match((await input({action:'inspect'})).window.title, /Styled canvas fixture/);
    const at = (dx,dy) => ({x:x+Math.round(dx*panScale),y:y+Math.round(dy*panScale)});
    const rulerBottom=at(0,64).y;
    const geometry=()=>pixelBounds([ink,[46,250,121],[249,218,49]],{top:rulerBottom});
    await input({action:'click',point:at(49,396)});
    const before=await visibleArtboard(ink,{top:rulerBottom});
    const worker=await cefBrowser();
    const from={x:before.x+Math.round(before.width*.31),y:before.y+Math.round(before.height*.42)};
    const to={x:from.x+Math.round(85*panScale),y:from.y+Math.round(60*panScale)};
    await waitForCanvasPixel(from,ink,'Canvas must show the page’s theme before panning');
    const drag=input({action:'drag',from,to,hold:1700});
    let during;
    try {
      await delay(550);
      [during]=await geometry();
      assert.ok(during,'Active drag must show the authored pixels');
      assert.ok(Math.abs(during.x-before.x-(to.x-from.x))<=2,'Paint must follow horizontal pointer motion');
      assert.ok(Math.abs(during.y-before.y-(to.y-from.y))<=2,'Paint must follow vertical pointer motion');
    } finally { await drag; }
    await input({action:'move',point:{x:to.x+25,y:to.y+25}});
    await delay(150);
    const [released,bandBefore]=await geometry();
    assert.deepEqual(released,during,'Artwork must stop when the button is released');
    assert.ok(bandBefore?.height>=4,'The authored stripe must be visible before clipping');
    const ruler={x:to.x+24,y:rulerBottom-12};
    const belowRuler={x:ruler.x,y:rulerBottom+9};
    const rulerColor=await canvasPixel(ruler);
    assert.notDeepEqual(rulerColor,ink,'The ruler must remain above the artwork');
    const up={x:to.x,y:Math.round(rulerBottom+(to.y-released.y)-28*panScale)};
    const panUp=input({action:'drag',from:to,to:up,hold:1700});
    try {
      await delay(550);
      const [clipped,bandAfter]=await geometry();
      assert.ok(clipped&&bandAfter,'Clipping must not drop live artwork');
      assert.ok(Math.abs(clipped.y-rulerBottom)<=2,'Live pixels must begin immediately below the top ruler');
      assert.ok(Math.abs(bandAfter.height-bandBefore.height)<=1,'A clipped page must keep the same rendered scale');
      assert.ok(Math.abs(bandAfter.y-bandBefore.y-(up.y-to.y))<=2,'The stripe must follow pointer displacement');
      await waitForCanvasPixel(ruler,rulerColor,'The ruler must stay above the live canvas',650);
      await waitForCanvasPixel(belowRuler,ink,'The live page must be visible immediately below the ruler',650);
    } finally { await panUp; }
    await input({action:'drag',from:up,to});
    await delay(350);
    const [returned]=await geometry();
    assert.deepEqual(returned,released,'Reversing pan must restore the visible bounds');
    await cefBrowser(worker);
    const start={x:returned.x+Math.round(returned.width*.36),y:returned.y+Math.round(returned.height*.4)};
    const path=Array.from({length:89},(_,i)=>({x:start.x+Math.round(85*panScale*Math.sin(Math.PI*i/22)**2),y:start.y}));
    const row={top:start.y,bottom:start.y+1};
    const [base,marker]=await pixelBounds([ink,[249,218,49]],row);
    assert.ok(base&&marker,'The live pan stripe must have an initial painted position');
    const offset=marker.x-base.x, samples=[];
    const rapid=input({action:'drag',from:start,to:path.at(-1),path});
    try {
      await delay(200);
      for(let i=0;i<16;i++) {
        const [body,mark]=await pixelBounds([ink,[249,218,49]],row);
        samples.push({edge:body?.x,marker:mark?.x});
        await delay(45);
      }
    } finally { await rapid; }
    assert.ok(new Set(samples.map(v=>v.edge)).size>=6,'The composited pan probe must sample at least six positions');
    assert.ok(samples.every(v=>Number.isFinite(v.edge)&&Number.isFinite(v.marker)&&Math.abs(v.marker-v.edge-offset)<=2),
      `The painted marker and edge must move together through reversals: ${JSON.stringify(samples)}`);
    await writeFile(join(folder,'osr-pan-appearance.json'),JSON.stringify({before,during,released,returned,samples},null,2));
    console.log('Canvas appearance and ruler clipping while panning passed');
  } else if (process.env.GPUI_EDITOR_SELECTED_UNDO === '1') {
    const point = {x:x+320,y:y+345};
    const blank = [255,255,255];
    await waitForCanvasPixel(point, blank, 'The blank artboard must be visible');
    await key('r');
    await click(300,330);
    await delay(700);
    await click(320,345);
    await delay(400);
    await cefBrowser();
    await waitForDefaultRectangle(point, 'Inserted rectangle must fill the sample point');
    await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
    await waitForCanvasPixel(point, blank, 'Ctrl+Z must remove the selected rectangle');
    await input({action:'key',key:'Z',modifiers:['Control','Shift'],preserveFocus:true});
    await waitForDefaultRectangle(point, 'Ctrl+Shift+Z must restore the rectangle');
    for (const key of ['Delete','BackSpace']) {
      await input({action:'click',point});
      await delay(300);
      await input({action:'key',key,preserveFocus:true});
      await waitForCanvasPixel(point, blank, `${key} must remove the selected rectangle`);
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      await waitForDefaultRectangle(point, 'Ctrl+Z must restore the deleted rectangle');
    }
    console.log('Selected canvas element undo, redo, and deletion passed');
  } else {
  const move = (dx, dy) => input({action:'move', point:{x:x+dx, y:y+dy}});
  const menuPixels = async (name, points) => {
    await delay(300);
    await shot(name);
    return JSON.parse((await exec('python3', ['-c', "from PIL import Image; import json, sys; image = Image.open(sys.argv[1]).convert('RGB'); print(json.dumps([image.getpixel(tuple(point)) for point in json.loads(sys.argv[2])]))",
      join(folder, name+'.png'), JSON.stringify(points.map(([dx, dy]) => [x+dx, y+dy]))])).stdout);
  };
  const hasRecent = process.env.GPUI_EDITOR_MENU_ONLY==='1';
  const aiY = 396 + (hasRecent ? 29 : 0), settingsY = 522 + (hasRecent ? 29 : 0);
  const samples = [[895,57], [1065,57], [895,aiY], [1065,aiY], [1113,aiY], [1113,settingsY]];
  const rowPixels = (x, y) => Array.from({length:33}, (_, i) => [x,y-16+i]);
  const assertAligned = async (name, rowY, selectedColor) => {
    const pixels = await menuPixels(name, [...rowPixels(895,rowY), ...rowPixels(1113,rowY)]);
    const highlight = block => block.map(color => color.every((channel, i) => channel === selectedColor[i]));
    const parent = highlight(pixels.slice(0,33)), child = highlight(pixels.slice(33));
    assert.equal(parent.filter(Boolean).length, 28, name + ': parent row not highlighted');
    assert.deepEqual(child, parent, name + ': first submenu row not aligned with its parent');
  };

  // The launcher can return from X11 click delivery before GPUI paints the
  // popup. Never calibrate the highlight from the underlying artwork.
  const beforeMenu = await menuPixels('menu-before-open', samples);
  const samePixel = (first, second) => first.every((channel,i) => channel === second[i]);
  await click(928,22);
  const menuDeadline = Date.now()+3500;
  let closedFlyout, menuPainted;
  do {
    closedFlyout = await menuPixels('menu-initial', samples);
    menuPainted = !samePixel(closedFlyout[0], beforeMenu[0])
      && samePixel(closedFlyout[0], closedFlyout[1])
      && !samePixel(closedFlyout[0], closedFlyout[2]);
  } while (!menuPainted && Date.now()<menuDeadline);
  assert.ok(menuPainted, 'The Menu did not paint its initial highlighted row');
  const selectedColor = closedFlyout[0], surfaceColor = closedFlyout[2];
  assert.notDeepEqual(selectedColor, surfaceColor, 'Initial selection was not painted');
  assert.deepEqual(closedFlyout[1], selectedColor, 'Initial selection did not span the row');

  if (hasRecent) {
    await move(1065,144);
    await delay(300);
    await move(1113,144);
    await assertAligned('menu-recent-aligned', 144, selectedColor);
    await move(1065,115);
  }

  await move(1065,aiY);
  const hovered = await menuPixels('menu-hover', samples);
  assert.deepEqual(hovered.slice(2,4), [selectedColor, selectedColor], 'Hover did not highlight the whole parent row');
  assert.notDeepEqual(hovered[4], closedFlyout[4], 'Flyout did not open on hover');
  await move(1093,aiY);
  await move(1113,aiY);
  await assertAligned('menu-ai-style-aligned', aiY, selectedColor);
  await move(1065,aiY+29);
  const afterLeaf = await menuPixels('menu-hover-leaf', samples);
  assert.deepEqual(afterLeaf[4], closedFlyout[4], 'Flyout stayed open over a different root command');
  await move(1065,aiY);
  await delay(300);
  await click(1160,aiY);
  const afterClick = await menuPixels('menu-child-click', samples);
  assert.notDeepEqual(afterClick[0], selectedColor, 'Clicking a submenu command did not dismiss the popup');

  await click(928,22);
  await move(1065,aiY);
  await delay(300);
  await key('Left');
  const keyboardBack = await menuPixels('menu-keyboard-back', samples);
  assert.deepEqual(keyboardBack[4], closedFlyout[4], 'Left arrow did not close the flyout');
  await key('Escape');
  const keyboardClosed = await menuPixels('menu-keyboard-closed', samples);
  assert.deepEqual(keyboardClosed[0], afterClick[0], 'Escape did not dismiss the root menu');
  if (hasRecent) {
    const shortHeight = 600;
    await input({action:'resize', width, height:shortHeight});
    await delay(400);
    assert.equal((await input({action:'inspect'})).window.height, shortHeight);
    await click(928,22);
    await move(1065,aiY);
    await delay(300);
    await move(1113,aiY);
    await assertAligned('menu-ai-style-short-window', aiY, selectedColor);
    await move(1065,settingsY);
    await click(1045,settingsY);
    const tabY = 95, tabStart = width/2;
    const tabPoints = [[tabStart-268,tabY+8],[tabStart-180,tabY+8],[tabStart-109,tabY+8],[tabStart-39,tabY+8]];
    const tabPaint = async (name, selected) => {
      const colors = await menuPixels(name, tabPoints);
      const [red,green,blue] = colors[selected];
      assert.ok(blue>red+65 && blue>green, name + ': selected tab not highlighted');
      for (const [index,color] of colors.entries()) {
        if (index !== selected) assert.notDeepEqual(color, colors[selected], name + ': more than one active tab');
      }
    };
    await tabPaint('unified-settings-general', 0);
    await click(tabStart-210,179);
    await click(tabStart-111,369);
    await delay(350);
    const saved = async () => JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
    assert.equal((await saved()).showStartPage,false,'General tab did not save the startup setting');
    assert.equal((await saved()).pasteMode,'linked','General tab did not save the paste setting');

    await click(tabStart-190,tabY);
    await tabPaint('unified-settings-appearance', 1);
    await click(tabStart-28,291);
    await delay(350);
    assert.equal((await saved()).editorUiScale,125,'Appearance did not save the interface size');

    await click(tabStart-116,tabY);
    await tabPaint('unified-settings-ai', 2);
    await click(tabStart-54,tabY);
    await tabPaint('unified-settings-web-search', 3);
    await key('Escape');
    await delay(300);
    await click(width-48,22);
    await tabPaint('unified-settings-connect-ai', 2);
    await key('Escape');
    await delay(250);
    console.log('Native menu checks passed');
  } else {
  await key('r');await click(350,300);await delay(700);await shot('inserted-layer');
  await key('z',['Control']);await delay(400);await key('z',['Control','Shift']);await delay(500);
  // Canvas selection can arrive asynchronously from CEF after mouse-up.
  // Exercise renaming a selected layer, not F2 racing the hit-test reply.
  await click(370,320);await delay(180);await key('F2');await delay(600);await key('a',['Control']);await input({action:'text',text:'Hero block'});await key('Return');await delay(1000);await shot('renamed-layer');await click(200,700);await delay(1000);
  await key('s',['Control']);await delay(500);await shot('save-dialog');
  await click(width/2,height/2-36);await key('a',['Control']);await input({action:'text',text:'Native GPUI project'});await delay(2500);await shot('save-name');
  await click(width/2+76,height/2+86);await delay(2500);await shot('saved-editor');
  const files=await readdir(join(folder,'projects'),{recursive:true});const project=files.find(f=>f.endsWith('.desegnos'));assert.ok(project,'Save did not produce a project file');
  const inspectProject=async()=>JSON.parse((await exec('python3',['-c',`import sys,sqlite3,json
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
m=json.loads(c.execute('select manifest from versions order by id desc limit 1').fetchone()[0])
parts={k:json.loads(c.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0]) for k,v in m.items() if k in ('settings','reference','pointers') or k.startswith('boundary/')}
print(json.dumps(parts))`,join(folder,'projects',project)])).stdout);
  const inspected=await inspectProject();
  const getBoundary=parts=>Object.entries(parts).find(([key])=>key.startsWith('boundary/'))[1];
  const getElements=parts=>getBoundary(parts).sizes[0].elements ?? [];
  assert.equal(inspected.settings.name,'Native GPUI project');
  const boundary=getBoundary(inspected), desktop=getElements(inspected);
  assert.equal(desktop.length,1);assert.equal(desktop[0].name,'Hero block');
  await delay(1500);await click(928,22);await delay(800);await click(982,319);await delay(600);await shot('rename-dialog');
  await key('a',['Control']);await input({action:'text',text:'Renamed GPUI project'});await delay(900);await key('Return');await delay(2500);await shot('renamed-project');
  await key('s',['Control']);await delay(800);assert.equal((await inspectProject()).settings.name,'Renamed GPUI project','Rename project dialog did not rename the project');
  const sizes=boundary.sizes,minX=Math.min(...sizes.map(s=>s.x)),minY=Math.min(...sizes.map(s=>s.y)),maxX=Math.max(...sizes.map(s=>s.x+s.width)),maxY=Math.max(...sizes.map(s=>s.y+s.height));
  const viewW=width-264-58,viewH=height-44-24,zoom=Math.min((viewW-96)/(maxX-minX),(viewH-96)/(maxY-minY),1),cameraX=58+viewW/2-(maxX-minX)*zoom/2-minX*zoom,cameraY=44+viewH/2-(maxY-minY)*zoom/2-minY*zoom;
  const screen=r=>({x:Math.round(x+cameraX+r.x*zoom),y:Math.round(y+cameraY+r.y*zoom)});
  const drag=async(from,to)=>input({action:'drag',from,to});
  const first=desktop[0].rect;const centre=screen({x:first.x+first.width/2,y:first.y+first.height/2});await input({action:'click',point:centre});await delay(150);let corner=screen({x:first.x+first.width,y:first.y+first.height});
  await drag(corner,{x:corner.x+40,y:corner.y+20});await delay(400);await key('s',['Control']);await delay(600);
  await shot('resized-layer');const resized=getElements(await inspectProject())[0].rect;assert.ok(resized.width>first.width+50,'Native resize did not change the saved width');assert.ok(resized.height>first.height+20,'Native resize did not change the saved height');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);
  assert.deepEqual(getElements(await inspectProject())[0].rect,first,'Resize Undo restores the original rectangle');
  await key('z',['Control','Shift']);await delay(400);await key('s',['Control']);await delay(500);
  assert.deepEqual(getElements(await inspectProject())[0].rect,resized,'Resize Redo restores the changed rectangle');
  const opacityOf = async () => {
    const element = getElements(await inspectProject())[0];
    assert.deepEqual(element.overrides ?? {}, {}, 'v15 style edits must not write legacy layout overrides');
    return element.style.opacity;
  };
  await click(width - 17, 558); await delay(700);
  await shot('opacity-layers-collapsed');
  const slider = JSON.parse((await exec('python3', ['-c', `import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB')
left,right,top,bottom=int(sys.argv[2]),int(sys.argv[3]),int(sys.argv[4]),int(sys.argv[5])
points=[(px,py) for py in range(top,bottom) for px in range(left,right)
        if (lambda r,g,b: b>150 and b>r+40 and g>r)(*im.getpixel((px,py)))]
if not points: print(json.dumps(None)); raise SystemExit
rows=sorted({py for _,py in points})
clusters=[[rows[0]]]
for value in rows[1:]:
    (clusters[-1].append(value) if value-clusters[-1][-1]<=8 else clusters.append([value]))
knob_rows=clusters[-1]
y=round(sum(knob_rows)/len(knob_rows))
xs=[px for px,py in points if y-8<=py<=y+8]
knob=round(sum(xs)/len(xs))
# The track is the bar around the thumb; its ends are where the panel background resumes,
# whatever the theme's background colour is.
background=im.getpixel((right-2,y))
def bare(px):
    colour=im.getpixel((px,y))
    return sum(abs(colour[index]-background[index]) for index in range(3))<12
start=knob
while start>left and not bare(start): start-=1
end=knob
while end<right and not bare(end): end+=1
print(json.dumps({'x':knob,'y':y,'start':start+1,'end':end-1}))`,
    join(folder, 'opacity-layers-collapsed.png'), String(x + 1220), String(x + width - 4),
    String(y + 400), String(y + height - 40)], {env: process.env})).stdout);
  assert.ok(slider, 'Opacity slider not found in the Properties panel');
  await drag({x: slider.x, y: slider.y}, {x: Math.round(slider.start + (slider.end - slider.start) * 0.45), y: slider.y});
  await delay(700); await shot('opacity-preview-committed');
  await key('s', ['Control']); await delay(600);
  const committed = await opacityOf();
  assert.ok(Math.abs(committed - 0.45) < 0.05, `Opacity slider committed ${committed} instead of about 0.45`);
  await key('z', ['Control']); await delay(400); await key('s', ['Control']); await delay(600);
  const undone = await opacityOf();
  assert.equal(undone,1,`One undo did not restore full opacity: ${undone}`);
  await click(width - 18, height - 40); await delay(600); await shot('opacity-restored-dock');
  await key('d',['Control']);await delay(400);await key('a',['Control']);await delay(200);await key('s',['Control']);await delay(500);
  const before=getElements(await inspectProject());assert.equal(before.length,2);
  const union=elements=>{const minX=Math.min(...elements.map(e=>e.rect.x)),minY=Math.min(...elements.map(e=>e.rect.y));return{x:minX,y:minY,width:Math.max(...elements.map(e=>e.rect.x+e.rect.width))-minX,height:Math.max(...elements.map(e=>e.rect.y+e.rect.height))-minY};};
  const beforeBounds=union(before);corner=screen({x:beforeBounds.x+beforeBounds.width,y:beforeBounds.y+beforeBounds.height});
  // Ctrl disables the per-axis grid snaps so this checks the aspect constraint itself.
  await input({action:'drag',from:corner,to:{x:corner.x+40,y:corner.y+20},modifiers:['Control']});await delay(400);await key('s',['Control']);await delay(600);
  const after=getElements(await inspectProject()),afterBounds=union(after);assert.ok(afterBounds.width>beforeBounds.width+50,'Multi-selection did not resize');assert.ok(Math.abs(afterBounds.width/afterBounds.height-beforeBounds.width/beforeBounds.height)<0.01,'Multi-selection lost its aspect ratio');await shot('resized-selection');
  const copyFrom=screen({x:after[1].rect.x+after[1].rect.width/2,y:after[1].rect.y+after[1].rect.height/2});
  await key('Escape');await input({action:'click',point:copyFrom});
  await input({action:'drag',from:copyFrom,to:{x:copyFrom.x+65,y:copyFrom.y+30},modifiers:['Alt']});await delay(600);await key('s',['Control']);await delay(600);
  const copied=getElements(await inspectProject());assert.equal(copied.length,3,'Alt drag did not create a layer');
  for(const source of after) assert.deepEqual(copied.find(e=>e.id===source.id),source,'Alt drag changed its source geometry or content');
  const copy=copied.find(e=>!after.some(source=>source.id===e.id));assert.ok(copy,'Alt drag reused its source ID');assert.ok(copy.rect.x>after[1].rect.x+60,'Alt drag did not place its copy at the dragged position');await shot('alt-drag-copy');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);assert.equal(getElements(await inspectProject()).length,2,'Alt drag did not undo in one step');
  await input({action:'click',point:copyFrom});await input({action:'drag',from:copyFrom,to:{x:copyFrom.x+45,y:copyFrom.y+8},modifiers:['Shift']});await delay(500);await key('s',['Control']);await delay(500);
  const shifted=getElements(await inspectProject());const shiftedTop=shifted.find(e=>e.id===after[1].id);assert.ok(shiftedTop.rect.x>after[1].rect.x+40,'Shift drag lost the selected layer');assert.equal(shiftedTop.rect.y,after[1].rect.y,'Shift drag did not lock its axis');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);
  const nativeChildren=(await input({action:'inspect'})).children.length;
  await click(350,300);await key('Return',['Control']);await delay(1800);await shot('website-preview');assert.ok((await input({action:'inspect'})).children.length>nativeChildren,'Website preview did not create a browser child');await key('Escape');await delay(500);await shot('returned-from-preview');assert.equal((await input({action:'inspect'})).children.length,nativeChildren,'Escape did not close the website preview');
  const settings=async()=>JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
  await drag({x:x+width-264+2,y:y+300},{x:x+width-340,y:y+300});await delay(500);assert.ok(Math.abs((await settings()).editorLayout.dockWidth-340)<2,'Dock width was not saved');await shot('resized-dock');
  await click(width-18,68);await delay(400);assert.equal((await settings()).editorLayout.propertiesCollapsed,true);
  await click(width-18,92);await delay(400);assert.equal((await settings()).editorLayout.layersCollapsed,true);await shot('collapsed-dock');
  await click(width-18,68);await delay(350);await click(width-18,height-40);await delay(400);assert.equal((await settings()).editorLayout.propertiesCollapsed,false);assert.equal((await settings()).editorLayout.layersCollapsed,false);
  const selected=screen({x:after[0].rect.x+after[0].rect.width/2,y:after[0].rect.y+after[0].rect.height/2});await input({action:'click',point:selected});await key('F2');await delay(600);await key('a',['Control']);await input({action:'text',text:'Autosaved first edit'});await delay(1500);await key('Return');await delay(1500);await click(width-150,128);await delay(1000);await key('a',['Control']);await input({action:'text',text:'Autosaved final edit'});await delay(1500);await shot('autosave-draft');await key('Return');
  const readAutosave=async()=>JSON.parse((await exec('python3',['-c',`import sqlite3,json,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
r=c.execute("select v.manifest from versions v join branches b on b.head=v.id where b.name='__autosave'").fetchone()
m=json.loads(r[0]) if r else {};print(json.dumps([json.loads(c.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0]) for k,v in m.items() if k.startswith('boundary/')]))`,join(folder,'projects',project)])).stdout);
  let autosaved=[];const recoveryDeadline=Date.now()+10000;while(Date.now()<recoveryDeadline){autosaved=await readAutosave();if(autosaved.some(page=>page.sizes.some(layout=>(layout.elements ?? []).some(e=>e.name==='Autosaved final edit'))))break;await delay(250);}
  await shot('autosave-committed');assert.ok(autosaved.some(page=>page.sizes.some(layout=>(layout.elements ?? []).some(e=>e.name==='Autosaved final edit'))),'The latest idle edit was not kept for recovery');await key('s',['Control']);await delay(500);
  await click(200,480);await key('t');await click(200,480);await delay(600);await input({action:'text',text:'Canvas text'});await delay(1500);await key('Escape');await delay(1500);await key('s',['Control']);await delay(500);
  const textLayer=getElements(await inspectProject()).find(e=>e.kind==='text');assert.ok(textLayer,'Text tool did not insert a layer');
  const textPoint=screen({x:textLayer.rect.x+textLayer.rect.width/2,y:textLayer.rect.y+textLayer.rect.height/2});await input({action:'click',point:textPoint,count:2});await delay(1500);await key('a',['Control']);await delay(300);await input({action:'text',text:'Edited on the canvas'});await delay(1500);await shot('inline-text-draft');await click(250,350);await delay(1200);await key('s',['Control']);await delay(600);
  assert.equal(getElements(await inspectProject()).find(e=>e.id===textLayer.id).text,'Edited on the canvas','In-canvas text did not commit');await shot('inline-text-saved');
  await input({action:'click',point:textPoint,count:2});await delay(1500);await key('a',['Control']);await delay(300);await input({action:'text',text:'Kept on Escape'});await key('Return');await input({action:'text',text:'Second line'});await delay(1500);await key('Escape');await delay(1500);await key('s',['Control']);await delay(500);assert.equal(getElements(await inspectProject()).find(e=>e.id===textLayer.id).text,'Kept on Escape\nSecond line','Escape did not commit the in-canvas edit, or Enter did not add a line');
  await click(600,650);await key('n');await click(600,650);await delay(500);await click(600,700);await key('s',['Control']);await delay(500);
  const withNote=await inspectProject();assert.equal(withNote.reference.length,1,'Note tool did not insert a reference');
  const note=withNote.reference[0],notePoint=screen({x:note.rect.x+note.rect.width/2,y:note.rect.y+note.rect.height/2});
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});await key('Delete');await delay(500);await key('s',['Control']);await delay(500);
  const removed=await inspectProject();assert.equal(removed.reference.length,0,'Mixed deletion did not remove the note');assert.ok(!getElements(removed).some(e=>e.id===textLayer.id),'Mixed deletion did not remove the layer');
  await key('z',['Control']);await delay(500);await key('s',['Control']);await delay(500);const restored=await inspectProject();assert.equal(restored.reference.length,1,'Mixed deletion did not undo in one step');assert.ok(getElements(restored).some(e=>e.id===textLayer.id));await shot('mixed-selection-restored');
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});await key('c',['Control']);await click(250,350);await key('v',['Control']);await delay(600);await key('s',['Control']);await delay(600);
  const pastedMixed=await inspectProject();assert.equal(pastedMixed.reference.length,2,'Mixed clipboard lost the note');assert.equal(getElements(pastedMixed).filter(e=>e.kind==='text').length,2,'Mixed clipboard lost the text layer');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);assert.equal((await inspectProject()).reference.length,1,'Mixed clipboard paste did not undo together');
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});
  const mixedBefore=await inspectProject(),mixedText=getElements(mixedBefore).find(e=>e.id===textLayer.id),mixedNote=mixedBefore.reference[0];const mixedBounds=union([mixedText,mixedNote]);const mixedCorner=screen({x:mixedBounds.x+mixedBounds.width,y:mixedBounds.y+mixedBounds.height});await drag(mixedCorner,{x:mixedCorner.x+30,y:mixedCorner.y+20});await delay(500);await key('s',['Control']);await delay(500);
  const mixedResized=await inspectProject();assert.ok(mixedResized.reference[0].rect.width>mixedNote.rect.width,'Mixed resize lost the note');assert.ok(getElements(mixedResized).find(e=>e.id===textLayer.id).rect.width>mixedText.rect.width,'Mixed resize lost the layer');await shot('resized-mixed-selection');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);const mixedUndone=await inspectProject();assert.deepEqual(mixedUndone.reference[0].rect,mixedNote.rect,'Mixed resize did not undo the note in one step');assert.deepEqual(getElements(mixedUndone).find(e=>e.id===textLayer.id).rect,mixedText.rect,'Mixed resize did not undo the layer in one step');
  await click(130,520);await delay(400);await shot('responsive-before');await click(width-180,260);await delay(500);await shot('responsive-width');
  // Scan through the lower artboard interior, below the inserted layers.
  // The edge of a white run near a layer is not the artboard edge.
  const artboardStart=screen({x:sizes[0].x,y:sizes[0].y+sizes[0].height*0.72});
  const artboardEnd=screen({x:sizes[0].x+sizes[0].width,y:sizes[0].y+sizes[0].height*0.80});
  const widths=JSON.parse((await exec('python3',['-c',`from PIL import Image
import itertools,json,sys
left,top,right,bottom=map(int,sys.argv[3:])
def width(path):
 im=Image.open(path).convert('RGB')
 best=0
 for y in range(top,bottom,3):
  best=max(best,max((sum(1 for _ in run) for clear,run in itertools.groupby(
      im.getpixel((x,y))==(255,255,255) for x in range(left+1,right)) if clear),default=0))
 return best
print(json.dumps([width(sys.argv[1]),width(sys.argv[2])]))`,
    join(folder,'responsive-before.png'),join(folder,'responsive-width.png'),
    ...[artboardStart.x,artboardStart.y,artboardEnd.x,artboardEnd.y].map(String)])).stdout);
  assert.ok(widths[0]>80 && widths[1]>30 && widths[1]<widths[0]-30,
    `Width preview did not visibly resize the artboard: ${JSON.stringify(widths)}`);
  await key('Escape');await key('s',['Control']);await delay(400);assert.deepEqual(getBoundary(await inspectProject()).sizes.map(s=>s.width),getBoundary(restored).sizes.map(s=>s.width),'Responsive preview changed the saved sizes');
  await click(250,350);await key('i',['Shift']);await delay(250);await click(width-270,90);await delay(350);await shot('picture-gallery');await key('Escape');
  await click(300,700);await key('n',['Control']);await delay(400);assert.equal((await input({action:'inspect'})).window.title,'Desegnos','Home navigation did not leave the editor');await shot('home-with-project');
  if(process.env.GPUI_EDITOR_THEME==='dark') {const pixel=JSON.parse((await exec('python3',['-c',"from PIL import Image;import json,sys;print(json.dumps(Image.open(sys.argv[1]).getpixel((int(sys.argv[2]),int(sys.argv[3])))[:3]))",join(folder,'home-with-project.png'),String(x+40),String(y+700)])).stdout);assert.ok(pixel.every(channel=>channel<80),'Dark appearance did not reach the native editor surface');}
  await input({action:'close'});assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Saved editor did not close cleanly')})]),0);
  await writeFile(join(folder,'result.json'),JSON.stringify({completed:true,window:state.window,checks:['native startup without input','home','website template','layer insertion','undo/redo input','save dialog','native text input','home navigation','saved project name','saved layer name','full-width menu highlight, hover flyouts, and mouse/keyboard activation','rename project dialog','clean native window close','saved layer resize','native resize Undo/Redo saves exact geometry','opacity slider preview, one-step commit and undo','proportional multi-selection resize','Alt drag copy and undo','Shift drag axis lock','in-canvas text commit and cancel','project picture gallery','mixed layer and note deletion and undo','mixed clipboard and undo','mixed resizing and one-step undo','responsive preview preserves saved sizes','idle autosave of latest edit','dock width persistence','dock collapse and restore','website preview screenshot','return from website preview'],verification:'Saved SQLite project content, opacity and one-step undo, and a clean native close asserted; screenshots retained for visual review.'},null,2));
  }
  }
  }
 }finally{
  floatingFixture?.close();
  motionPortal?.kill();
  if ((boundaryOutline || nudge || styledCanvas || process.env.GPUI_EDITOR_MENU_ONLY==='1' || process.env.GPUI_EDITOR_SELECTED_UNDO==='1') && editorPid!==child.pid && child.exitCode===null && child.signalCode===null) {
   try { process.kill(editorPid, 'SIGKILL'); } catch (error) { if (error.code!=='ESRCH') throw error; }
  }
  if(child.exitCode===null){child.kill('SIGTERM');await childExit(child);}log.end();
 }
}
