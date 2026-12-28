use super::view::{FIT_MAX_ZOOM, FIT_PADDING};
use super::*;
use desegnos_core::{PlayAction, PointerSource, SlideTransition, SlideTransitionKind};

#[derive(Clone)]
pub(super) struct OutgoingSlide {
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub world_rect: Rect,
    pub background: String,
    pub images: [Option<super::canvas_pane::BrowserImage>; 2],
}

#[derive(Clone)]
pub(super) struct ActiveSlideTransition {
    pub id: u64,
    pub kind: SlideTransitionKind,
    pub duration: Duration,
    pub forward: bool,
    pub outgoing: OutgoingSlide,
    pub queued_at: Instant,
    pub started_at: Option<Instant>,
}

fn ease_slide_transition(raw: f64) -> f64 {
    let t = raw.clamp(0.0, 1.0);
    // Smooth cubic ease-in-out for natural presentation pacing.
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

fn resolve_slide_transition_for_navigation(
    project: &Project,
    from_page: Uuid,
    to_page: Uuid,
) -> Option<(SlideTransition, bool)> {
    if from_page == to_page {
        return None;
    }
    let slides: Vec<Uuid> = project
        .pages
        .iter()
        .filter(|p| p.output == desegnos_core::OutputType::Slide)
        .map(|p| p.id)
        .collect();
    let from_idx = slides.iter().position(|&id| id == from_page)?;
    let to_idx = slides.iter().position(|&id| id == to_page)?;
    let forward = to_idx > from_idx;
    let owner_page = if forward { to_page } else { from_page };
    let transition = project
        .styles
        .slide_deck
        .transitions
        .get(&owner_page)
        .copied()?;
    Some((transition, forward))
}

struct PlayEditorContext {
    project: Uuid,
    owner: Option<Uuid>,
    epoch: u64,
    tool: &'static str,
    artwork_mode: artwork_transform::Mode,
    needs_fit: bool,
    selected: Option<(Uuid,Uuid,Uuid)>,
    additional: BTreeSet<(Uuid,Uuid,Uuid)>,
    selected_items: BTreeSet<CanvasItem>,
    boundary: Option<(Uuid,Uuid)>,
    selected_boundary: Option<(Uuid,Uuid)>,
    additional_boundaries: BTreeSet<(Uuid,Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
}
pub(super) struct Play {
    editor: Option<PlayEditorContext>,
    pub id:Uuid,
    pub boundary: Uuid,
    pub size: Uuid,
    pub hidden: BTreeMap<Uuid, bool>,
    pub swaps: BTreeMap<Uuid, Uuid>,
    pub generation: u64,
    pub camera: [f64; 3],
    pub notes_open: bool,
    parked: BTreeMap<(Uuid,Uuid),(BTreeMap<Uuid,bool>,BTreeMap<Uuid,Uuid>)>,
    swap_notice: Option<String>,
    pub transition: Option<ActiveSlideTransition>,
    pub transition_seq: u64,
}

impl Play {
    fn select_layout(&mut self,page:Uuid,size:Uuid){
        if (self.boundary,self.size)==(page,size){return;}
        let old=(self.boundary,self.size);
        self.parked.insert(old,(std::mem::take(&mut self.hidden),std::mem::take(&mut self.swaps)));
        let (hidden,swaps)=self.parked.remove(&(page,size)).unwrap_or_default();
        self.hidden=hidden;self.swaps=swaps;self.boundary=page;self.size=size;
    }
}
#[cfg(test)]
fn slide_number_badge_text(project: &Project, active_page: Uuid) -> Option<String> {
    if !project.styles.slide_deck.show_slide_numbers {
        return None;
    }
    let slides: Vec<Uuid> = project
        .pages
        .iter()
        .filter(|page| page.output == OutputType::Slide)
        .map(|page| page.id)
        .collect();
    let index = slides.iter().position(|&id| id == active_page)?;
    Some(format!("{} / {}", index + 1, slides.len()))
}

#[cfg(test)]
fn master_slide_for_page(project: &Project, page_id: Uuid) -> Option<Uuid> {
    let active_page = project.page(page_id).ok()?;
    if active_page.output != OutputType::Slide {
        return None;
    }
    let master_id = project.styles.slide_deck.master_page_id?;
    if master_id == page_id {
        return None;
    }
    project
        .pages
        .iter()
        .find(|p| p.id == master_id && p.output == OutputType::Slide)
        .map(|p| p.id)
}

fn find(elements: &[Element], id: Uuid) -> Option<&Element> {
    for e in elements {
        if e.id == id {
            return Some(e);
        }
        if let Some(e) = find(&e.children, id) {
            return Some(e);
        }
    }
    None
}
fn may_supply_swap_source(
    project: &Project,
    elements: &[Element],
    needed: &BTreeSet<Uuid>,
) -> bool {
    elements.iter().any(|element| {
        needed.contains(&element.id)
            || match element.link.and_then(|id| project.linked.get(&id)) {
                Some(definition) => {
                    !definition.master.children.is_empty()
                        && needed
                            .iter()
                            .any(|id| id.as_bytes()[..12] == element.id.as_bytes()[..12])
                }
                None => may_supply_swap_source(project, &element.children, needed),
            }
    })
}

fn needed_swap_sources(
    elements: &[Element],
    swaps: &BTreeMap<Uuid, Uuid>,
    needed: &mut BTreeSet<Uuid>,
) {
    for element in elements {
        if let Some(source) = swaps.get(&element.id) {
            needed.insert(*source);
        }
        needed_swap_sources(&element.children, swaps, needed);
    }
}

fn swap_sources(project: &Project, mut needed: BTreeSet<Uuid>) -> BTreeMap<Uuid, Element> {
    let mut sources = BTreeMap::new();
    for page in &project.pages {
        if needed.is_empty() {
            break;
        }
        for size in &page.sizes {
            if needed.is_empty() {
                break;
            }
            let in_document = size.document_source().and_then(|code| code.layer_index().ok())
                .is_some_and(|index| needed.iter().any(|&id| index.get(id).is_some()));
            if !in_document && !may_supply_swap_source(project, &size.elements(), &needed) {
                continue;
            }
            let elements = desegnos_core::editor_layout_elements(project, page, size.id);
            needed.retain(|id| match find(&elements, *id) {
                Some(source) => {
                    sources.insert(*id, source.clone());
                    false
                }
                None => true,
            });
        }
    }
    sources
}

fn set_visibility(play: &mut Play, element: Uuid, hidden: bool) -> bool {
    if play.hidden.get(&element) == Some(&hidden) {
        return false;
    }
    play.hidden.insert(element, hidden);
    true
}

fn apply_play(elements: &mut [Element], sources: &BTreeMap<Uuid, Element>, play: &Play) {
    fn synthetic(elements: &mut [Element], target: Uuid) {
        for (index, e) in elements.iter_mut().enumerate() {
            let digest = desegnos_core::digest(format!("play:{target}:{index}").as_bytes());
            e.id = Uuid::parse_str(&digest[..32]).expect("digest id");
            synthetic(&mut e.children, e.id);
        }
    }

    for e in elements {
        if let Some(hidden) = play.hidden.get(&e.id) {
            e.visible = !*hidden;
        }
        if let Some(source) = play.swaps.get(&e.id).and_then(|id| sources.get(id)) {
            e.text = source.text.clone();
            e.image = source.image;
            e.url = source.url.clone();
            e.kind = source.kind.clone();
            e.style = source.style.clone();
            e.children = source.children.clone();
            synthetic(&mut e.children, e.id);
            continue;
        }
        apply_play(&mut e.children, sources, play);
    }
}

/// Native Play owns only deterministic actions scoped to this artboard.
pub(super) fn native_play_sources(project:&Project,page:Uuid,size:Uuid)->Vec<Uuid>{
    let roots:Vec<_>=project.pointers.iter().filter_map(|p|{
        let PointerSource::Element{page_id,element_id,size_id}=p.from else{return None};
        (page_id==page&&size_id.is_none_or(|id|id==size)&&p.play.is_some()&&!p.is_broken(project)).then_some(element_id)
    }).collect();
    let mut ids:BTreeSet<_>=roots.iter().copied().collect();
    if let Some(index)=project.page(page).ok().and_then(|p|p.size(size)).and_then(|l|l.code()).and_then(|c|c.layer_index().ok()){
        if let Ok(subtree)=index.editor_subtree(&roots){ids.extend(subtree);}
    }
    ids.into_iter().collect()
}
pub(super) fn project_with_play_state(project: &Project, play: &Play) -> Project {
    let mut working = project.clone();
    // Native actions are dispatched by the trusted browser click receipt,
    // not also by a previously exported generated behaviour program.
    if let Some(record)=working.last_export.as_mut(){
        record.behaviours.retain(|id,_|!project.pointers.iter().any(|p|p.id==*id&&p.play.is_some()
            &&matches!(p.from,PointerSource::Element{page_id,size_id,..}
                if page_id==play.boundary&&size_id.is_none_or(|id|id==play.size))));
    }
    if play.hidden.is_empty() && play.swaps.is_empty() {
        return working;
    }
    let Ok(page) = project.page(play.boundary) else {
        return working;
    };
    let Some(layout) = page.size(play.size) else { return working };
    let mut legacy_elements = layout.document_source().is_none().then(||
        desegnos_core::resolve_layout_elements(project, page, play.size));
    let mut needed = BTreeSet::new();
    if !play.swaps.is_empty() {
        if let Some(elements) = &legacy_elements {
            needed_swap_sources(elements, &play.swaps, &mut needed);
        }
        if legacy_elements.as_ref().is_none_or(|elements| elements.is_empty())
            && let Some(index) = layout.code().and_then(|code| code.layer_index().ok())
        {
            needed.extend(play.swaps.iter().filter_map(|(target, source)|
                index.get(*target).is_some().then_some(*source),
            ));
        }
    }
    let sources = swap_sources(project, needed);
    if let Some(elements) = &mut legacy_elements {
        apply_play(elements, &sources, play);
    }

    if let Some(target_page) = working.pages.iter_mut().find(|p| p.id == play.boundary)
        && let Some(target_size) = target_page.size_mut(play.size)
    {
        if let Some(elements) = legacy_elements
            && let Some(roots) = target_size.legacy_model_mut()
        {
            *roots = elements.into();
        }
        if let Some(mut code) = target_size.code().cloned() {
            if !play.hidden.is_empty() {
                let mut rules = String::from("\n/* desegnos-play-state */\n");
                let mut shown_ids = Vec::new();
                let index = (!code.logical_groups().is_empty())
                    .then(|| code.layer_index().ok()).flatten();
                let hidden_by_group = |id| {
                    let Some(index) = &index else { return false };
                    let mut current = index.editor_parent(id);
                    while let Some(parent) = current {
                        if index.logical_members(parent).is_some()
                            && play.hidden.get(&parent).copied()
                                .unwrap_or_else(|| index.hides_logical_members(parent))
                        {
                            return true;
                        }
                        current = index.editor_parent(parent);
                    }
                    false
                };
                for (&id, &hidden) in &play.hidden {
                    if code.logical_groups().contains_key(&id) {
                        if let Ok(draft) = desegnos_core::document_group_play_visibility(&code, id, !hidden) {
                            code = draft;
                        }
                        continue;
                    }
                    if hidden {
                        rules.push_str(&format!(
                            "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{display:none!important;}}\n"
                        ));
                    } else if !hidden_by_group(id) {
                        // A child Show must not defeat its ancestor's Hide.
                        rules.push_str(&format!(
                            "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{visibility:visible!important;}}\n"
                        ));
                        shown_ids.push(id.to_string());
                    }
                }
                code.css.push_str(&rules);
                if !shown_ids.is_empty() {
                    let payload = serde_json::to_string(&shown_ids).unwrap_or_else(|_| "[]".into());
                    code.js.push_str(&format!(
                        r#"
/* desegnos-play-show */
(()=>{{
  const ids={payload};
  const testResolvesNone=(el,expr)=>{{
    if(expr==='none')return true;
    if(!expr.includes('var('))return false;
    const prevVal=el.style.getPropertyValue('display');
    const prevPrio=el.style.getPropertyPriority('display');
    let isNone=false;
    try{{
      el.style.setProperty('display',expr,'important');
      isNone=getComputedStyle(el).display==='none';
    }}catch{{}}
    if(prevVal)el.style.setProperty('display',prevVal,prevPrio);
    else el.style.removeProperty('display');
    return isNone;
  }};
  const resolveAuthoredDisplay=(el)=>{{
    const disabled=[];
    const candidates=[];
    const walk=(rules)=>{{
      for(const r of rules){{
        if(r.style){{
          try{{
            const d=r.style.getPropertyValue('display').trim();
            if(d){{
              if(d==='none'){{
                disabled.push([r.style,d,r.style.getPropertyPriority('display')]);
                r.style.removeProperty('display');
              }}else if(d.includes('var(')){{
                candidates.push([r.style,d,r.style.getPropertyPriority('display')]);
              }}
            }}
          }}catch{{}}
        }}
        if(r.cssRules){{
          try{{walk(r.cssRules);}}catch{{}}
        }}
      }}
    }};
    for(const sheet of document.styleSheets){{
      try{{if(sheet.cssRules)walk(sheet.cssRules);}}catch{{}}
    }}
    let computed=getComputedStyle(el).display;
    if(computed==='none'&&candidates.length){{
      for(let i=candidates.length-1;i>=0&&computed==='none';i--){{
        const [st,val,prio]=candidates[i];
        try{{
          st.removeProperty('display');
          const after=getComputedStyle(el).display;
          if(after!=='none'){{
            disabled.push([st,val,prio]);
            computed=after;
          }}else if(testResolvesNone(el,val)){{
            disabled.push([st,val,prio]);
          }}else{{
            st.setProperty('display',val,prio);
          }}
        }}catch{{
          try{{st.setProperty('display',val,prio);}}catch{{}}
        }}
      }}
    }}
    for(const [st,val,prio] of disabled){{
      try{{st.setProperty('display',val,prio);}}catch{{}}
    }}
    if(computed&&computed!=='none')return computed;
    const cs=getComputedStyle(el);
    if(cs.gridTemplateColumns!=='none'||cs.gridTemplateRows!=='none')return 'grid';
    return 'block';
  }};
  const apply=()=>{{
    for(const id of ids){{
      const el=document.querySelector(`[data-d="${{id}}"],[data-desegnos-id="${{id}}"]`);
      if(!el)continue;
      if(el.hasAttribute('hidden'))el.removeAttribute('hidden');
      const inlineDisp=el.style.getPropertyValue('display').trim();
      if(getComputedStyle(el).display==='none'&&inlineDisp&&testResolvesNone(el,inlineDisp)){{
        el.style.removeProperty('display');
      }}
      if(getComputedStyle(el).display==='none'){{
        el.style.setProperty('display',resolveAuthoredDisplay(el),'important');
      }}
    }}
  }};
  const scheduleApply=()=>{{
    const hasPendingSheets=[...document.querySelectorAll('link[rel~="stylesheet"][href]')].some(l=>!l.sheet);
    if(document.readyState!=='complete'||hasPendingSheets){{
      window.addEventListener('load',apply,{{once:true}});
    }}else{{
      apply();
    }}
  }};
  if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',scheduleApply,{{once:true}});
  else scheduleApply();
}})();
"#
                    ));
                }
            }
            if !play.swaps.is_empty() {
                let mut swaps_json = Vec::new();
                for (&target_id, &source_id) in &play.swaps {
                    let Some(source) = sources.get(&source_id) else {
                        continue;
                    };
                    let image_uri = source
                        .image
                        .and_then(|pic_id| project.pictures.get(&pic_id))
                        .map(|pic| pic.data_uri().to_string());
                    // Keep the source's native responsive unit (or plain
                    // authored CSS radius), not a parsed pixel approximation.
                    let radius = project.pages.iter().flat_map(|page| page.sizes.iter())
                        .find_map(|layout| {
                            let code = layout.document_source()?;
                            code.layer_index().ok()?.get(source_id)?;
                            desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                                code, source_id, "border-radius", f64::from(layout.width),
                            ).filter(|value| !value.contains("var(")
                                || (value.matches("var(").count() == 1 && value.contains("var(--desegnos-unit")))
                        }).unwrap_or_else(|| format!("{}px", source.style.radius));
                    let Ok(detached) = desegnos_core::detached_native_play_swap(project,target_id,source_id)
                        else { continue };
                    swaps_json.push(serde_json::json!({
                        "target": target_id.to_string(),
                        "source": source_id.to_string(),
                        "text": source.text,
                        "fill": source.style.fill,
                        "color": source.style.text_style.color,
                        "opacity": source.style.opacity,
                        "radius": radius,
                        "image": image_uri,
                        "detached": detached,
                    }));
                }
                if !swaps_json.is_empty() {
                    let payload = serde_json::to_string(&swaps_json).unwrap_or_else(|_| "[]".into());
                    code.js.push_str(&format!(r#"
/* desegnos-play-swaps */
(()=>{{
  const swaps={payload};
  const pick=id=>document.querySelector(`[data-d="${{id}}"],[data-desegnos-id="${{id}}"]`);
  const kind=el=>el?.getAttribute('data-desegnos-editor-kind')??el?.getAttribute('data-d-kind');
  const paintBox=el=>el?.localName==='div'&&kind(el)==='box'&&el.childNodes.length===0;
  const nativeComposite=el=>el?.getAttribute('data-desegnos-play-composite')==='native';
  const passiveAttributes=el=>![...el.attributes].some(attr=>
    attr.name.startsWith('on')||attr.localName==='href');
  const staticImage=el=>el.localName==='img'&&kind(el)==='image'&&passiveAttributes(el)
    && !el.hasAttribute('srcset')&&/^(?:\.\.\/)*assets\/[0-9a-f]{{32}}\.(?:png|jpg)$/i.test(el.getAttribute('src')??'');
  const staticNode=el=>el.localName==='div'&&['box','group','ellipse','text','line','path'].includes(kind(el))
    && passiveAttributes(el)
    && (kind(el)==='text'&&el.children.length===0
      || ![...el.childNodes].some(node=>node.nodeType===3&&node.textContent.trim()));
  // A native unlinked button is static authored content for Swap:
  // preserve its actual tag and text, with no form submission or new hook.
  const staticButton=el=>el.localName==='button'&&kind(el)==='button'
    && passiveAttributes(el)&&el.getAttribute('type')==='button'
    && !el.children.length&&!el.hasAttribute('form')&&!el.hasAttribute('formaction');
  const svgPrimitive=el=>{{
    if(el.namespaceURI!=='http://www.w3.org/2000/svg'||!passiveAttributes(el))return false;
    const shape=el.localName==='svg'?el:el.parentElement;
    if(shape?.localName!=='svg'||shape.children.length!==1)return false;
    const leaf=shape.firstElementChild;
    return ['line','path'].includes(leaf.localName)&&kind(shape.parentElement)===leaf.localName
      && !leaf.children.length&&(el===shape||el===leaf);
  }};
  const composite=el=>nativeComposite(el)&&staticNode(el)&&['box','group'].includes(kind(el))
    && [...el.querySelectorAll('*')].every(child=>!child.id&&(staticNode(child)||staticImage(child)||staticButton(child)||svgPrimitive(child)));
  const paintProperties=['background-color','background-image','background-size','background-position','background-repeat','background-origin','background-clip',
    'border-top-width','border-top-style','border-top-color','border-right-width','border-right-style','border-right-color',
    'border-bottom-width','border-bottom-style','border-bottom-color','border-left-width','border-left-style','border-left-color',
    'border-top-left-radius','border-top-right-radius','border-bottom-left-radius','border-bottom-right-radius','box-shadow','opacity'];
  const remotePaintNode=(node,target,state)=>{{
    const element=document.createElement(node.tag);
    element.dataset.desegnosPlayChild=`play-${{target}}-${{state.next++}}`;
    for(const [key,value] of node.attributes)element.setAttribute(key,value);
    element.style.setProperty('box-sizing','border-box');
    for(const [key,value] of node.declarations)element.style.setProperty(key,value,'important');
    if(node.svg){{
      const ns='http://www.w3.org/2000/svg';
      const svg=document.createElementNS(ns,'svg');
      const leaf=document.createElementNS(ns,node.svg.leaf_tag);
      for(const [key,value] of node.svg.attributes)svg.setAttribute(key,value);
      for(const [key,value] of node.svg.leaf_attributes)leaf.setAttribute(key,value);
      svg.appendChild(leaf);element.appendChild(svg);
    }}else if(typeof node.text==='string')element.textContent=node.text;
    else element.replaceChildren(...remoteChildren(node,target,state));
    return element;
  }};
  // The generated source may contain whitespace between elements. Keep
  // those text nodes as well: they affect pre-wrap and textContent even
  // when the child artwork is absolutely positioned.
  const remoteChildren=(node,target,state)=>{{
    const children=[];
    if(node.leading)children.push(document.createTextNode(node.leading));
    for(const child of node.children){{
      children.push(remotePaintNode(child,target,state));
      if(child.trailing)children.push(document.createTextNode(child.trailing));
    }}
    return children;
  }};
  const apply=()=>{{
    // Snapshot all sources before any target is touched, including A→B→C.
    const paints=swaps.map(s=>{{
      const from=pick(s.source), to=pick(s.target);
      if(!from&&to?.localName==='div'&&['box','group'].includes(kind(to))
        &&to.getAttribute('data-desegnos-native-swap-paint')==='box'&&s.detached){{
        const state={{next:0}};
        return {{children:remoteChildren(s.detached,s.target,state),paint:s.detached.paint}};
      }}
      const moveChildren=composite(from)&&composite(to)&&from!==to&&!from.contains(to)&&!to.contains(from);
      if(!moveChildren&&(!paintBox(from)||!paintBox(to)))return null;
      const css=getComputedStyle(from);
      const children=moveChildren?[...from.childNodes].map(node=>node.cloneNode(true)):null;
      if(children){{
        let sequence=0;
        const visit=(el,original)=>{{
          if(el.nodeType!==1)return;
          const synthetic=`play-${{s.target}}-${{sequence++}}`;
          if(el.hasAttribute('data-d')||el.hasAttribute('data-desegnos-id')){{
            el.setAttribute('data-desegnos-play-child',synthetic);
            // Native reset applies through the hooks we're about to remove.
            // Keep the original outer sizing when a copied child has borders.
            const originalStyle=getComputedStyle(original);
            el.style.setProperty('box-sizing',originalStyle.boxSizing);
            // A button has a nonzero UA border and system font after its
            // native reset hook is removed. Preserve the actual donor values
            // computed in this same canvas (and therefore the same units).
            if(staticButton(original)){{
              for(const key of ['appearance','font-family','font-size','font-weight','font-style',
                'line-height','letter-spacing','padding-top','padding-right','padding-bottom','padding-left',
                ...['top','right','bottom','left'].flatMap(side=>['width','style','color'].map(part=>`border-${{side}}-${{part}}`))])
                el.style.setProperty(key,originalStyle.getPropertyValue(key));
            }}
          }}
          // Transient children are paint, not individually pickable editor
          // hooks. Clicks must reach the target group's original Play action.
          for(const key of ['data-d','data-desegnos-id','data-desegnos-pointer','data-desegnos-play-composite'])
            el.removeAttribute(key);
          [...el.children].forEach((child,index)=>visit(child,original.children[index]));
        }};
        children.forEach((child,index)=>visit(child,from.childNodes[index]));
      }}
      return {{children,paint:paintProperties.map(key=>[key,css.getPropertyValue(key)])}};
    }});
    for(let i=0;i<swaps.length;i++){{
      const s=swaps[i];
      let el=pick(s.target);
      if(!el)continue;
      if(!paints[i]&&(s.detached||nativeComposite(el)||nativeComposite(pick(s.source))))continue;
      if(paints[i]){{
        for(const [key,value] of paints[i].paint)el.style.setProperty(key,value,'important');
        if(paints[i].children)el.replaceChildren(...paints[i].children);
        continue;
      }}
      if(!s.image&&el.tagName==='IMG'){{
        const box=document.createElement('div');
        for(const attr of el.attributes)if(attr.name!=='src'&&attr.name!=='srcset'&&attr.name!=='alt')box.setAttribute(attr.name,attr.value);
        el.replaceWith(box);el=box;
      }}
      if(s.image){{
        el.style.setProperty('background','none','important');
        let img=el.tagName==='IMG'?el:el.querySelector('img');
        if(!img){{el.textContent='';img=document.createElement('img');img.style.width='100%';img.style.height='100%';img.style.objectFit='cover';el.appendChild(img);}}
        img.src=s.image;
      }}else{{
        el.style.setProperty('background-image','none','important');
        if(s.fill!=null)el.style.setProperty('background',s.fill,'important');
        if(typeof s.text==='string')el.textContent=s.text;
      }}
      if(s.color)el.style.setProperty('color',s.color,'important');
      if(typeof s.opacity==='number')el.style.setProperty('opacity',String(s.opacity),'important');
      if(typeof s.radius==='string')el.style.setProperty('border-radius',s.radius,'important');
    }}
  }};
  if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',apply,{{once:true}});
  else apply();
}})();
"#));
                }
            }
            if let Ok(snapshot) = target_size.with_play_preview_code(code,&play.hidden) {
                *target_size = snapshot;
            }
        }
    }
    working
}

impl AppView {
    pub(super) fn presenting(&self) -> bool {
        self.play.as_ref().is_some_and(|play| {
            self.session
                .project()
                .page(play.boundary)
                .is_ok_and(|p| p.output == desegnos_core::OutputType::Slide)
        })
    }
    pub(super) fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cache.remove("playing-preview").is_some() {
            self.close_preview_cef();
            self.preview_url = None;
            self.invoke("close_preview", json!({}), cx);
            return;
        }
        if self.play.is_some() {
            self.restore_play_editor_context(self.session.project().id);
            self.refresh();
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        let target = self.boundary_target(|project| {
            project
                .pages
                .iter()
                .find(|p| p.id == project.home_page_id)
                .or_else(|| project.pages.first())
        });
        self.close_preview_cef();
        self.preview_url = None;
        self.invoke("close_preview", json!({}), cx);
        let Some((boundary, size)) = target else {
            return;
        };
        if self.cef_inline_editing() {
            self.inline_deferred_mode = Some(("play", self.session.project().id));
            self.commit_inline_text(cx);
            return;
        }
        self.flush_properties(cx);
        if self.has_pending_edit_project() {
            self.deferred_mode_after_edit = Some(("play", self.session.project().id));
            return;
        }
        self.prepare_mode_or_tool_transition(cx);
        if self.project_find_open() {
            self.cache.insert("project-find-open".into(), json!(false));
        }
        let needs_browser = self
            .session
            .project()
            .page(boundary)
            .is_ok_and(|page| page.output == desegnos_core::OutputType::Webpage)
            && (self.session.project().pages.iter().any(|page| {
                page.output == desegnos_core::OutputType::Webpage
                    && page.sizes.iter().any(|layout| layout.document_source().is_some_and(
                        |code| code.html.contains("data-d-appear-on-scroll")))
            }) || self.session.project().pointers.iter().any(|p| {
                if p.has_builtin_web_action() {
                    if !p.is_broken(self.session.project()) {
                        return true;
                    }
                    if p.scroll_to_section().is_some()
                        && let PointerSource::Element {
                            page_id,
                            size_id,
                            element_id,
                        } = p.from
                    {
                        return self.session.project().page(page_id).is_ok_and(|pg| {
                            pg.output == desegnos_core::OutputType::Webpage
                                && pg
                                    .size(size_id.unwrap_or_else(|| pg.base_size_id()))
                                    .and_then(|s| s.code())
                                    .and_then(|c| c.layer_index().ok())
                                    .is_some_and(|idx| idx.get(element_id).is_some())
                        });
                    }
                    return false;
                }
                if !matches!(p.from,PointerSource::Element{page_id,..}|PointerSource::Boundary{page_id,..} if page_id==boundary) || p.kind != desegnos_core::PointerKind::Change {
                    return false;
                }
                let self_target = match (&p.from, &p.to) {
                    (
                        PointerSource::Element {
                            page_id: a,
                            element_id: x,
                            ..
                        },
                        desegnos_core::PointerTarget::Element {
                            page_id: b,
                            element_id: y,
                            ..
                        },
                    ) => a == b && x == y,
                    (
                        PointerSource::Boundary { page_id: a, .. },
                        desegnos_core::PointerTarget::Boundary { page_id: b, .. },
                    ) => a == b,
                    _ => false,
                };
                self_target || p.play.is_none() || p.has_builtin_web_action()
            }));
        if needs_browser {
            self.boundary = Some((boundary, size));
            self.preview(window, cx);
            self.cache.insert("playing-preview".into(), json!(true));
            return;
        }
        self.cancel_active_gesture(window,cx);
        let editor=PlayEditorContext{
            project:self.session.project().id,owner:self.request_owner_id(),epoch:self.input_router.tab_epoch(),
            tool:self.tool,artwork_mode:self.artwork_mode,needs_fit:self.needs_fit,
            selected:self.selected,additional:self.additional.clone(),selected_items:self.selected_items.clone(),
            boundary:self.boundary,selected_boundary:self.selected_boundary,
            additional_boundaries:self.additional_boundaries.clone(),reference:self.reference,pointer:self.pointer,
        };
        self.set_tool("select");
        self.clear_camera_holds(cx);
        self.play = Some(Play {
            editor:Some(editor), id:Uuid::new_v4(),
            boundary,
            size,
            hidden: BTreeMap::new(),
            swaps: BTreeMap::new(),
            generation: 1,
            camera: self.camera,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        });
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.selected_boundary=None;
        self.additional_boundaries.clear();
        self.reference = None;
        self.pointer = None;
        self.cef_canvas.clear_pending_picks();
        window.focus(&self.focus);
        self.fit_play(window);
        self.refresh();
        cx.notify();
    }
    pub(super) fn restore_play_editor_context(&mut self, project:Uuid) {
        let Some(play)=self.play.take() else{return};
        self.cef_cancel_play_input();
        self.cef_canvas.clear_pending_picks();
        let Some(editor)=play.editor else{return};
        if (editor.project,editor.owner,editor.epoch)!=(project,self.request_owner_id(),self.input_router.tab_epoch()){
            return;
        }
        self.camera=play.camera;
        self.needs_fit=editor.needs_fit;
        self.set_tool(editor.tool);
        self.artwork_mode=editor.artwork_mode;
        self.selected=editor.selected;
        self.additional=editor.additional;
        self.selected_items=editor.selected_items;
        self.boundary=editor.boundary;
        self.selected_boundary=editor.selected_boundary;
        self.additional_boundaries=editor.additional_boundaries;
        self.reference=editor.reference;
        self.pointer=editor.pointer;
    }
    fn fit_play(&mut self, window: &Window) {
        let Some(play) = &self.play else { return };
        let Some(size) = self
            .session
            .project()
            .page(play.boundary)
            .ok()
            .and_then(|p| p.size(play.size))
        else {
            return;
        };
        let viewport = if self.presenting() {
            (
                0.,
                0.,
                f64::from(window.viewport_size().width),
                f64::from(window.viewport_size().height),
            )
        } else {
            self.surface_box(window)
        };
        self.camera = self.fit_camera_in(
            viewport,
            size.rect(),
            FIT_PADDING,
            FIT_MAX_ZOOM,
        );
    }
    fn resolved_slide_background(&self, page_id: Uuid, cx: &Context<Self>) -> String {
        let project = self.session.project();
        let Ok(page) = project.page(page_id) else {
            return "#ffffff".into();
        };
        let dark = self.palette_dark_for_page(page_id, cx);
        project
            .styles
            .page_backgrounds
            .get(&page_id)
            .and_then(|id| project.styles.colour_value(*id, dark))
            .unwrap_or(&page.background)
            .to_owned()
    }

    fn capture_outgoing_slide(&self, page_id: Uuid, size_id: Uuid, cx: &Context<Self>) -> Option<OutgoingSlide> {
        let project = self.session.project();
        let size = project.page(page_id).ok()?.size(size_id)?;
        let live_images = if self.cef_canvas.current_artboard() == Some((page_id, size_id)) {
            self.cef_canvas.images()
        } else {
            [None, None]
        };
        let images = if live_images.iter().any(Option::is_some) {
            live_images
        } else if let Some(cached) = self.cef_canvas.cached_overview_for(project, page_id, size_id) {
            [Some(cached), None]
        } else if let Some(prev) = self
            .play
            .as_ref()
            .and_then(|p| p.transition.as_ref())
            .filter(|tr| (tr.outgoing.page_id, tr.outgoing.size_id) == (page_id, size_id))
        {
            prev.outgoing.images.clone()
        } else {
            [None, None]
        };
        Some(OutgoingSlide {
            page_id,
            size_id,
            world_rect: size.rect(),
            background: self.resolved_slide_background(page_id, cx),
            images,
        })
    }

    fn launch_slide_transition(
        &mut self,
        from_page: Uuid,
        from_size: Uuid,
        to_page: Uuid,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if crate::platform::prefers_reduced_motion() || !self.presenting() {
            if let Some(play) = &mut self.play {
                play.transition = None;
            }
            return;
        }
        let Some((spec, forward)) =
            resolve_slide_transition_for_navigation(self.session.project(), from_page, to_page)
        else {
            if let Some(play) = &mut self.play {
                play.transition = None;
            }
            return;
        };
        let Some(outgoing) = self.capture_outgoing_slide(from_page, from_size, cx) else {
            if let Some(play) = &mut self.play {
                play.transition = None;
            }
            return;
        };
        let duration = Duration::from_secs_f64(
            spec.duration
                .clamp(SlideTransition::MIN_DURATION, SlideTransition::MAX_DURATION),
        );
        let Some(play) = &mut self.play else { return };
        play.transition_seq = play.transition_seq.wrapping_add(1).max(1);
        let active_id = play.transition_seq;
        let play_session_id = play.id;
        play.transition = Some(ActiveSlideTransition {
            id: active_id,
            kind: spec.kind,
            duration,
            forward,
            outgoing,
            queued_at: Instant::now(),
            started_at: None,
        });
        cx.spawn_in(window, async move |entity, cx| {
            loop {
                Timer::after(Duration::from_millis(16)).await;
                let Ok(keep_running) = entity.update_in(cx, |app, _, cx| {
                    let Some(play) = &mut app.play else {
                        return false;
                    };
                    if play.id != play_session_id {
                        return false;
                    }
                    if crate::platform::prefers_reduced_motion() {
                        if play.transition.take().is_some() {
                            cx.notify();
                        }
                        return false;
                    }
                    let Some(tr) = &play.transition else {
                        return false;
                    };
                    if tr.id != active_id {
                        return false;
                    }
                    if let Some(started) = tr.started_at
                        && started.elapsed() >= tr.duration
                    {
                        play.transition = None;
                        cx.notify();
                        return false;
                    }
                    cx.notify();
                    true
                }) else {
                    break;
                };
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn slide(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let Some((from_page, from_size)) = self.play.as_ref().map(|p| (p.boundary, p.size)) else {
            return;
        };
        let target_slide = {
            let slides: Vec<(Uuid, Uuid)> = self
                .session
                .project()
                .pages
                .iter()
                .filter(|p| p.output == desegnos_core::OutputType::Slide)
                .filter_map(|p| Some((p.id, p.sizes.first()?.id)))
                .collect();
            if !slides.is_empty()
                && let Some(index) = slides.iter().position(|&(id, _)| id == from_page)
            {
                let target = (index as isize + delta)
                    .clamp(0, slides.len().saturating_sub(1) as isize)
                    as usize;
                Some(slides[target])
            } else {
                let pages = &self.session.project().pages;
                pages
                    .iter()
                    .position(|p| p.id == from_page)
                    .and_then(|index| {
                        let target = (index as isize + delta)
                            .clamp(0, pages.len().saturating_sub(1) as isize)
                            as usize;
                        Some((pages[target].id, pages[target].sizes.first()?.id))
                    })
            }
        };
        let Some((to_page, to_size)) = target_slide else {
            return;
        };
        if (to_page, to_size) == (from_page, from_size) {
            return;
        }
        let outgoing_capture = self.capture_outgoing_slide(from_page, from_size, cx);
        if let Some(play) = &mut self.play {
            play.select_layout(to_page, to_size);
        }
        self.fit_play(window);
        self.refresh();
        if let Some(outgoing) = outgoing_capture {
            if let Some(play) = &mut self.play {
                // Seed outgoing before launch_slide_transition reads current state
                play.transition = Some(ActiveSlideTransition {
                    id: 0,
                    kind: SlideTransitionKind::Fade,
                    duration: Duration::ZERO,
                    forward: delta >= 0,
                    outgoing,
                    queued_at: Instant::now(),
                    started_at: None,
                });
            }
        }
        self.launch_slide_transition(from_page, from_size, to_page, window, cx);
        cx.notify();
    }
    pub(super) fn play_elements(&self, project: &Project, page: Uuid, elements: &mut [Element]) {
        let Some(play) = self.play.as_ref().filter(|p| p.boundary == page) else {
            return;
        };
        let mut needed = BTreeSet::new();
        if !play.swaps.is_empty() {
            needed_swap_sources(elements, &play.swaps, &mut needed);
        }
        let sources = swap_sources(project, needed);
        apply_play(elements, &sources, play);
    }
    pub(super) fn play_click_resolved(
        &mut self,
        dom_ids: &[String],
        href: Option<&str>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(play)=&self.play else{return};
        let page=play.boundary;let size=play.size;
        let project=self.session.project();
        let index=project.page(page).ok().and_then(|p|p.size(size))
            .and_then(|l|l.code()).and_then(|c|c.layer_index().ok());
        let mut chain=Vec::new();
        let mut seen=BTreeSet::new();
        for raw in dom_ids{
            let Ok(id)=Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(raw))else{continue};
            let mut current=Some(id);
            while let Some(id)=current{
                if !seen.insert(id){break;}
                chain.push(id);
                current=index.as_ref().and_then(|i|i.editor_parent(id)).or_else(||self.hits.iter()
                    .find(|h|h.page==page&&h.size==size&&h.element.id==id).and_then(|h|h.parent));
            }
        }
        let action=chain.iter().find_map(|id|project.pointers.iter().filter(|p|!p.is_broken(project))
            .find_map(|p|p.play_action_for_layer(page,size,*id))).cloned();
        let native_href=href.map(|url|url.strip_prefix(desegnos_core::CanvasDocument::ORIGIN).unwrap_or(url));
        let action=action.or_else(||native_href.and_then(|url|
            desegnos_core::canvas_link_target(project,page,url)).map(|boundary|PlayAction::GoTo{boundary}));
        let Some(action)=action else{
            if let Some(url)=href.filter(|url|url.len()<=2048&&
                desegnos_core::limits::validate_http_url(url).is_ok()){
                // Same external-link confirmation as Preview; do not send
                // a request or leave the sandbox automatically.
                self.modal=Some(Modal::Confirm{title:format!("Open {url} in your browser?"),
                    command:"open_preview_link".into(),args:json!({"url":url})});
                self.cef_cancel_play_input();
                cx.notify();
            }
            return;
        };
        if let PlayAction::Swap { element, with_element } = &action
            && let Err(error) = desegnos_core::detached_native_play_swap(self.session.project(),*element,*with_element)
        {
            if self.presenting() {
                self.play.as_mut().expect("playing").swap_notice = Some(error.0);
                cx.notify();
            } else {
                self.set_notice(&error.0,false,cx);
            }
            return;
        }
        let toggle_initially_hidden = match &action {
            PlayAction::Toggle { element } => {
                let group_visibility = self.session.project().page(page).ok().and_then(|owner| owner.size(size))
                    .and_then(|layout| layout.document_source())
                    .filter(|code| code.logical_groups().contains_key(element))
                    .and_then(|code| code.layer_index().ok())
                    .and_then(|index| index.get(*element).map(|entry| entry.html_hidden));
                group_visibility.unwrap_or_else(|| self.cef_canvas.is_hidden_in_dom((page, size), *element)
                    || self
                        .hits
                        .iter()
                        .find(|h| h.page == page && h.size == size && h.element.id == *element)
                        .is_some_and(|h| !h.painted || !h.element.visible))
            }
            _ => false,
        };
        let play = self.play.as_mut().unwrap();
        let cleared_swap_notice = play.swap_notice.take().is_some();
        let changed = match action {
            PlayAction::OpenOverlay{..} | PlayAction::ScrollToSection{..} => false, // Built-in web actions run through the shared browser runtime.
            PlayAction::GoTo { boundary } => {
                let was_presenting = self.presenting();
                let outgoing_capture = was_presenting
                    .then(|| self.capture_outgoing_slide(page, size, cx))
                    .flatten();
                let project=self.session.project();
                let current_label=project.page(page).ok().and_then(|p|p.size(size)).map(|s|s.label.as_str());
                let mut moved_to = None;
                if let Some(target)=project.page(boundary).ok(){
                    if let Some(layout)=target.sizes.iter().find(|s|Some(s.label.as_str())==current_label).or_else(||target.sizes.first()){
                        if let Some(play) = &mut self.play {
                            play.select_layout(boundary,layout.id);
                        }
                        moved_to = Some(boundary);
                    }
                }
                self.fit_play(window);
                if let (Some(to_page), Some(outgoing)) = (moved_to, outgoing_capture)
                    && to_page != page
                {
                    if let Some(play) = &mut self.play {
                        play.transition = Some(ActiveSlideTransition {
                            id: 0,
                            kind: SlideTransitionKind::Fade,
                            duration: Duration::ZERO,
                            forward: true,
                            outgoing,
                            queued_at: Instant::now(),
                            started_at: None,
                        });
                    }
                    self.launch_slide_transition(page, size, to_page, window, cx);
                }
                true
            }
            PlayAction::Show { element } => set_visibility(play, element, false),
            PlayAction::Hide { element } => set_visibility(play, element, true),
            PlayAction::Toggle { element } => {
                let currently_hidden = play
                    .hidden
                    .get(&element)
                    .copied()
                    .unwrap_or(toggle_initially_hidden);
                set_visibility(play, element, !currently_hidden)
            }
            PlayAction::Swap {
                element,
                with_element,
            } => {
                play.swaps.insert(element, with_element);
                true
            }
        };
        if changed {
            if let Some(play) = &mut self.play {
                play.generation = play.generation.wrapping_add(1).max(1);
            }
            self.refresh();
            cx.notify();
        } else if cleared_swap_notice {
            cx.notify();
        }
    }
    pub(super) fn render_play_pill(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let play = self.play.as_ref()?;
        let page = self.session.project().page(play.boundary).ok()?;
        let size = page.size(play.size)?;
        let t = crate::theme::tokens(cx);
        let (width, _) = self.canvas_view(window);
        Some(
            div()
                .absolute()
                .top(px(TOP as f32 + 10.))
                .left(px(LEFT as f32))
                .w(px(width as f32))
                .flex()
                .justify_center()
                .child(
                    div()
                        .occlude()
                        .cursor(CursorStyle::Arrow)
                        .on_mouse_down(MouseButton::Left, |_,_,cx|cx.stop_propagation())
                        .on_mouse_down(MouseButton::Middle, |_,_,cx|cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_,_,cx|cx.stop_propagation())
                        .on_mouse_move(cx.listener(|s,_,_,cx|{s.cef_cancel_play_pointer();cx.stop_propagation();}))
                        .on_scroll_wheel(|_,_,cx|cx.stop_propagation())
                        .h(px(crate::theme::CONTROL_MD))
                        .min_h(px(crate::theme::CONTROL_MD))
                        .pl(px(crate::theme::SPACE_5))
                        .pr(px(crate::theme::SPACE_1))
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_3))
                        .rounded(px(crate::theme::RADIUS_PILL))
                        .border_1()
                        .border_color(t.accent_border)
                        .bg(t.accent_tint)
                        .text_color(t.text)
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .whitespace_nowrap()
                        .shadow(t.shadow_1())
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .child(format!("Playing {} ({})", page.name, size.label)),
                        )
                        .child(
                            div()
                                .id("stop-play-pill")
                                .h(px(20.))
                                .min_h(px(20.))
                                .px(px(crate::theme::SPACE_3))
                                .flex()
                                .items_center()
                                .rounded(px(crate::theme::RADIUS_PILL))
                                .border_1()
                                .border_color(t.accent)
                                .bg(t.surface_raised)
                                .text_color(t.accent_ink)
                                .text_size(px(crate::theme::TEXT_XS))
                                .cursor_pointer()
                                .focusable()
                                .tab_stop(true)
                                .focus(move |s| s.border_color(t.accent_ink))
                                .hover(move |d| d.bg(t.selected))
                                .tooltip(crate::ui::tip(actions::action_tooltip(
                                    "play",
                                    "Stop playing",
                                )))
                                .child("Stop")
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_play(w, cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn toggle_presenter_notes(&mut self) {
        if let Some(play) = &mut self.play {
            play.notes_open = !play.notes_open;
        }
    }

    pub(super) fn render_presentation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.fit_play(window);
        let (w, h) = (
            f64::from(window.viewport_size().width),
            f64::from(window.viewport_size().height),
        );
        let [x, y, z] = self.camera;
        self.canvas_bounds.set((0.,0.,w,h));
        self.sync_cef_canvas_in(
            Rect {
                x: 0.,
                y: 0.,
                width: w,
                height: h,
            },
            window,
            cx,
        );
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x111111))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up))
            .on_mouse_move(cx.listener(Self::movement))
            .on_mouse_down(MouseButton::Left,cx.listener(Self::down))
            .on_mouse_down(MouseButton::Middle,cx.listener(Self::down))
            .on_mouse_down(MouseButton::Right,cx.listener(Self::context_click))
            .on_mouse_up(MouseButton::Left,cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle,cx.listener(Self::up))
            .on_mouse_up(MouseButton::Right,cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Left,cx.listener(Self::up_out))
            .on_mouse_up_out(MouseButton::Middle,cx.listener(Self::up_out))
            .on_mouse_up_out(MouseButton::Right,cx.listener(Self::up_out))
            .on_scroll_wheel(cx.listener(|s,e:&ScrollWheelEvent,_,cx|{if s.cef_wheel(e){cx.stop_propagation()}}));
        if crate::platform::prefers_reduced_motion()
            && let Some(play) = &mut self.play
        {
            play.transition = None;
        }
        let incoming_info = self.play.as_ref().and_then(|play| {
            let page = self.session.project().page(play.boundary).ok()?;
            let size = page.size(play.size)?;
            Some((
                play.boundary,
                play.size,
                size.rect(),
                self.resolved_slide_background(play.boundary, cx),
            ))
        });
        let live_incoming = if let Some((in_page, in_size, _, _)) = &incoming_info {
            let live = if self.cef_canvas.current_artboard() == Some((*in_page, *in_size)) {
                self.cef_canvas.images()
            } else {
                [None, None]
            };
            if live.iter().any(Option::is_some) {
                live
            } else if let Some(cached) =
                self.cef_canvas
                    .cached_overview_for(self.session.project(), *in_page, *in_size)
            {
                [Some(cached), None]
            } else {
                [None, None]
            }
        } else {
            [None, None]
        };
        let incoming_ready = live_incoming.iter().any(Option::is_some);
        if let Some(play) = &mut self.play
            && let Some(tr) = &mut play.transition
        {
            if tr.started_at.is_none()
                && (incoming_ready || tr.queued_at.elapsed() >= Duration::from_millis(120))
            {
                tr.started_at = Some(Instant::now());
            }
            if tr
                .started_at
                .is_some_and(|started| started.elapsed() >= tr.duration)
            {
                play.transition = None;
            }
        }

        let active_transition = self.play.as_ref().and_then(|p| p.transition.clone());
        if let (Some(tr), Some((_, _, in_world, in_bg))) = (active_transition, &incoming_info) {
            let raw_t = tr
                .started_at
                .map_or(0.0, |started| {
                    started.elapsed().as_secs_f64() / tr.duration.as_secs_f64().max(0.001)
                })
                .clamp(0.0, 1.0);
            let eased = ease_slide_transition(raw_t);
            let [fx, fy, fz] = self.fit_camera_in(
                (0., 0., w, h),
                tr.outgoing.world_rect,
                FIT_PADDING,
                FIT_MAX_ZOOM,
            );
            let from_screen = Rect {
                x: fx + tr.outgoing.world_rect.x * fz,
                y: fy + tr.outgoing.world_rect.y * fz,
                width: tr.outgoing.world_rect.width * fz,
                height: tr.outgoing.world_rect.height * fz,
            };
            let to_screen = Rect {
                x: x + in_world.x * z,
                y: y + in_world.y * z,
                width: in_world.width * z,
                height: in_world.height * z,
            };
            let union_left = from_screen.x.min(to_screen.x);
            let union_top = from_screen.y.min(to_screen.y);
            let union_right = (from_screen.x + from_screen.width).max(to_screen.x + to_screen.width);
            let union_bottom =
                (from_screen.y + from_screen.height).max(to_screen.y + to_screen.height);
            let union_rect = Rect {
                x: union_left,
                y: union_top,
                width: (union_right - union_left).max(1.0),
                height: (union_bottom - union_top).max(1.0),
            };
            let same_rect = (from_screen.x - to_screen.x).abs() < 0.5
                && (from_screen.y - to_screen.y).abs() < 0.5
                && (from_screen.width - to_screen.width).abs() < 0.5
                && (from_screen.height - to_screen.height).abs() < 0.5;
            match tr.kind {
                SlideTransitionKind::Fade => {
                    let out_alpha = if same_rect {
                        1.0_f32
                    } else {
                        (1.0 - eased) as f32
                    };
                    let in_alpha = eased as f32;
                    let out_has_img = tr.outgoing.images.iter().any(Option::is_some);
                    let out_backdrop = (!out_has_img || out_alpha >= 0.999)
                        .then(|| (tr.outgoing.world_rect, color(&tr.outgoing.background)));
                    let in_backdrop = (!incoming_ready || in_alpha >= 0.999)
                        .then(|| (*in_world, color(in_bg)));
                    root = root
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .size_full()
                                .when(out_alpha < 0.999, |d| d.opacity(out_alpha))
                                .child(super::canvas_pane::paint_presentation_slide_layer(
                                    None,
                                    out_backdrop,
                                    tr.outgoing.images,
                                    [fx, fy],
                                    fz,
                                )),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .size_full()
                                .opacity(in_alpha)
                                .child(super::canvas_pane::paint_presentation_slide_layer(
                                    None,
                                    in_backdrop,
                                    live_incoming,
                                    [x, y],
                                    z,
                                )),
                        );
                }
                SlideTransitionKind::PushHorizontal | SlideTransitionKind::PushVertical => {
                    let dir = if tr.forward { 1.0 } else { -1.0 };
                    let (dx_out, dy_out, dx_in, dy_in) =
                        if tr.kind == SlideTransitionKind::PushHorizontal {
                            let span = union_rect.width;
                            (-dir * eased * span, 0.0, dir * (1.0 - eased) * span, 0.0)
                        } else {
                            let span = union_rect.height;
                            (0.0, -dir * eased * span, 0.0, dir * (1.0 - eased) * span)
                        };
                    root = root
                        .child(super::canvas_pane::paint_presentation_slide_layer(
                            Some(union_rect),
                            Some((tr.outgoing.world_rect, color(&tr.outgoing.background))),
                            tr.outgoing.images,
                            [fx + dx_out, fy + dy_out],
                            fz,
                        ))
                        .child(super::canvas_pane::paint_presentation_slide_layer(
                            Some(union_rect),
                            Some((*in_world, color(in_bg))),
                            live_incoming,
                            [x + dx_in, y + dy_in],
                            z,
                        ));
                }
            }
        } else {
            if let Some((_, _, rect, bg)) = &incoming_info {
                root = root.child(
                    div()
                        .absolute()
                        .left(px((x + rect.x * z) as f32))
                        .top(px((y + rect.y * z) as f32))
                        .w(px((rect.width * z) as f32))
                        .h(px((rect.height * z) as f32))
                        .bg(color(bg)),
                );
            }
            root = root.child(super::canvas_pane::paint_browser_layers(
                Vec::new(),
                live_incoming,
                [x, y],
                z,
            ));
        }

        let active_play = self
            .play
            .as_ref()
            .map(|p| (p.boundary, p.size, p.notes_open));
        if let Some((active_page, _active_size, notes_open)) = active_play {
            let project = self.session.project();
            if notes_open {
                let note = project
                    .styles
                    .slide_deck
                    .presenter_notes
                    .get(&active_page)
                    .map(|text| text.trim())
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned);
                root = root.child(
                    div()
                        .absolute()
                        .bottom(px(56.))
                        .left_0()
                        .w_full()
                        .flex()
                        .justify_center()
                        .px(px(crate::theme::SPACE_5))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(640.))
                                .max_h(px(200.))
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .rounded(px(crate::theme::RADIUS_MD))
                                .border_1()
                                .border_color(rgb(0x383838))
                                .bg(rgb(0x1c1c1c))
                                .text_color(rgb(0xf0f0f0))
                                .on_mouse_down(MouseButton::Left,cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                                .on_mouse_up(MouseButton::Left,cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                                .on_mouse_move(cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(px(crate::theme::SPACE_4))
                                        .py(px(crate::theme::SPACE_2))
                                        .border_b_1()
                                        .border_color(rgb(0x2e2e2e))
                                        .child(
                                            div()
                                                .text_size(px(crate::theme::TEXT_XS))
                                                .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                                                .text_color(rgb(0xc8c8c8))
                                                .child("Presenter notes"),
                                        )
                                        .child(
                                            div()
                                                .id("close-presenter-notes")
                                                .px(px(crate::theme::SPACE_2))
                                                .py(px(2.))
                                                .rounded(px(crate::theme::RADIUS_XS))
                                                .text_size(px(crate::theme::TEXT_XS))
                                                .text_color(rgb(0xb0b0b0))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(rgb(0x2e2e2e)).text_color(rgb(0xffffff)))
                                                .child("Hide")
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.toggle_presenter_notes();
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("presenter-notes-scroll")
                                        .flex_1()
                                        .min_h(px(0.))
                                        .overflow_y_scroll()
                                        .px(px(crate::theme::SPACE_4))
                                        .py(px(crate::theme::SPACE_3))
                                        .text_size(px(crate::theme::TEXT_SM))
                                        .text_color(if note.is_some() {
                                            rgb(0xf0f0f0)
                                        } else {
                                            rgb(0x8c8c8c)
                                        })
                                        .child(note.unwrap_or_else(|| {
                                            "No presenter notes for this slide.".into()
                                        })),
                                ),
                        ),
                );
            }
        }

        let notes_label = if self.play.as_ref().is_some_and(|p| p.notes_open) {
            "Hide notes"
        } else {
            "Notes"
        };
        let controls = div()
            .absolute()
            .bottom(px(8.))
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .on_mouse_down(MouseButton::Left,cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                                .on_mouse_up(MouseButton::Left,cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                                .on_mouse_move(cx.listener(|s,_,_,cx|{s.cef_cancel_play_input();cx.stop_propagation()}))
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_5))
                    .px(px(crate::theme::SPACE_4))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .bg(rgb(0x242424))
                    .text_color(rgb(0xffffff))
                    .child(self.button(
                        "previous-slide",
                        "Previous",
                        |s, w, cx| s.slide(-1, w, cx),
                        cx,
                    ))
                    .child(self.button("next-slide", "Next", |s, w, cx| s.slide(1, w, cx), cx))
                    .child(self.button(
                        "toggle-presenter-notes",
                        notes_label,
                        |s, _, cx| {
                            s.toggle_presenter_notes();
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        "stop-presentation",
                        "Stop",
                        |s, w, cx| s.toggle_play(w, cx),
                        cx,
                    )),
            );
        if let Some(notice) = self.play.as_ref().and_then(|play| play.swap_notice.as_ref()) {
            root = root.child(div()
                .absolute().bottom(px(64.)).left(px(16.)).right(px(16.))
                .flex().justify_center()
                .child(div().max_w(px(520.)).px(px(14.)).py(px(9.))
                    .rounded(px(crate::theme::RADIUS_MD)).bg(rgb(0x202020))
                    .text_color(rgb(0xf0f0f0)).text_size(px(crate::theme::TEXT_SM))
                    .child(notice.clone())));
        }
        self.render_overlay(root.child(controls),window,cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Play, apply_play, find, may_supply_swap_source, needed_swap_sources, set_visibility,
        swap_sources,
    };
    use desegnos_core::{
        Appearance, CanvasTemplate, Element, ElementKind, LinkedDefinition, Project, Rect,
        empty_element, nested_element_id, resolve_layout_elements,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    fn layer(id: u128, text: &str) -> Element {
        let mut element = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.,
                y: 0.,
                width: 80.,
                height: 60.,
            },
        );
        element.id = Uuid::from_u128(id);
        element.text = text.into();
        element
    }

    fn scan_and_apply(elements: &mut [Element], all: &[Element], play: &Play) {
        for element in elements {
            if let Some(hidden) = play.hidden.get(&element.id) {
                element.visible = !*hidden;
            }
            if let Some(source) = play.swaps.get(&element.id).and_then(|id| find(all, *id)) {
                element.text = source.text.clone();
                element.image = source.image;
                element.url = source.url.clone();
                element.kind = source.kind.clone();
                element.style = source.style.clone();
                element.children = source.children.clone();
                fn synthetic(children: &mut [Element], target: Uuid) {
                    for (index, child) in children.iter_mut().enumerate() {
                        let digest =
                            desegnos_core::digest(format!("play:{target}:{index}").as_bytes());
                        child.id = Uuid::parse_str(&digest[..32]).expect("digest id");
                        synthetic(&mut child.children, child.id);
                    }
                }
                synthetic(&mut element.children, element.id);
            } else {
                scan_and_apply(&mut element.children, all, play);
            }
        }
    }

    #[test]
    fn selective_swap_lookup_finds_layers_in_other_layouts_and_linked_children() {
        let mut project = Project::untitled(
            "Swap fixture".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].sizes[0].id;
        let link = Uuid::new_v4();
        let mut link_root = layer(0x1a5abe1300184cc0bc4f2b33ff226137, "linked raw root");
        link_root.link = Some(link);
        let mut master = layer(3, "linked definition root");
        let mut first = layer(4, "nested first");
        first.children.push(layer(5, "nested descendant"));
        master.children.push(first);
        project.linked.insert(
            link,
            LinkedDefinition {
                id: link,
                name: "fixture".into(),
                master,
            },
        );
        let nested = nested_element_id(link_root.id, &[0]);
        let missing = Uuid::from_u128(6);
        let direct = layer(7, "Phone artwork");
        project.pages[0].sizes[2].replace_legacy_elements(vec![link_root.clone(), direct.clone()].into());
        assert!(!may_supply_swap_source(
            &project, &project.pages[0].sizes[2].elements(), &BTreeSet::from([missing]),
        ));
        let mut display = vec![
            layer(7, "target A"),
            layer(8, "target B"),
            layer(9, "missing source target"),
        ];
        display[2]
            .children
            .push(layer(10, "still walked when missing"));
        let play = Play {
            editor:None, id:Uuid::new_v4(), boundary: page,
            size,
            camera: [0.; 3],
            hidden: BTreeMap::from([(display[0].id, true), (display[2].children[0].id, true)]),
            swaps: BTreeMap::from([
                (display[0].id, nested),
                (display[1].id, direct.id),
                (display[2].id, missing),
                (nested, direct.id),
                (Uuid::from_u128(91), Uuid::from_u128(92)),
            ]),
            generation: 1,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let mut needed = BTreeSet::new();
        needed_swap_sources(&display, &play.swaps, &mut needed);
        assert_eq!(needed, BTreeSet::from([nested, direct.id, missing]));
        let found = swap_sources(&project, needed);
        assert_eq!(found.len(), 2);
        assert_eq!(found[&nested].text, "nested first");
        assert_eq!(found[&direct.id].text, "Phone artwork");
        let all = project.pages.iter()
            .flat_map(|page| page.sizes.iter()
                .flat_map(|size| resolve_layout_elements(&project, page, size.id)))
            .collect::<Vec<_>>();
        let mut expected = display.clone();
        scan_and_apply(&mut expected, &all, &play);
        apply_play(&mut display, &found, &play);
        assert_eq!(display, expected);
        assert_ne!(
            display[0].children[0].id,
            nested_element_id(link_root.id, &[0, 0])
        );
        assert!(!display[0].visible);
        assert!(!display[2].children[0].visible);
    }

    #[test]
    fn native_play_suppresses_only_its_scoped_cached_behaviour_in_the_runtime_clone() {
        use desegnos_core::{ExportBehaviour,ExportRecord,ExportedPointer,Pointer,PointerKind,
            PointerSource,PointerTarget,PlayAction,behaviour_fingerprint};
        let mut project=Project::untitled("Cached actions".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
        let page=project.pages[0].id;let size=project.pages[0].sizes[0].id;
        let source=layer(900,"Trigger");let target=layer(901,"Target");
        project.pages[0].sizes[0].replace_legacy_elements(vec![source.clone(),target.clone()].into());
        let p=Pointer{id:Uuid::new_v4(),kind:PointerKind::Change,
            from:PointerSource::Element{page_id:page,element_id:source.id,size_id:Some(size)},
            to:PointerTarget::Element{page_id:page,element_id:target.id,size_id:Some(size)},
            comment:"Toggle".into(),wiring:None,play:Some(PlayAction::Toggle{element:target.id}),play_comment:"Toggle".into()};
        let mut ordinary=p.clone();ordinary.id=Uuid::new_v4();ordinary.play=None;ordinary.play_comment.clear();
        project.pointers=vec![p.clone(),ordinary.clone()];
        let entry=|pointer:&Pointer|ExportBehaviour{accepted_revision:project.revision,
            fingerprint:behaviour_fingerprint(&project,pointer),js:"console.log('cached')".into()};
        let record=ExportRecord{id:Uuid::new_v4(),project_id:project.id,version:0,destination:String::new(),
            exported_at:"now".into(),pages:vec![],pointers:project.pointers.iter().map(|p|(p.id,ExportedPointer{
                fingerprint:"a".repeat(64),comment:p.comment.clone()})).collect(),
            behaviours:BTreeMap::from([(p.id,entry(&p)),(ordinary.id,entry(&ordinary))])};
        project.last_export=Some(record);
        let play=Play{editor:None, id:Uuid::new_v4(),boundary:page,size,camera:[0.;3],hidden:BTreeMap::new(),swaps:BTreeMap::new(),
            generation:1,parked:Default::default(),notes_open:false,swap_notice:None,transition:None,transition_seq:0};
        let runtime=super::project_with_play_state(&project,&play);
        let cached=&runtime.last_export.as_ref().unwrap().behaviours;
        assert!(!cached.contains_key(&p.id));
        assert!(cached.contains_key(&ordinary.id));
        assert_eq!(project.last_export.as_ref().unwrap().behaviours.len(),2);
        assert_eq!(runtime.pointers.iter().map(|p|p.id).collect::<Vec<_>>(),project.pointers.iter().map(|p|p.id).collect::<Vec<_>>());
    }

    #[test]
    fn play_state_is_parked_by_page_and_independent_layout_even_with_equal_layer_ids(){
        let page=Uuid::from_u128(100);let size=Uuid::from_u128(101);
        let other_size=Uuid::from_u128(102);let other_page=Uuid::from_u128(103);
        let layer=Uuid::from_u128(104);let donor=Uuid::from_u128(105);
        let mut play=Play{editor:None, id:Uuid::new_v4(), boundary:page,size,hidden:BTreeMap::from([(layer,true)]),
            swaps:BTreeMap::from([(layer,donor)]),generation:1,camera:[0.;3],parked:Default::default(),
            notes_open:false,swap_notice:None,transition:None,transition_seq:0};
        play.select_layout(page,other_size);
        assert!(play.hidden.is_empty()&&play.swaps.is_empty());
        play.hidden.insert(layer,false);
        play.select_layout(other_page,other_size);
        assert!(play.hidden.is_empty()&&play.swaps.is_empty());
        play.select_layout(page,size);
        assert_eq!(play.hidden.get(&layer),Some(&true));assert_eq!(play.swaps.get(&layer),Some(&donor));
        play.select_layout(page,other_size);
        assert_eq!(play.hidden.get(&layer),Some(&false));assert!(play.swaps.is_empty());
    }

    #[test]
    fn first_show_overrides_authored_invisibility_and_repeats_are_no_ops() {
        let mut play = Play {
            editor:None, id:Uuid::new_v4(), boundary: Uuid::nil(),
            size: Uuid::nil(),
            camera: [0.; 3],
            hidden: BTreeMap::new(),
            swaps: BTreeMap::new(),
            generation: 1,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let mut element = layer(42, "authored hidden");
        element.visible = false;
        assert!(set_visibility(&mut play, element.id, false));
        assert_eq!(play.hidden.get(&element.id), Some(&false));
        apply_play(std::slice::from_mut(&mut element), &BTreeMap::new(), &play);
        assert!(element.visible);
        for _ in 0..200 {
            assert!(!set_visibility(&mut play, element.id, false));
        }
        assert_eq!(play.hidden.get(&element.id), Some(&false));
        apply_play(std::slice::from_mut(&mut element), &BTreeMap::new(), &play);
        assert!(element.visible);
    }

    #[test]
    fn play_state_updates_native_and_authored_projects_for_cef_canvas() {
        let mut project =
            Project::untitled("Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck).unwrap();
        let first = project.pages[0].id;
        let first_size = project.pages[0].sizes[0].id;
        assert_eq!(super::slide_number_badge_text(&project, first), None);
        project.styles.slide_deck.show_slide_numbers = true;
        assert_eq!(
            super::slide_number_badge_text(&project, first).as_deref(),
            Some("1 / 3")
        );

        let target = layer(100, "Original");
        let replacement = layer(101, "Swapped");
        project.pages[0].sizes[0].replace_legacy_elements(vec![target.clone(), replacement.clone()].into());
        let play = Play {
            editor:None, id:Uuid::new_v4(), boundary: first,
            size: first_size,
            camera: [0.; 3],
            hidden: BTreeMap::from([(target.id, true)]),
            swaps: BTreeMap::from([(target.id, replacement.id)]),
            generation: 2,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let mutated = super::project_with_play_state(&project, &play);
        let el = &mutated.pages[0].sizes[0].elements()[0];
        assert!(!el.visible);
        assert_eq!(el.text, "Swapped");

        // A migrated page plays from a temporary document only. The
        // editor remains source-only with its original HTML/CSS/JS.
        let mut source_seed = project.clone();
        for layer in source_seed.pages[0].sizes[0].legacy_elements_mut() {
            layer.kind = ElementKind::Text;
        }
        let document = desegnos_core::prepare_document_projects(&source_seed).unwrap();
        let original = document.pages[0].sizes[0].document_source().unwrap().clone();
        let showing = super::project_with_play_state(&document, &play);
        let shown = showing.pages[0].sizes[0].document_source().unwrap();
        assert!(shown.js.contains("Swapped"));
        assert!(shown.css.contains("display:none!important"));
        assert_eq!(shown.html, original.html);
        assert_eq!(document.pages[0].sizes[0].document_source().unwrap(), &original);
        assert!(showing.pages[0].sizes[0].elements().is_empty());

        // Authored HTML/CSS page preserves unrelated authored markup on Swap and applies CSS overrides for Hide/Show.
        let mut authored =
            Project::untitled("Web".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let web_page = authored.pages[0].id;
        let web_size = authored.pages[0].sizes[0].id;
        authored.pages[0].sizes[0].replace_legacy_elements(vec![target.clone(), replacement.clone()].into());
        authored.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: format!(
                    "<div class=\"unrelated-magenta\">Keep me</div><div data-d=\"{}\">Hi</div>",
                    target.id
                ),
                css: ".unrelated-magenta{background:#ff00ff;}".into(),
                js: String::new(),
            }
            .into(),
        ));
        let hide_and_swap = Play {
            editor:None, id:Uuid::new_v4(), boundary: web_page,
            size: web_size,
            camera: [0.; 3],
            hidden: BTreeMap::from([(target.id, true)]),
            swaps: BTreeMap::from([(target.id, replacement.id)]),
            generation: 3,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let mutated_web = super::project_with_play_state(&authored, &hide_and_swap);
        let code = mutated_web.pages[0].sizes[0]
            .code()
            .expect("authored code must be preserved on Swap");
        assert!(code.html.contains("unrelated-magenta"));
        assert!(code.css.contains("display:none!important"));
        assert!(code.css.contains(&target.id.to_string()));
        assert!(code.js.contains("desegnos-play-swaps"));
        assert!(code.js.contains("Swapped"));
    }

    #[test]
    fn master_slide_overlay_applies_only_to_non_master_slide_pages_in_mixed_project() {
        let mut project =
            Project::untitled("Mixed Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck)
                .unwrap();
        let master_slide_id = project.pages[0].id;
        let second_slide_id = project.pages[1].id;

        let mut web_page = project.pages[0].clone();
        web_page.id = Uuid::new_v4();
        web_page.name = "Landing".into();
        web_page.output = desegnos_core::OutputType::Webpage;
        let web_page_id = web_page.id;

        let mut image_page = project.pages[0].clone();
        image_page.id = Uuid::new_v4();
        image_page.name = "Poster".into();
        image_page.output = desegnos_core::OutputType::Image;
        let image_page_id = image_page.id;

        project.pages.push(web_page);
        project.pages.push(image_page);
        project.styles.slide_deck.master_page_id = Some(master_slide_id);

        assert_eq!(super::master_slide_for_page(&project, master_slide_id), None);
        assert_eq!(
            super::master_slide_for_page(&project, second_slide_id),
            Some(master_slide_id)
        );
        assert_eq!(super::master_slide_for_page(&project, web_page_id), None);
        assert_eq!(super::master_slide_for_page(&project, image_page_id), None);

        // Non-slide master page id never applies even to Slide pages.
        project.styles.slide_deck.master_page_id = Some(web_page_id);
        assert_eq!(super::master_slide_for_page(&project, second_slide_id), None);
    }

    #[test]
    fn migrated_native_play_visibility_and_plain_swap_match_chromium_geometry_and_style() {
        let browser = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"]
            .into_iter().find(|bin| std::env::var_os("PATH").is_some_and(|paths|
                std::env::split_paths(&paths).any(|path| path.join(bin).is_file())));
        let Some(browser) = browser else { return };
        let mut legacy=Project::untitled("Native Play fixture".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
        let page=legacy.pages[0].id;
        let size=legacy.pages[0].sizes[0].id;
        let mut target=layer(0x8000,"Toggle target");
        target.visible=false;
        target.rect=Rect { x:55.,y:45.,width:170.,height:85. };
        let mut neighbor=layer(0x8001,"Keep neighbor");
        neighbor.rect=Rect { x:320.,y:120.,width:120.,height:60. };
        neighbor.style.fill=Some("#741ec9".into());
        neighbor.style.radius=12.;
        neighbor.style.opacity=0.75;
        neighbor.style.stroke.width=6.;
        neighbor.style.stroke.color=Some("#f2c328".into());
        neighbor.style.shadow.x=4.;
        neighbor.style.shadow.y=8.;
        neighbor.style.shadow.blur=10.;
        neighbor.style.shadow.color=Some("#170c25".into());
        let id=target.id;
        let other=neighbor.id;
        let mut clear = layer(0x8003, "");
        clear.rect = Rect { x:470.,y:110.,width:85.,height:55. };
        clear.style.fill = None;
        clear.visible = false;
        let clear_id = clear.id;
        let group_ids = [Uuid::from_u128(0x8010),Uuid::from_u128(0x8011),Uuid::from_u128(0x8012)];
        legacy.pages[0].sizes[0].replace_legacy_elements(vec![target,neighbor,clear].into());
        let migrated=desegnos_core::prepare_document_projects(&legacy).unwrap();
        let inspect_at=|project:&Project,hide:bool,swaps:BTreeMap<Uuid,Uuid>,window_size:&str| {
            let play=Play {
                editor:None, id:Uuid::new_v4(), boundary:page,size,camera:[0.;3],hidden:BTreeMap::from([(id,hide)]),
                swaps,generation:2,parked:Default::default(), notes_open:false,swap_notice:None,transition:None,transition_seq:0,
            };
            let working=super::project_with_play_state(project,&play);
            let doc=desegnos_core::CanvasDocument::for_editor_layout(&working,page,size).unwrap();
            let temp=std::env::temp_dir().join(format!("desegnos-native-play-state-{}",Uuid::new_v4()));
            std::fs::create_dir_all(&temp).unwrap();
            for (relative,data) in &doc.assets {
                let file=temp.join(relative);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file,data.as_slice()).unwrap();
            }
            std::fs::write(temp.join("index.css"),&doc.css).unwrap();
            std::fs::write(temp.join("behaviours.js"),&doc.js).unwrap();
            let probe=format!(r#"<script>
window.addEventListener('load',()=>setTimeout(()=>{{
 const pick=id=>document.querySelector('[data-desegnos-id="'+id+'"],[data-d="'+id+'"]');
 const shape=el=>{{const r=el.getBoundingClientRect();
 const css=getComputedStyle(el);
 return {{visible:css.display!=='none'&&css.visibility!=='hidden',x:r.x,y:r.y,w:r.width,h:r.height,
  fill:css.backgroundColor,radius:css.borderTopLeftRadius,opacity:css.opacity,
  stroke:css.borderLeftWidth,strokeColour:parseFloat(css.borderLeftWidth)>0?css.borderLeftColor:null,
  shadow:css.boxShadow,text:el.textContent.trim(),
  line:el.querySelector(':scope > svg > line')?.getAttribute('stroke')??null,
  path:el.querySelector(':scope > svg > path')?.getAttribute('d')??null,
  src:el.localName==='img'?el.getAttribute('src'):null,
  decodedWidth:el.localName==='img'?el.naturalWidth:null,
  objectFit:el.localName==='img'?css.objectFit:null}};}};
 const nodes=[pick('{id}'),pick('{other}'),pick('{clear_id}')];
 const groups=['{g0}','{g1}','{g2}'].map(pick).filter(Boolean);
 const hooks=groups.flatMap(el=>[...el.querySelectorAll('[data-d],[data-desegnos-id],[data-desegnos-play-child]')].map(child=>
    child.getAttribute('data-d')??child.getAttribute('data-desegnos-id')??child.getAttribute('data-desegnos-play-child')));
 const pickable=groups.every(el=>[...el.querySelectorAll('[data-desegnos-play-child]')].every(child=>
    !child.hasAttribute('data-desegnos-pointer')&&child.closest('[data-d],[data-desegnos-id]')===el));
 const child=el=>{{
   const css=getComputedStyle(el);
   const pureText=el.children.length===0&&el.textContent.trim();
   return {{...shape(el),fontSize:pureText?css.fontSize:null,
      letterSpacing:pureText?css.letterSpacing:null,children:[...el.children].map(child)}};
 }};
 const result=document.createElement('script');result.id='__native_play_probe';result.type='application/json';
 result.textContent=JSON.stringify([...nodes.map(shape),...groups.map(el=>({{
   root:shape(el),children:[...el.children].map(child)
 }})),...(groups.length?[new Set(hooks).size===hooks.length,pickable]:[])]);document.body.appendChild(result);
}},0),{{once:true}});
</script>"#,g0=group_ids[0],g1=group_ids[1],g2=group_ids[2]);
            let file=temp.join("index.html");
            std::fs::write(&file,doc.html.replace("</body>",&format!("{probe}</body>"))).unwrap();
            let output=std::process::Command::new(browser).args([
                "--headless=new","--disable-gpu","--no-first-run","--no-default-browser-check",
                window_size,"--virtual-time-budget=1000","--dump-dom",
                &format!("file://{}",file.display()),
            ]).output().unwrap();
            let _=std::fs::remove_dir_all(&temp);
            assert!(output.status.success(), "{}",String::from_utf8_lossy(&output.stderr));
            let dom=String::from_utf8_lossy(&output.stdout);
            let start=dom.find(r#"id="__native_play_probe""#).expect("Play screenshot probe ran");
            let offset=start+dom[start..].find('>').unwrap()+1;
            let until=offset+dom[offset..].find("</script>").unwrap();
            let value:serde_json::Value=serde_json::from_str(&dom[offset..until]).unwrap();
            value
        };
        for hide in [false,true] {
            let before=inspect_at(&legacy,hide,BTreeMap::new(),"--window-size=1150,770");
            let after=inspect_at(&migrated,hide,BTreeMap::new(),"--window-size=1150,770");
            assert_eq!(after,before);
            assert_eq!(after[0]["visible"].as_bool(),Some(!hide));
            assert_eq!(after[1]["visible"].as_bool(),Some(true));
        }
        assert!(!legacy.pages[0].sizes[0].elements()[0].visible);
        assert!(migrated.pages[0].sizes[0].document_source().is_some());

        // Use positioned, visible boxes and a real pointer to exercise the
        // automatic Open policy, not the explicit projection bypass.
        use desegnos_core::{PlayAction, Pointer, PointerKind, PointerSource, PointerTarget};
        let boxes = legacy.pages[0].sizes[0].legacy_elements_mut();
        boxes[0].visible = true;
        boxes[0].text.clear();
        boxes[1].text.clear();
        let trigger=layer(0x8002,"Swap trigger");
        let button=trigger.id;
        legacy.pages[0].sizes[0].legacy_elements_mut().push(trigger);
        legacy.pointers.push(Pointer {
            id:Uuid::new_v4(), kind:PointerKind::Change,
            from:PointerSource::Element { page_id:page, element_id:button, size_id:Some(size) },
            to:PointerTarget::Element { page_id:page, element_id:id, size_id:Some(size) },
            wiring:None, comment:"Swap box appearance".into(),
            play:Some(PlayAction::Swap { element:id, with_element:other }), play_comment:String::new(),
        });
        let clear_trigger=layer(0x8004,"Use transparent replacement");
        let clear_button=clear_trigger.id;
        legacy.pages[0].sizes[0].legacy_elements_mut().push(clear_trigger);
        legacy.pointers.push(Pointer {
            id:Uuid::new_v4(), kind:PointerKind::Change,
            from:PointerSource::Element { page_id:page, element_id:clear_button, size_id:Some(size) },
            to:PointerTarget::Element { page_id:page, element_id:other, size_id:Some(size) },
            wiring:None, comment:"Use hidden replacement appearance".into(),
            play:Some(PlayAction::Swap { element:other, with_element:clear_id }), play_comment:String::new(),
        });
        let documents=desegnos_core::prepare_document_open(&legacy).expect("simple Swap supports normal Open even with hidden source");
        let settled=inspect_at(&documents,false,BTreeMap::new(),"--window-size=1150,770");
        let before=inspect_at(&legacy,false,BTreeMap::from([(id,other)]),"--window-size=1150,770");
        let after=inspect_at(&documents,false,BTreeMap::from([(id,other)]),"--window-size=1150,770");
        assert_eq!(before,after);
        assert_eq!(after[0]["fill"],"rgb(116, 30, 201)");
        assert_eq!(after[0]["radius"],settled[1]["radius"]);
        assert_ne!(after[0]["radius"],"0px");
        assert_eq!(after[0]["opacity"],"0.75");
        assert_eq!(after[0]["stroke"],settled[1]["stroke"]);
        assert_ne!(after[0]["stroke"],"0px");
        assert_eq!(after[0]["strokeColour"],"rgb(242, 195, 40)");
        assert_eq!(after[0]["shadow"],settled[1]["shadow"]);
        assert_ne!(after[0]["shadow"],"none");
        assert_eq!(after[1],settled[1]);
        for key in ["x","y","w","h"] { assert_eq!(after[0][key],settled[0][key]); }
        assert_eq!(inspect_at(&documents,false,BTreeMap::new(),"--window-size=1150,770"),settled);

        let chain=BTreeMap::from([(id,other),(other,clear_id)]);
        let expected=inspect_at(&legacy,false,chain.clone(),"--window-size=1150,770");
        let chained=inspect_at(&documents,false,chain.clone(),"--window-size=1150,770");
        assert_eq!(chained,expected);
        assert_eq!(chained[0],after[0],"the first Swap must retain the original source paint");
        assert_eq!(chained[1]["fill"],"rgba(0, 0, 0, 0)");
        assert_eq!(chained[1]["stroke"],"0px");
        assert_eq!(chained[1]["shadow"],"none");
        assert_eq!(chained[2],settled[2]);
        assert_eq!(chained[1]["visible"],true);
        assert_eq!(chained[2]["visible"],false);
        assert_eq!(
            inspect_at(&documents,false,chain.clone(),"--window-size=700,650"),
            inspect_at(&legacy,false,chain,"--window-size=700,650"),
            "responsive border and shadow paint must also match on a narrower artboard",
        );

        let mut nested=legacy.clone();
        let mut wrapper=layer(0x8050,"");
        wrapper.rect=Rect { x:25.,y:40.,width:650.,height:320. };
        wrapper.style.fill=None;
        let mut roots=nested.pages[0].sizes[0].elements().to_vec();
        wrapper.children=roots.drain(..3).collect();
        roots.push(wrapper);
        nested.pages[0].sizes[0].replace_legacy_elements(roots.into());
        let nested_source=desegnos_core::prepare_document_open(&nested)
            .expect("native free siblings should migrate whether root or nested");
        assert!(nested_source.has_only_document_layouts());
        let nested_chain=BTreeMap::from([(id,other),(other,clear_id)]);
        for viewport in ["--window-size=1150,770","--window-size=700,650"] {
            assert_eq!(inspect_at(&nested_source,false,nested_chain.clone(),viewport),
                inspect_at(&nested,false,nested_chain.clone(),viewport));
            assert_eq!(inspect_at(&nested_source,false,BTreeMap::new(),viewport),
                inspect_at(&nested,false,BTreeMap::new(),viewport));
        }

        let mut cross=legacy.clone();
        let mut source_page=cross.pages[0].clone();
        source_page.id=Uuid::new_v4();
        source_page.name="Small donor artboard".into();
        source_page.path="/small-swap-donor".into();
        source_page.sizes=vec![source_page.sizes[0].clone()].into();
        source_page.sizes[0].id=Uuid::new_v4();
        source_page.sizes[0].width=390;
        let mut donor=cross.pages[0].sizes[0].elements().iter().find(|el|el.id==other).unwrap().clone();
        donor.id=Uuid::new_v4();
        donor.style.fill=Some("#1ab68e".into());
        donor.style.stroke.sides.top=false;
        donor.style.stroke.sides.right=false;
        let donor_id=donor.id;
        source_page.sizes[0].replace_legacy_elements(vec![donor].into());
        let remote_scope=(source_page.id,source_page.sizes[0].id);
        cross.pages.push(source_page);
        cross.pointers[0].play=Some(PlayAction::Swap {element:id,with_element:donor_id});
        assert!(desegnos_core::prepare_document_layouts(&cross,&[(page,size)]).is_err());
        let cross_source=desegnos_core::prepare_document_open(&cross).unwrap_or_else(|| {
            panic!("cross-layout native leaf swap must convert both artboards: {:?}",
                desegnos_core::prepare_document_projects(&cross).err())
        });
        assert!(cross_source.has_only_document_layouts());
        assert!(cross_source.page(remote_scope.0).unwrap().size(remote_scope.1).unwrap()
            .document_source().unwrap().layer_index().unwrap().get(donor_id).unwrap().native_swap_paint);
        let swaps=BTreeMap::from([(id,donor_id),(other,clear_id)]);
        for viewport in ["--window-size=1150,770","--window-size=700,650"] {
            let wanted=inspect_at(&cross,false,swaps.clone(),viewport);
            let actual=inspect_at(&cross_source,false,swaps.clone(),viewport);
            assert_eq!(actual,wanted,"cross-layout native paint must use the receiver's units at {viewport}");
            assert_eq!(actual[0]["fill"],"rgb(26, 182, 142)");
            assert_ne!(actual[0]["stroke"],"0px");
            assert_eq!(inspect_at(&cross_source,false,BTreeMap::new(),viewport),inspect_at(&cross,false,BTreeMap::new(),viewport));
        }

        let mut remote_groups=legacy.clone();
        let rectangle=|id, colour:&str, rect:Rect| {
            let mut child=layer(id,"");
            child.rect=rect;
            child.style.fill=Some(colour.into());
            child
        };
        let left=rectangle(0x8600,"#5627ac",Rect{x:8.,y:10.,width:34.,height:48.});
        let right=rectangle(0x8601,"#ce8a15",Rect{x:11.,y:9.,width:46.,height:41.});
        let mut nested=rectangle(0x8602,"#175aab",Rect{x:13.,y:16.,width:130.,height:82.});
        nested.style.stroke.width=3.;
        nested.style.stroke.color=Some("#1eabba".into());
        nested.style.stroke.sides.right=false;
        let mut text=rectangle(0x8603,"#b7eeca",Rect{x:13.,y:54.,width:110.,height:24.});
        text.kind=ElementKind::Text;
        text.text="<7 Zürich 🌷>".into();
        text.style.text_style.font_family="sans-serif".into();
        text.style.text_style.letter_spacing=1.7;
        nested.children=vec![right,text];
        let mut wide_a=rectangle(group_ids[0].as_u128(),"#ac2341",Rect{x:50.,y:300.,width:200.,height:160.});
        wide_a.kind=ElementKind::Group;
        wide_a.children=vec![left];
        let mut wide_b=rectangle(group_ids[1].as_u128(),"#742019",Rect{x:330.,y:310.,width:180.,height:148.});
        wide_b.kind=ElementKind::Group;
        let mut narrow=rectangle(group_ids[2].as_u128(),"#432abd",Rect{x:29.,y:100.,width:240.,height:130.});
        narrow.kind=ElementKind::Group;
        narrow.style.radius=8.;
        narrow.children=vec![nested];
        remote_groups.pages[0].sizes[0].legacy_elements_mut().extend([wide_a,wide_b]);
        let mut donor_page=cross.page(remote_scope.0).unwrap().clone();
        donor_page.sizes[0].replace_legacy_elements(vec![narrow].into());
        remote_groups.pages.push(donor_page);
        for &group in &group_ids[..2] {
            remote_groups.pointers.push(Pointer {
                id:Uuid::new_v4(),kind:PointerKind::Change,
                from:PointerSource::Element {page_id:page,element_id:button,size_id:Some(size)},
                to:PointerTarget::Element {page_id:page,element_id:group,size_id:Some(size)},
                wiring:None,comment:"Use the detached native group".into(),play_comment:String::new(),
                play:Some(PlayAction::Swap {element:group,with_element:group_ids[2]}),
            });
        }
        assert!(desegnos_core::prepare_document_layouts(&remote_groups,&[(page,size)]).is_err());
        let remote_source=desegnos_core::prepare_document_open(&remote_groups).unwrap_or_else(|| panic!(
            "remote native group: {:?}",desegnos_core::prepare_document_projects(&remote_groups).err()));
        assert!(remote_source.has_only_document_layouts(),"{:?}",desegnos_core::prepare_document_projects(&remote_groups).err());
        let swaps=BTreeMap::from([(group_ids[0],group_ids[2]),(group_ids[1],group_ids[2])]);
        for viewport in ["--window-size=1150,770","--window-size=700,650"] {
            let wanted=inspect_at(&remote_groups,false,swaps.clone(),viewport);
            let actual=inspect_at(&remote_source,false,swaps.clone(),viewport);
            assert_eq!(wanted,actual,"detached native groups in {viewport}");
            assert_eq!(actual[3]["children"][0]["children"][0]["fill"],"rgb(206, 138, 21)");
            assert_eq!(actual[4]["children"][0]["children"][1]["text"],"<7 Zürich 🌷>");
            assert_eq!(actual[4]["children"][0]["strokeColour"],"rgb(30, 171, 186)");
            assert_eq!(actual[5],true,"two recipients must not share transient child IDs");
            assert_eq!(actual[6],true,"transient child clicks must resolve to the original group");
            assert_eq!(inspect_at(&remote_groups,false,BTreeMap::new(),viewport),
                inspect_at(&remote_source,false,BTreeMap::new(),viewport));
        }

        let mut incompatible=remote_source.clone();
        let donor_code=incompatible.pages.iter_mut().find(|page|page.id==remote_scope.0).unwrap().size_mut(remote_scope.1)
            .unwrap().code_mut().unwrap();
        donor_code.css.push_str(&format!(r#"[data-desegnos-id="{0}"],[data-d="{0}"]{{background:url("asset.png")}}"#,group_ids[2]));
        assert!(desegnos_core::detached_native_play_swap(&incompatible,group_ids[0],group_ids[2]).is_err());
        assert_eq!(inspect_at(&incompatible,false,swaps,"--window-size=1150,770"),
            inspect_at(&incompatible,false,BTreeMap::new(),"--window-size=1150,770"));

        let mut authored=legacy.clone();
        let html=format!(r#"<!doctype html><html><body><main>
            <div id="target" data-d="{id}" data-d-kind="box"></div>
            <div id="donor" data-d="{other}" data-d-kind="box"></div>
            <div id="clear" data-d="{clear_id}" data-d-kind="box" hidden></div>
            <div id="trigger" data-d="{button}"></div><div id="clear-trigger" data-d="{clear_button}"></div>
        </main></body></html>"#);
        authored.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html:html.clone(),
            css:"#target,#donor,#clear{position:absolute;width:140px;height:70px;top:60px;box-sizing:border-box}
                 #target{left:35px;background:#a32960}#donor{left:273px;background:#33a665;
                 border-left:4px solid #e9b03b;border-radius:17px 5px 11px 9px;box-shadow:3px 6px 7px #471b5b;opacity:.71}
                 #clear{left:470px;background:transparent}".into(),
            js:"document.body.dataset.keep='ordinary-authored-frame';".into(),
        }.into()));
        let migrated_authored=desegnos_core::prepare_document_open(&authored).expect("pre-existing scoped authored box Swap should migrate");
        assert!(migrated_authored.has_only_document_layouts(),"authored Swap: {:?}",
            desegnos_core::prepare_document_projects(&authored).err());
        let swaps=BTreeMap::from([(id,other),(other,clear_id)]);
        let old=inspect_at(&authored,false,swaps.clone(),"--window-size=1150,770");
        let new=inspect_at(&migrated_authored,false,swaps,"--window-size=1150,770");
        assert_eq!(old,new);
        assert_eq!(new[0]["fill"],"rgb(51, 166, 101)");
        assert_eq!(new[0]["stroke"],"4px");
        assert_eq!(new[1]["fill"],"rgba(0, 0, 0, 0)");
        assert!(migrated_authored.pages[0].sizes[0].document_source().unwrap().js.contains("ordinary-authored-frame"));
        authored.pages[0].sizes[0].code_mut().unwrap().html=html.replace(
            &format!(r#"id="donor" data-d="{other}" data-d-kind="box"></div>"#),
            &format!(r#"id="donor" data-d="{other}" data-d-kind="box"><button>Not empty</button></div>"#),
        );
        let partial=desegnos_core::prepare_document_open(&authored).unwrap();
        assert_eq!(partial.pages[0].sizes[0],authored.pages[0].sizes[0]);

        // Three positioned native groups: two recipients share one source.
        // Transient cloned children must have distinct hooks and preserve
        // their native free layout without moving the receiving roots.
        let image_id=Uuid::new_v4();
        let composite = |i: usize| {
            let mut group=layer(group_ids[i].as_u128(),"");
            group.kind=ElementKind::Group;
            group.rect=Rect { x:40. + 190.*i as f64,y:260.,width:150.,height:130. };
            let mut child=layer(0x8100+i as u128*100,"");
            child.rect=Rect { x:10.+10.*i as f64,y:18.,width:54.,height:47. };
            child.style.fill=Some(["#b3254b","#246b51","#3426ce"][i].into());
            if i==2 {
                child.style.stroke.width=3.;
                child.style.stroke.color=Some("#a73912".into());
            }
            group.children=vec![child];
            if i==2 {
                let mut sibling=layer(0x81f0,"");
                sibling.kind=ElementKind::Ellipse;
                sibling.rect=Rect { x:84.,y:70.,width:28.,height:30. };
                sibling.style.fill=Some("#eda328".into());
                group.children.push(sibling);
                let mut caption=layer(0x81f1,"Live label");
                caption.kind=ElementKind::Text;
                caption.style.text_style.font_family="sans-serif".into();
                caption.rect=Rect { x:10.,y:105.,width:95.,height:20. };
                group.children.push(caption);
                let mut line=layer(0x81f2,"");
                line.kind=ElementKind::Line;
                line.rect=Rect { x:12.,y:94.,width:110.,height:3. };
                line.style.stroke.color=Some("#a32fc2".into());
                group.children.push(line);
                let mut pen=layer(0x81f3,"");
                pen.kind=ElementKind::Path {path:desegnos_core::VectorPath {
                    nodes:vec![desegnos_core::PathNode::corner(0.,0.),
                        desegnos_core::PathNode::corner(1.,0.15),
                        desegnos_core::PathNode::corner(0.7,1.)],
                    closed:true,
                }};
                pen.rect=Rect {x:110.,y:109.,width:31.,height:18.};
                pen.style.fill=Some("#ee7d20".into());
                pen.style.stroke.color=Some("#273834".into());
                pen.style.stroke.width=2.;
                group.children.push(pen);
                let mut photo=layer(0x81f4,"");
                photo.kind=ElementKind::Image;
                photo.rect=Rect{x:13.,y:130.,width:43.,height:27.};
                photo.image=Some(image_id);
                group.children.push(photo);
                let mut button=layer(0x81f5,"Action");
                button.kind=ElementKind::Button;
                button.style.text_style.font_family="sans-serif".into();
                button.rect=Rect { x:65.,y:129.,width:74.,height:25. };
                button.style.fill=Some("#335577".into());
                group.children.push(button);
            }
            group
        };
        let mut compound=legacy.clone();
        compound.pictures.insert(image_id,desegnos_core::PictureData::from_data_uri(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGM4IScHRwzEcQCxYxBBO0tjggAAAABJRU5ErkJggg=="
        ).unwrap());
        for i in 0..3 { compound.pages[0].sizes[0].legacy_elements_mut().push(composite(i)); }
        for &group in &group_ids[..2] {
            compound.pointers.push(Pointer {
                id:Uuid::new_v4(), kind:PointerKind::Change,
                from:PointerSource::Element { page_id:page, element_id:button, size_id:Some(size) },
                to:PointerTarget::Element { page_id:page, element_id:group, size_id:Some(size) },
                wiring:None, comment:String::new(),
                play:Some(PlayAction::Swap { element:group, with_element:group_ids[2] }), play_comment:String::new(),
            });
        }
        let migrated=desegnos_core::prepare_document_open(&compound)
            .expect("plain free native composites can migrate without changing Play");
        assert!(migrated.has_only_document_layouts());
        let compounds=BTreeMap::from([(group_ids[0],group_ids[2]),(group_ids[1],group_ids[2])]);
        for viewport in ["--window-size=1150,770","--window-size=700,650"] {
            let wanted=inspect_at(&compound,false,compounds.clone(),viewport);
            let actual=inspect_at(&migrated,false,compounds.clone(),viewport);
            assert_eq!(actual,wanted);
            assert_eq!(actual[3]["children"].as_array().unwrap().len(),7);
            assert_eq!(actual[4]["children"].as_array().unwrap().len(),7);
            assert_eq!(actual[3]["children"][6]["text"],"Action");
            assert_eq!(actual[4]["children"][6]["fill"],"rgb(51, 85, 119)");
            assert_eq!(actual[3]["children"][2]["text"],"Live label");
            assert_eq!(actual[4]["children"][1]["radius"],"50%");
            assert_eq!(actual[4]["children"][3]["line"],"#a32fc2");
            assert_eq!(actual[4]["children"][4]["path"],actual[5]["children"][4]["path"]);
            assert!(actual[4]["children"][4]["path"].as_str().is_some_and(|d| d.ends_with('Z')));
            assert_eq!(actual[4]["children"][0]["strokeColour"],"rgb(167, 57, 18)");
            assert_eq!(actual[3]["children"][5]["src"],actual[5]["children"][5]["src"]);
            assert_eq!(actual[4]["children"][5]["decodedWidth"],4);
            assert_eq!(actual[4]["children"][5]["objectFit"],actual[5]["children"][5]["objectFit"]);
            assert_eq!(actual[6],true,"child hooks must never collide between recipients or their donor");
            assert_eq!(actual[7],true,"clicks on copied child paint must resolve to the original recipient");
            assert_eq!(inspect_at(&compound,false,BTreeMap::new(),viewport),
                inspect_at(&migrated,false,BTreeMap::new(),viewport));
        }

        // The very same native source containing an image, button, ellipse,
        // line and Pen path must transfer across independent artboards.
        let mut remote_compound=compound.clone();
        let donor=remote_compound.pages[0].sizes[0].legacy_elements_mut()
            .pop().expect("final root is the donor group");
        assert_eq!(donor.id,group_ids[2]);
        let mut donor_page=cross.page(remote_scope.0).unwrap().clone();
        donor_page.sizes[0].replace_legacy_elements(vec![donor].into());
        remote_compound.pages.push(donor_page);
        let remote=desegnos_core::prepare_document_open(&remote_compound).unwrap_or_else(||panic!(
            "media/vector detached native source: {:?}",desegnos_core::prepare_document_projects(&remote_compound).err()));
        assert!(remote.has_only_document_layouts(),"{:?}",desegnos_core::prepare_document_projects(&remote_compound).err());
        let remote_pixels=|project:&Project,viewport:&str| {
            let play=Play {
                editor:None, id:Uuid::new_v4(), boundary:page,size,camera:[0.;3],hidden:BTreeMap::from([(id,false)]),
                swaps:compounds.clone(),generation:2,parked:Default::default(), notes_open:false,swap_notice:None,transition:None,transition_seq:0,
            };
            let working=super::project_with_play_state(project,&play);
            let doc=desegnos_core::CanvasDocument::for_editor_layout(&working,page,size).unwrap();
            let temp=std::env::temp_dir().join(format!("desegnos-remote-paint-{}",Uuid::new_v4()));
            std::fs::create_dir_all(&temp).unwrap();
            for (relative,data) in &doc.assets {
                let file=temp.join(relative);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file,data.as_slice()).unwrap();
            }
            std::fs::write(temp.join("index.css"),&doc.css).unwrap();
            std::fs::write(temp.join("behaviours.js"),&doc.js).unwrap();
            std::fs::write(temp.join("index.html"),&doc.html).unwrap();
            let shot=temp.join("paint.png");
            let run=std::process::Command::new(browser).args([
                "--headless=new","--disable-gpu","--no-first-run","--no-default-browser-check",
                viewport,"--virtual-time-budget=1000",&format!("--screenshot={}",shot.display()),
                &format!("file://{}/index.html",temp.display()),
            ]).output().unwrap();
            let result=std::fs::read(&shot).unwrap_or_default();
            let _=std::fs::remove_dir_all(&temp);
            assert!(run.status.success(),"{}",String::from_utf8_lossy(&run.stderr));
            image::load_from_memory(&result).unwrap().to_rgba8()
        };
        for viewport in ["--window-size=1150,770","--window-size=700,650"] {
            let wanted=inspect_at(&remote_compound,false,compounds.clone(),viewport);
            let actual=inspect_at(&remote,false,compounds.clone(),viewport);
            assert_eq!(actual,wanted,"remote compound paint at {viewport}");
            assert_eq!(actual[3]["children"][5]["decodedWidth"],4);
            assert_eq!(actual[4]["children"][6]["text"],"Action");
            assert_eq!(actual[5],true);
            assert_eq!(actual[6],true);
            let old_paint=remote_pixels(&remote_compound,viewport);
            let new_paint=remote_pixels(&remote,viewport);
            assert_eq!(old_paint.dimensions(),new_paint.dimensions());
            let changed=old_paint.pixels().zip(new_paint.pixels()).filter(|(a,b)|a!=b).count();
            assert_eq!(changed,0,"remote native Play changed rendered pixels at {viewport}");
            assert_eq!(inspect_at(&remote_compound,false,BTreeMap::new(),viewport),
                inspect_at(&remote,false,BTreeMap::new(),viewport));
        }

    }

    #[test]
    fn logical_group_play_visibility_stages_only_the_group_and_keeps_child_visibility() {
        logical_group_play_visibility(false);
    }

    #[test]
    fn private_logical_group_play_visibility_keeps_author_markers() {
        logical_group_play_visibility(true);
    }

    fn logical_group_play_visibility(private: bool) {
        use desegnos_core::{CanvasDocument, PageCode, SharedPageCode, PrivateLayerProperties};
        let mut project =
            Project::untitled("Logical Play".into(), Appearance::Light, CanvasTemplate::Website)
                .unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].sizes[0].id;
        let [group, visible, hidden, neighbor] =
            [301, 302, 303, 304].map(Uuid::from_u128);
        let markers=if private {r#" data-d-visible="author" data-desegnos-editor-visible="author" data-desegnos-logical-hidden="author""#} else {""};
        let mut source = SharedPageCode::new(PageCode {
            html: format!(r#"<main><div data-d="{group}" data-d-kind="group"{markers}></div><div data-d="{visible}" style="display:flex!important"></div><div data-d="{hidden}" hidden></div><div data-d="{neighbor}"></div></main>"#),
            css: String::new(),
            js: String::new(),
        }).with_logical_groups(BTreeMap::from([(group, vec![visible, hidden])])).unwrap();
        if private {
            source=source.with_private_layer_metadata(BTreeMap::from([(group,PrivateLayerProperties {
                visible:Some(true),logical_hidden:Some(false),..Default::default()
            })])).unwrap();
        }
        project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let mut play = Play {
            editor:None, id:Uuid::new_v4(), boundary: page,
            size,
            camera: [0.; 3],
            hidden: BTreeMap::new(),
            swaps: BTreeMap::new(),
            generation: 2,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let render = |candidate: &Project|
            CanvasDocument::for_editor_layout(candidate, page, size).unwrap();
        assert!(set_visibility(&mut play, group, true));
        assert!(set_visibility(&mut play, visible, false));
        let hidden_project = super::project_with_play_state(&project, &play);
        let hidden_doc = render(&hidden_project);
        assert!(!hidden_project.pages[0].sizes[0].document_source().unwrap()
            .js.contains("desegnos-play-show"));
        assert!(hidden_doc.css.contains("desegnos-logical-visibility"));
        if private {
            let transient=hidden_project.pages[0].sizes[0].document_source().unwrap();
            assert!(transient.html.contains(markers));
            assert_eq!(transient.private_layer_metadata()[&group].logical_hidden,Some(true));
        }
        for id in [group, visible, hidden] {
            assert!(hidden_doc.css.contains(&format!("[data-d=\"{id}\"]")));
        }
        assert!(!hidden_doc.css.contains(&format!("[data-d=\"{neighbor}\"]")));
        assert!(hidden_doc.html.contains("display:none!important"));
        assert!(set_visibility(&mut play, group, false));
        let shown_project = super::project_with_play_state(&project, &play);
        let shown = render(&shown_project);
        assert!(!shown.css.contains("desegnos-logical-visibility"));
        if private {
            let transient=shown_project.pages[0].sizes[0].document_source().unwrap();
            assert!(transient.html.contains(markers));
            assert_eq!(transient.private_layer_metadata()[&group].logical_hidden,Some(false));
        }
        assert!(shown.assets.values().any(|file| {
            std::str::from_utf8(file).is_ok_and(|js| js.contains("desegnos-play-show"))
        }));
        assert!(shown.html.contains(r#"style="display:flex!important""#));
        assert!(shown_project.pages[0].sizes[0].document_source().unwrap()
            .layer_index().unwrap().get(hidden).unwrap().html_hidden);
        assert_eq!(project.pages[0].sizes[0].document_source().unwrap(), &source);
    }

    #[test]
    fn mixed_legacy_play_keeps_live_and_generated_targets_when_expanding_slots() {
        use desegnos_core::{CanvasDocument, PageCode, PlayAction, Pointer, PointerKind, PointerSource, PointerTarget};
        let browser = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"]
            .into_iter().find(|bin| std::env::var_os("PATH").is_some_and(|p|
                std::env::split_paths(&p).any(|d| d.join(bin).is_file())));
        let mut legacy = Project::untitled("Mixed Play".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let page = legacy.pages[0].id;
        let size = legacy.pages[0].sizes[0].id;
        let trigger = layer(501, "Toggle");
        let mut target = layer(502, "");
        target.style.fill = Some("#d52e87".into());
        target.rect = Rect {x:80.,y:100.,width:150.,height:75.};
        let peer = layer(503, "");
        let authored = layer(504, "Authored");
        let [button, generated, sibling, live] = [trigger.id,target.id,peer.id,authored.id];
        legacy.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<!doctype html><html><body><div class="desegnos-viewport"><main class="desegnos-page"><button data-d="{button}" id="trigger">Toggle</button><template data-desegnos-model data-d="{generated}"></template><div data-d="{live}" id="live">Authored</div><div data-d="{sibling}" id="peer"></div></main></div></body></html>"#),
            css:"#live,#peer{position:absolute;left:280px;top:100px;width:130px;height:75px}#live{background:#328fca}#peer{left:480px;background:#37a369}".into(),
            js:String::new(),
        }.into()));
        legacy.pages[0].sizes[0].replace_legacy_elements(vec![trigger,target,peer,authored].into());
        for id in [generated,live] {
            legacy.pointers.push(Pointer {
                id:Uuid::new_v4(),kind:PointerKind::Change,
                from:PointerSource::Element {page_id:page,element_id:button,size_id:Some(size)},
                to:PointerTarget::Element {page_id:page,element_id:id,size_id:Some(size)},
                wiring:None,comment:"Play target".into(),
                play:Some(PlayAction::Toggle{element:id}),play_comment:String::new(),
            });
        }
        let candidate = desegnos_core::prepare_document_open(&legacy).expect("ordinary Open should expand the live slot");
        let code = candidate.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(!code.html.contains("data-desegnos-model"));
        assert_eq!(candidate.pointer_states(),legacy.pointer_states());
        assert_eq!(candidate.pointers,legacy.pointers);
        let Some(browser) = browser else { return };
        let play = |hidden| Play {
            editor:None, id:Uuid::new_v4(), boundary:page,size,camera:[0.;3],
            hidden:BTreeMap::from([(generated,hidden),(live,hidden)]),swaps:BTreeMap::new(),
            generation:2,parked:Default::default(), notes_open:false,swap_notice:None,transition:None,transition_seq:0,
        };
        let temp=std::env::temp_dir().join(format!("desegnos-mixed-play-{}",Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let inspect=|project:&Project| {
            let doc=CanvasDocument::for_editor_layout(project,page,size).unwrap();
            for (rel,contents) in &doc.assets {
                let dest=temp.join(rel);
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::write(dest,contents.as_slice()).unwrap();
            }
            std::fs::write(temp.join("index.css"),doc.css).unwrap();
            std::fs::write(temp.join("behaviours.js"),doc.js).unwrap();
            let probe=format!(r#"<script>addEventListener('load',()=>setTimeout(()=>{{
                document.getElementById('peer').dataset.result=JSON.stringify(['{generated}','{live}','{sibling}'].map(id=>{{
                  const el=document.querySelector('[data-d="'+id+'"]'); const r=el.getBoundingClientRect();
                  return [getComputedStyle(el).display,r.x,r.y,r.width,r.height,getComputedStyle(el).backgroundColor];
                }}));
            }},0));</script>"#);
            let entry=temp.join("index.html");
            std::fs::write(&entry,doc.html.replace("</body>", &format!("{probe}</body>"))).unwrap();
            let run=std::process::Command::new(browser).args([
                "--headless=new","--disable-gpu","--no-first-run","--no-default-browser-check",
                "--window-size=900,650","--virtual-time-budget=700","--dump-dom",
                &format!("file://{}",entry.display()),
            ]).output().unwrap();
            assert!(run.status.success());
            let output=String::from_utf8_lossy(&run.stdout);
            let start=output.find("data-result=\"").expect("browser must print measured paint state")+13;
            let end=output[start..].find('"').unwrap()+start;
            serde_json::from_str::<serde_json::Value>(&output[start..end].replace("&quot;", "\"")).unwrap()
        };
        let before=inspect(&legacy);
        assert_eq!(inspect(&candidate),before);
        let hidden=inspect(&super::project_with_play_state(&candidate,&play(true)));
        assert_eq!(hidden[0][0],"none");
        assert_eq!(hidden[1][0],"none");
        assert_eq!(hidden[2],before[2]);
        assert_eq!(inspect(&super::project_with_play_state(&candidate,&play(false))),before);
        assert_eq!(candidate.pages[0].sizes[0].document_source().unwrap(),&code);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn play_show_resolves_nested_css_variables_media_important_and_neighbor_stability_in_chromium() {
        let browser = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"]
            .into_iter()
            .find(|bin| {
                std::env::var_os("PATH").is_some_and(|p| {
                    std::env::split_paths(&p).any(|d| d.join(bin).is_file())
                })
            });
        let Some(browser) = browser else {
            return;
        };

        let mut project =
            Project::untitled("Play Show Matrix".into(), Appearance::Light, CanvasTemplate::Website)
                .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;

        let trigger_id = Uuid::from_u128(0x90ff);
        let ids: Vec<Uuid> = (1..=6).map(|n| Uuid::from_u128(0x9000 + n)).collect();
        project.pages[0].sizes[0].replace_legacy_elements(ids
            .iter()
            .enumerate()
            .map(|(idx, &id)| {
                let mut el = layer(id.as_u128(), &format!("row-{idx}"));
                el.visible = false;
                el
            })
            .collect::<Vec<_>>()
            .into());
        let trigger = layer(trigger_id.as_u128(), "Show rows");
        project.pages[0].sizes[0].legacy_elements_mut().push(trigger);
        use desegnos_core::{PlayAction, Pointer, PointerKind, PointerSource, PointerTarget};
        for (i, &id) in ids.iter().enumerate() {
            let action = match i % 3 {
                0 => PlayAction::Show { element: id },
                1 => PlayAction::Toggle { element: id },
                _ => PlayAction::Hide { element: id },
            };
            project.pointers.push(Pointer {
                id: Uuid::new_v4(), kind: PointerKind::Change,
                from: PointerSource::Element { page_id, element_id: trigger_id, size_id: Some(size_id) },
                to: PointerTarget::Element { page_id, element_id: id, size_id: Some(size_id) },
                wiring: None, play: Some(action), play_comment: String::new(), comment: String::new(),
            });
        }

        // 6 variants in one document:
        // r0: CSS Nesting `#r0 { display:flex; & { display:none } }`
        // r1: Deep CSS Nesting with variable `#r1 { display:flex; & { --h:none; @media (min-width:10px) { display:var(--h) } } }`
        // r2: Inactive @media + @supports `#r2 { display:flex } @media(max-width:5px){ #r2{display:grid} } @supports(display:impossible-demo){ #r2{display:block} } #r2 { display:none }`
        // r3: Inline visible variable hidden by stylesheet !important (`style="--vis:flex;display:var(--vis)"` + `#r3 { display:none!important }`)
        // r4: Stylesheet !important variable hide before visible variable flex (`#r4{display:block} #r4{--c:none;display:var(--c)!important} #r4{--v:flex;display:var(--v)}`)
        // r5: Inline variable resolving to none overriding stylesheet grid (`style="--vis:none;display:var(--vis)"` + `#r5 { display:grid; grid-template-columns:70px 70px }`)
        // Plus an untouched sibling `#neighbor` whose position must remain stable.
        let html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
            <div id="r0" data-d="{id0}"><div class="c"></div><div class="c"></div></div>
            <div id="r1" data-d="{id1}"><div class="c"></div><div class="c"></div></div>
            <div id="r2" data-d="{id2}"><div class="c"></div><div class="c"></div></div>
            <div id="r3" data-d="{id3}" style="--vis:flex;display:var(--vis)"><div class="c"></div><div class="c"></div></div>
            <div id="r4" data-d="{id4}"><div class="c"></div><div class="c"></div></div>
            <div id="r5" data-d="{id5}" style="--vis:none;display:var(--vis)"><div class="c"></div><div class="c"></div></div>
            <div id="neighbor" class="c"></div>
            <button data-d="{trigger_id}" style="position:absolute;left:620px;top:42px">Show rows</button>
            </body></html>"#,
            id0 = ids[0],
            id1 = ids[1],
            id2 = ids[2],
            id3 = ids[3],
            id4 = ids[4],
            id5 = ids[5],
        );
        let css = r#"
            html,body{margin:0;padding:0;width:800px;height:600px;}
            .c{width:70px;height:32px;background:#2563eb;}
            #r0 { display:flex; & { display:none; } }
            #r1 { display:flex; & { --h:none; @media (min-width:10px) { display:var(--h); } } }
            #r2 { display:flex; }
            @media (max-width:5px) { #r2 { display:grid; } }
            @supports (display:impossible-demo) { #r2 { display:block; } }
            #r2 { display:none; }
            #r3 { display:none !important; }
            #r4 { display:block; }
            #r4 { --c:none; display:var(--c) !important; }
            #r4 { --v:flex; display:var(--v); }
            #r5 { display:grid; grid-template-columns:70px 70px; }
            #neighbor { position:absolute; left:500px; top:40px; }
        "#;
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: html.into(),
                css: css.into(),
                js: String::new(),
            }
            .into(),
        ));

        let play = Play {
            editor:None, id:Uuid::new_v4(), boundary: page_id,
            size: size_id,
            camera: [0.; 3],
            hidden: ids.iter().map(|&id| (id, false)).collect(),
            swaps: BTreeMap::new(),
            generation: 2,
            parked:Default::default(), notes_open:false,
            swap_notice: None,
            transition: None,
            transition_seq: 0,
        };
        let inspect = |source: &Project| {
            let shown = super::project_with_play_state(source, &play);
            let doc = desegnos_core::CanvasDocument::for_editor_layout(&shown, page_id, size_id).unwrap();

            let temp = std::env::temp_dir().join(format!("desegnos-play-show-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&temp).unwrap();
            for (rel, bytes) in &doc.assets {
                let dest = temp.join(rel);
                if let Some(p) = dest.parent() {
                    std::fs::create_dir_all(p).unwrap();
                }
                std::fs::write(dest, bytes.as_slice()).unwrap();
            }
            std::fs::write(temp.join("index.css"), &doc.css).unwrap();
            std::fs::write(temp.join("behaviours.js"), &doc.js).unwrap();
            let probe_js = r#"
(()=>{const run=()=>{const out={};for(const k of ['r0','r1','r2','r3','r4','r5']){const el=document.getElementById(k);const kids=el.children;const a=kids[0].getBoundingClientRect();const b=kids[1].getBoundingClientRect();out[k]={display:getComputedStyle(el).display,ax:a.left,ay:a.top,bx:b.left,by:b.top};}const n=document.getElementById('neighbor').getBoundingClientRect();out.neighbor={x:n.left,y:n.top};const t=document.createElement('script');t.id='__play_probe__';t.type='application/json';t.textContent=JSON.stringify(out);document.body.appendChild(t);};if(document.readyState==='complete')setTimeout(run,0);else window.addEventListener('load',()=>setTimeout(run,0),{once:true});})();
    "#;
            let staged_html = doc
                .html
                .replace("<link rel=\"stylesheet\" href=\"index.css\">", &format!("<style>{}</style>", doc.css))
                .replace("</body>", &format!("<script>{probe_js}</script></body>"));
            let index = temp.join("index.html");
            std::fs::write(&index, staged_html).unwrap();

            let output = std::process::Command::new(browser)
                .args([
                    "--headless=new",
                    "--disable-gpu",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--window-size=800,600",
                    "--virtual-time-budget=1000",
                    "--dump-dom",
                    &format!("file://{}", index.display()),
                ])
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&temp);
            assert!(output.status.success());
            let dom = String::from_utf8_lossy(&output.stdout);
            let marker = "id=\"__play_probe__\"";
            let start = dom.find(marker).expect("play probe script");
            let j0 = start + dom[start..].find('>').unwrap() + 1;
            let j1 = j0 + dom[j0..].find("</script>").unwrap();
            serde_json::from_str::<serde_json::Value>(&dom[j0..j1]).unwrap()
        };
        let canonical = desegnos_core::prepare_document_open(&project)
            .expect("authored pointer targets with real DOM hooks can migrate on ordinary Open");
        assert!(canonical.has_only_document_layouts());
        assert_eq!(canonical.pointers, project.pointers);
        assert!(canonical.pointers.iter().all(|pointer| !pointer.is_broken(&canonical)));
        let parsed = inspect(&project);
        let after = inspect(&canonical);
        assert_eq!(after, parsed, "Play Show must remain visually identical after migration");

        for (key, expected_display) in [
            ("r0", "flex"),
            ("r1", "flex"),
            ("r2", "flex"),
            ("r3", "flex"),
            ("r4", "flex"),
            ("r5", "grid"),
        ] {
            let row = &parsed[key];
            assert_eq!(
                row["display"].as_str(),
                Some(expected_display),
                "{key} resolved wrong display: {row}"
            );
            let ay = row["ay"].as_f64().unwrap();
            let by = row["by"].as_f64().unwrap();
            let ax = row["ax"].as_f64().unwrap();
            let bx = row["bx"].as_f64().unwrap();
            assert!(
                (ay - by).abs() < 1.0 && (bx - ax - 70.0).abs() < 1.0,
                "{key} children did not lay out side-by-side: {row}"
            );
        }
        assert_eq!(parsed["neighbor"]["x"].as_f64(), Some(500.0));
        assert_eq!(parsed["neighbor"]["y"].as_f64(), Some(40.0));
    }

    #[test]
    fn slide_transition_resolution_is_directional_between_forward_and_reverse_slides() {
        use desegnos_core::{
            Appearance, Command, OutputType, Page, Project, SlideTransition, SlideTransitionKind,
            Viewport,
        };
        let mut project = Project::new(
            "Deck".into(),
            Viewport { width: 1280, height: 720 },
            Appearance::Light,
        )
        .unwrap();
        let s1 = project.pages[0].id;
        project = project
            .apply(
                project.revision,
                Command::SetPageOutput {
                    page_id: s1,
                    output: OutputType::Slide,
                },
            )
            .unwrap();
        for (idx, (name, path, x)) in [("Slide 2", "/slide-2", 1400.0), ("Slide 3", "/slide-3", 2800.0)]
            .into_iter()
            .enumerate()
        {
            let mut size = project.pages[0].sizes[0].clone();
            size.id = Uuid::from_u128(29410 + idx as u128);
            size.x = x;
            let page = Page {
                id: Uuid::from_u128(29400 + idx as u128),
                name: name.into(),
                path: path.into(),
                included: true,
                output: OutputType::Slide,
                sizes: vec![size].into(),
                background: "#ffffff".into(),
                appearance: None,
            };
            project = project
                .apply(
                    project.revision,
                    Command::CreateBoundary {
                        page,
                        after_page_id: None,
                        moves: vec![],
                        reference: vec![],
                    },
                )
                .unwrap();
        }
        let s2 = project.pages[1].id;
        let s3 = project.pages[2].id;
        let push_h = SlideTransition {
            kind: SlideTransitionKind::PushHorizontal,
            duration: 0.45,
        };
        project = project
            .apply(
                project.revision,
                Command::SetSlideTransitions {
                    page_ids: vec![s2],
                    transition: Some(push_h),
                },
            )
            .unwrap();

        assert_eq!(
            super::resolve_slide_transition_for_navigation(&project, s1, s2),
            Some((push_h, true)),
            "advancing 1 -> 2 runs Slide 2's entering transition forward"
        );
        assert_eq!(
            super::resolve_slide_transition_for_navigation(&project, s2, s1),
            Some((push_h, false)),
            "going back 2 -> 1 reverses Slide 2's transition"
        );
        assert_eq!(
            super::resolve_slide_transition_for_navigation(&project, s2, s3),
            None,
            "advancing 2 -> 3 with None on Slide 3 switches immediately"
        );
        assert_eq!(
            super::resolve_slide_transition_for_navigation(&project, s3, s2),
            None,
            "going back 3 -> 2 uses Slide 3's None transition"
        );
        assert!((super::ease_slide_transition(0.0) - 0.0).abs() < 1e-9);
        assert!((super::ease_slide_transition(1.0) - 1.0).abs() < 1e-9);
        assert!(super::ease_slide_transition(0.25) < super::ease_slide_transition(0.75));
    }
}
