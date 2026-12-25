//! Code-only diagnostics and token insertion. No command/Project edits are
//! issued here; the sole write is a normal, fenced local InputState edit.
use super::*;
use desegnos_core::{DraftDiagnostic,VarCompletion};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Assistance {
    pub(super) generation:u64,
    pub(super) analysis_ready:bool,
    pub(super) analysis_task:Option<Task<()>>,
    pub(super) diagnostics:Vec<DraftDiagnostic>,
    pub(super) roots:BTreeMap<String,String>,
    pub(super) completion:Option<VarCompletion>,
    pub(super) selected:usize,
    pub(super) dismissed:Option<(u64,Range<usize>)>,
    pub(super) bounds:Rc<Cell<Option<Bounds<Pixels>>>>,
}
impl Assistance{
    pub(super) fn changed(&mut self){
        self.generation=self.generation.wrapping_add(1);
        self.analysis_ready=false;
        self.analysis_task.take();
        self.diagnostics.clear();
        // Retain last parsed authored root list until the new draft parse
        // completes, but never display stale results after a text change.
        self.roots.clear();
        self.completion=None;
        self.selected=0;
    }
    pub(super) fn hide_completion(&mut self){
        self.completion=None; self.selected=0;
    }
    pub(super) fn dismiss_completion(&mut self,range:Option<&Range<usize>>){
        if self.completion.is_some()&&let Some(range)=range{
            self.dismissed=Some((self.generation,range.clone()));
        }
        self.hide_completion();
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Candidate{
    name:String,
    variable:String,
    alias:String,
    value:String,
    swatches:Option<(String,Option<String>)>,
}
fn token_candidates(styles:&desegnos_core::ProjectStyles,roots:&BTreeMap<String,String>,query:&str)->Vec<Candidate>{
    let mut values=BTreeMap::<String,Candidate>::new();
    let mut insert=|name:String,variable:String,alias:String,value:String,swatches:Option<(String,Option<String>)>|{
        values.insert(variable.clone(),Candidate{name,variable,alias,value,swatches});
    };
    for entry in &styles.colours{
        let dark=styles.dark_colour_style(entry.id).map(|v|v.value.clone());
        insert(entry.name.clone(),format!("--colour-{}",entry.id),format!("--token-{}",desegnos_core::token_slug(&entry.name)),
            if let Some(dark)=&dark{format!("{} / {}",entry.value,dark)}else{entry.value.clone()},Some((entry.value.clone(),dark)));
    }
    for entry in styles.tokens.spacing.iter().chain(&styles.tokens.radii).chain(&styles.tokens.shadows){
        let var=format!("--token-{}",desegnos_core::token_slug(&entry.name));
        insert(entry.name.clone(),var.clone(),var,entry.value.clone(),None);
    }
    // Text Styles expose their real generated individual CSS properties.
    for style in &styles.text{
        for (property,label,value) in [
            ("font-family","Font family",style.font_family.clone()),
            ("font-size","Font size",format!("{}px",style.size)),
            ("font-weight","Font weight",style.weight.to_string()),
            ("line-height","Line height",style.line_height.to_string()),
            ("letter-spacing","Letter spacing",format!("{}px",style.letter_spacing)),
            ("font-style","Font style",if style.italic{"italic"}else{"normal"}.into()),
        ]{
            let name=format!("{} · {label}",style.name);
            let variable=format!("--text-{}-{property}",style.id);
            insert(name,variable.clone(),variable,value,None);
        }
    }
    for (variable,value) in roots{
        if let Some(existing)=values.get_mut(variable){
            // Keep the project token's stable name and identity while exposing
            // the authored declaration rather than promising a false value.
            existing.value=format!("CSS: {value}");
            existing.swatches=None;
        }else if let Some(c)=values.values().find(|c|c.alias==*variable).cloned(){
            // A locally declared alias may win over the generated alias;
            // insert its actual authored name as a distinct binding.
            values.insert(variable.clone(),Candidate{name:format!("{} · CSS alias",c.name),variable:variable.clone(),alias:variable.clone(),
                value:value.clone(),swatches:None});
        }else{
            values.insert(variable.clone(),Candidate{name:variable.trim_start_matches("--").to_owned(),variable:variable.clone(),
                alias:variable.clone(),value:value.clone(),swatches:None});
        }
    }
    let lower=query.to_lowercase();
    let terms=lower.split(|c:char|c.is_whitespace()||c=='-').filter(|s|!s.is_empty()).collect::<Vec<_>>();
    let mut result=values.into_values().filter_map(|c|{
        let name=c.name.to_lowercase();let variable=c.variable.to_lowercase();let alias=c.alias.to_lowercase();
        terms.iter().all(|word|name.contains(word)||variable.contains(word)||alias.contains(word))
            .then_some((if name.starts_with(&lower){0}else if variable.trim_start_matches("--").starts_with(&lower)||alias.trim_start_matches("--").starts_with(&lower){1}else{2},c))
    }).collect::<Vec<_>>();
    result.sort_by(|(a,x),(b,y)|a.cmp(b).then_with(||x.name.to_lowercase().cmp(&y.name.to_lowercase())).then_with(||x.variable.cmp(&y.variable)));
    // A bounded viewport (five visible rows), not a truncated index. Keyboard
    // navigation can traverse any matching name without creating many GPUI rows.
    result.into_iter().map(|(_,c)|c).collect()
}

impl AppView{
    pub(super) fn code_layout_read_only(&self)->bool{
        if self.code_scope_changing(){return true}
        let Some((project,page,size))=self.code.layout else{return true};
        if project!=self.session.project().id||self.code.removed_owners.contains(&(project,page,size)){return true}
        if self.request_locks_page(page){return true}
        // A whole source draft can change any layer on this layout, including
        // hidden/unrendered hooks, so inspect the actual request lock scope.
        self.cache.get("inline-edit").is_some_and(|run|{
            run["status"]=="working"&&run["projectId"]==json!(project)&&
                if let Some(targets)=run["lockedElementTargets"].as_array(){
                    targets.iter().any(|target|target["pageId"]==json!(page)&&target["sizeId"]==json!(size))
                }else{
                    run["pageId"]==json!(page)&&run["sizeId"]==json!(size)&&
                    run["lockedElementIds"].as_array().is_some_and(|ids|!ids.is_empty())
                }
        })
    }

    pub(super) fn schedule_code_diagnostics(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(key)=self.code.layout else{return};
        let tab=self.code.tab;
        let Some(editor)=self.code.editors.get_mut(&tab)else{return};
        if editor.assist.analysis_ready||editor.assist.analysis_task.is_some()||tab==Tab::Js{return}
        let generation=editor.assist.generation;
        let input=editor.input.clone();
        let snapshot=input.read(cx).text().clone();
        let source=snapshot.clone();
        let background=cx.background_executor().clone();
        let timer=background.timer(HIGHLIGHT_QUIET);
        editor.assist.analysis_task=Some(cx.spawn_in(window,async move|app,cx|{
            timer.await;
            let (diagnostics,roots)=background.spawn(async move {
                let text=source.to_string();
                if tab==Tab::Css{
                    let parsed=desegnos_core::draft_css_analysis(&text);
                    (parsed.diagnostics,parsed.root_variables)
                }else{(desegnos_core::draft_html_diagnostics(&text),BTreeMap::new())}
            }).await;
            let _=app.update_in(cx,|app,_,cx|{
                if app.code.layout!=Some(key)||app.code.tab!=tab||!app.code.open{return}
                let Some(editor)=app.code.editors.get_mut(&tab)else{return};
                if editor.input!=input||editor.assist.generation!=generation||input.read(cx).text()!=&snapshot{return}
                editor.assist.analysis_task.take();
                editor.assist.analysis_ready=true;
                let changed=editor.assist.diagnostics!=diagnostics||
                    (editor.assist.completion.is_some()&&editor.assist.roots!=roots);
                editor.assist.diagnostics=diagnostics;
                editor.assist.roots=roots;
                if changed{cx.notify();}

            });
        }));
    }
    pub(super) fn sync_code_assistance(&mut self,window:&Window,cx:&App){
        let scope=self.code.layout.map(|key|(key,self.code.tab));
        if self.code.assistance_scope!=scope{
            if let Some((key,tab))=self.code.assistance_scope
                && Some(key)==self.code.layout
                && let Some(editor)=self.code.editors.get_mut(&tab){
                editor.assist.analysis_task.take();
                editor.assist.dismiss_completion(editor.range.as_ref());
            }
            self.code.assistance_scope=scope;
            if let Some(editor)=self.code.editors.get_mut(&self.code.tab){
                editor.assist.analysis_task.take();
                editor.assist.dismiss_completion(editor.range.as_ref());
                editor.range=None;
            }
        }
        if !self.code_popup_allowed(window)
            && let Some(editor)=self.code.editors.get_mut(&self.code.tab){
            editor.assist.dismiss_completion(editor.range.as_ref());
        }
        let _=cx;
    }
    fn code_popup_allowed(&self,window:&Window)->bool{
        self.code_editing(window)&&window.is_window_active()&&!self.code_layout_read_only()
            &&self.modal.is_none()&&!self.choosing_file()&&!self.preview_open()
            &&self.input_router.overlays.is_empty()&&!self.code.cleanup_menu
    }
    fn actual_code_completion_caret(&mut self,window:&mut Window,cx:&mut Context<Self>)->bool{
        let Some(editor)=self.code.editors.get_mut(&Tab::Css)else{return false};
        let now=editor.input.update(cx,|field,cx|{
            let range=field.selected_text_range(true,window,cx)?.range;
            let rope=field.text();
            Some(rope.offset_utf16_to_offset(range.start)..rope.offset_utf16_to_offset(range.end))
        });
        if now!=editor.range||now.as_ref().is_none_or(|r|!r.is_empty()){
            editor.assist.dismiss_completion(editor.range.as_ref());
            cx.notify();return false;
        }
        true
    }
    fn current_candidates(&self,window:&Window)->Option<Vec<Candidate>>{
        if self.code.tab!=Tab::Css||!self.code_popup_allowed(window){return None}
        let editor=self.code.editors.get(&Tab::Css)?;
        let span=editor.assist.completion.as_ref()?;
        if editor.assist.dismissed.as_ref().is_some_and(|(g,r)|*g==editor.assist.generation&&editor.range.as_ref()==Some(r)){return None}
        let roots=&editor.assist.roots;
        let values=token_candidates(&self.session.project().styles,roots,&span.query);
        (!values.is_empty()).then_some(values)
    }
    pub(in crate::app) fn code_completion_key(&mut self,key:&Keystroke,window:&mut Window,cx:&mut Context<Self>)->bool{
        let modifiers=key.modifiers;
        if modifiers.control||modifiers.platform||modifiers.alt||modifiers.shift||modifiers.function
            ||!matches!(key.key.as_str(),"up"|"down"|"escape"|"enter"|"return"|"tab"){return false}
        let Some(candidates)=self.current_candidates(window)else{return false};
        if !self.actual_code_completion_caret(window,cx){return false}
        let editor=self.code.editors.get_mut(&Tab::Css).expect("active CSS");
        match key.key.as_str(){
            "up"=>{editor.assist.selected=editor.assist.selected.saturating_sub(1);}
            "down"=>{editor.assist.selected=(editor.assist.selected+1).min(candidates.len()-1);}
            "escape"=>{
                if let Some(range)=editor.range.clone(){editor.assist.dismissed=Some((editor.assist.generation,range));}
                editor.assist.hide_completion();
            }
            "enter"|"return"|"tab"=>{
                let variable=candidates[editor.assist.selected.min(candidates.len()-1)].variable.clone();
                self.accept_code_token(&variable,window,cx);
            }
            _=>return false,
        }
        cx.notify();
        true
    }
    fn accept_code_token(&mut self,variable:&str,window:&mut Window,cx:&mut Context<Self>){
        let Some(candidates)=self.current_candidates(window)else{return};
        if !candidates.iter().any(|c|c.variable==variable)||!self.actual_code_completion_caret(window,cx){return}
        let editor=self.code.editors.get_mut(&Tab::Css).expect("active CSS");
        let Some(span)=editor.assist.completion.take()else{return};
        let Some(range)=editor.range.clone().filter(|r|r.start==r.end)else{return};
        let input=editor.input.clone();
        let text=input.read(cx).text();
        // The async token search is fenced, but recheck exact caret/span
        // before the write as keyboard/mouse actions can queue a late click.
        if !span.replace.contains(&range.start)&&range.start!=span.replace.end{return}
        let replace=text.offset_to_offset_utf16(span.replace.start)..text.offset_to_offset_utf16(span.replace.end);
        let replacement=if span.append_close{format!("{variable})")}else{variable.to_owned()};
        let caret=span.replace.start+replacement.len();
        editor.assist.dismissed=Some((editor.assist.generation.wrapping_add(1),caret..caret));
        input.update(cx,|field,cx|field.replace_text_as_edit(replace,&replacement,window,cx));
        window.focus(&editor.focus);
        cx.notify();
    }
    pub(super) fn render_diagnostic_row(&self,cx:&Context<Self>)->Option<AnyElement>{
        let editor=self.code.editors.get(&self.code.tab)?;
        let d=editor.assist.diagnostics.first()?;
        let tab=self.code.tab;let key=self.code.layout?;
        let generation=editor.assist.generation;
        let input=editor.input.clone();
        let offset=d.offset.min(input.read(cx).text().len());
        let position=input.read(cx).text().offset_to_position(offset);
        let count=editor.assist.diagnostics.len().saturating_sub(1);
        let message=format!("Line {}, Col {}: {}",position.line+1,position.character+1,d.message);
        let t=crate::theme::tokens(cx);
        Some(div().id("code-first-diagnostic").w_full().min_h(px(29.)).flex_shrink_0()
            .px(px(8.)).py(px(4.)).flex().items_center().gap(px(6.))
            .border_b_1().border_color(t.notice_error_border).bg(t.danger_tint).text_color(t.danger)
            .text_size(px(crate::theme::TEXT_XS)).cursor_pointer().focusable().tab_stop(true)
            .focus(|d|d.border_color(t.accent))
            .tooltip(crate::ui::tip(message.clone()))
            .child(div().flex_1().min_w(px(0.)).truncate().child(message))
            .when(count>0,|d|d.child(div().flex_none().child(format!("+{count}"))))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if matches!(e.keystroke.key.as_str(),"enter"|"return"|"space") {
                    s.jump_code_diagnostic(key,tab,generation,offset,w,cx);cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move|s,_,w,cx|s.jump_code_diagnostic(key,tab,generation,offset,w,cx)))
            .into_any_element())
    }
    fn jump_code_diagnostic(&mut self,key:EditorKey,tab:Tab,generation:u64,offset:usize,window:&mut Window,cx:&mut Context<Self>){
        if !self.code.open||self.code.layout!=Some(key)||self.code.tab!=tab{return}
        let Some(editor)=self.code.editors.get_mut(&tab).filter(|e|e.assist.generation==generation)else{return};
        let position=editor.input.read(cx).text().offset_to_position(offset);
        editor.assist.hide_completion();
        editor.input.update(cx,|field,cx|{
            field.set_cursor_position(position,window,cx);
            field.scroll_position_to_top(position,cx);
        });
        cx.notify();
    }
    pub(super) fn render_token_popup(&mut self,width:f32,header_height:f32,window:&mut Window,cx:&mut Context<Self>)->Option<AnyElement>{
        let candidates=self.current_candidates(window)?;
        let pane_left=f32::from(window.viewport_size().width)-self.dock_width(f64::from(window.viewport_size().width))as f32-width;
        let editor=self.code.editors.get_mut(&Tab::Css)?;
        let selected=editor.assist.selected.min(candidates.len()-1);
        let rows=5usize;
        let first=selected.saturating_sub(rows-1).min(candidates.len().saturating_sub(rows));
        let count=rows.min(candidates.len());
        let total=candidates.len();
        let panel_width=(width-16.).min(320.).max(100.);
        let screen_height=f32::from(window.viewport_size().height);
        let pane_height=(screen_height-TOP as f32-crate::theme::STATUS_BAR_HEIGHT).max(80.);
        let popup_height=30.+count as f32*38.;
        let caret=editor.range.as_ref()?.start;
        let utf16=editor.input.read(cx).text().offset_to_offset_utf16(caret);
        let point=editor.assist.bounds.get().and_then(|bounds|editor.input.update(cx,|field,cx|field.bounds_for_range(utf16..utf16,bounds,window,cx)));
        let (left,top)=point.map(|point|{
            let x=(f32::from(point.origin.x)-pane_left).clamp(8.,(width-panel_width-8.).max(8.));
            let below=f32::from(point.origin.y+point.size.height)-TOP as f32+4.;
            let y=if below+popup_height<=pane_height{below}else{f32::from(point.origin.y)-TOP as f32-popup_height-4.};
            (x,y.clamp(header_height,(pane_height-popup_height-6.).max(header_height)))
        }).unwrap_or((8.,(pane_height-popup_height-6.).max(header_height)));
        let t=crate::theme::tokens(cx);
        let mut popup=div().id("code-token-completion").absolute().left(px(left)).top(px(top)).w(px(panel_width))
            .max_h(px((pane_height-header_height-4.).max(40.))).overflow_hidden().occlude().rounded(px(crate::theme::RADIUS_MD))
            .border_1().border_color(t.border).bg(t.surface_raised).shadow_md()
            .on_mouse_down(MouseButton::Left,|_,window,cx|{window.prevent_default();cx.stop_propagation();})
            .on_scroll_wheel(cx.listener(move|s,e:&ScrollWheelEvent,_,cx|{
                if let Some(editor)=s.code.editors.get_mut(&Tab::Css){
                    let delta=e.delta.pixel_delta(px(20.));
                    let step=if f32::from(delta.y)<0.{1}else{-1};
                    editor.assist.selected=(editor.assist.selected as i32+step).clamp(0, (total-1)as i32)as usize;
                }
                cx.stop_propagation();cx.notify();
            }))
            .child(div().h(px(28.)).px(px(8.)).flex().items_center().justify_between()
                .border_b_1().border_color(t.border).text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                .child("Variables").child(format!("{} / {}",selected+1,candidates.len())));
        for (index,c) in candidates.iter().enumerate().skip(first).take(count){
            let variable=c.variable.clone();
            let mut row=div().id(SharedString::from(format!("code-token-{index}"))).w_full().h(px(38.))
                .px(px(6.)).gap(px(6.)).flex().items_center().cursor_pointer()
                .when(index==selected,|d|d.bg(t.selected)).hover(move|d|d.bg(t.surface_muted))
                .tooltip(crate::ui::tip(format!("{} · {}",c.variable,c.value)));
            if let Some((light,dark))=&c.swatches{
                row=row.child(div().size(px(22.)).flex_none().flex().overflow_hidden()
                    .rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(t.border)
                    .child(div().flex_1().h_full().bg(color(light)))
                    .when_some(dark.as_ref(),|d,dark|d.child(div().flex_1().h_full().bg(color(dark)))));
            }
            row=row.child(div().flex_1().min_w(px(0.)).flex().flex_col()
                .child(div().truncate().text_size(px(crate::theme::TEXT_SM)).text_color(t.text).child(c.name.clone()))
                .child(div().truncate().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child(c.value.clone())))
                .on_click(cx.listener(move|s,_,w,cx|s.accept_code_token(&variable,w,cx)));
            popup=popup.child(row);
        }
        Some(popup.into_any_element())
    }
}

#[cfg(test)]
mod tests{
    use super::token_candidates;
    use std::collections::BTreeMap;
    use uuid::Uuid;
    #[test]
    fn candidate_names_values_are_live_scoped_and_exact_identifiers(){
        let mut styles=desegnos_core::ProjectStyles::default();
        let id=Uuid::new_v4();
        styles.colours.push(desegnos_core::ColourStyle{id,name:"Brand Primary".into(),value:"#aa4488".into()});
        styles.tokens.spacing.push(desegnos_core::TokenEntry{id:Uuid::new_v4(),name:"Wide gap".into(),value:"16px".into()});
        let roots=BTreeMap::from([("--own".into(),"24px".into()),(format!("--colour-{id}"),"purple".into())]);
        let brand=token_candidates(&styles,&roots,"Brand pri");
        assert_eq!(brand.len(),1);assert_eq!(brand[0].variable,format!("--colour-{id}"));
        assert_eq!(brand[0].value,"CSS: purple");
        assert_eq!(token_candidates(&styles,&roots,"token-wide")[0].value,"16px");
        assert_eq!(token_candidates(&styles,&roots,"own")[0].variable,"--own");
        styles.colours[0].name="New brand".into();
        assert!(token_candidates(&styles,&BTreeMap::new(),"primary").is_empty());
        assert_eq!(token_candidates(&styles,&BTreeMap::new(),"New brand")[0].value,"#aa4488");
        assert!(token_candidates(&desegnos_core::ProjectStyles::default(),&BTreeMap::new(),"brand").is_empty());
    }
}
