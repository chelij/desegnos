// Narrow standalone SVG extraction for an actual single SVG artwork. Never
// approximate arbitrary HTML paint. Unsupported effects return null so the
// caller can explicitly retain the compositor's raster capture instead.
function selectionVectorSvg(target, scale) {
    const svg = target instanceof SVGSVGElement ? target : [...target.children].find(n=>n instanceof SVGSVGElement);
    if (!svg || (!target.isSameNode(svg)&&[...target.childNodes].some(n=>n!==svg&&(n.nodeType===1 || n.nodeType===3&&n.textContent.trim())))) return null;
    const hasPaint = s => s.backgroundImage!=='none'||s.backgroundColor!=='rgba(0, 0, 0, 0)'||s.boxShadow!=='none'||
        ['Top','Right','Bottom','Left'].some(k=>parseFloat(s['border'+k+'Width'])>0&&s['border'+k+'Color']!=='rgba(0, 0, 0, 0)');
    for(let n=svg;n;n=n.parentElement){
        const s=getComputedStyle(n);
        if(s.filter!=='none'||s.backdropFilter!=='none'||s.mixBlendMode!=='normal'||s.clipPath!=='none'||s.maskImage!=='none'||s.opacity!=='1')return null;
        if(n!==svg&&n!==document.body&&n!==document.documentElement&&(s.overflowX!=='visible'||s.overflowY!=='visible'))return null;
        if((n===target||n===svg)&&(hasPaint(s)||s.outlineStyle!=='none'||['::before','::after'].some(p=>!['none','normal'].includes(getComputedStyle(n,p).content))))return null;
        if(n===svg&&s.overflow!=='visible')return null;
    }
    const matrix=svg.getScreenCTM();
    if(!matrix||![matrix.a,matrix.b,matrix.c,matrix.d,matrix.e,matrix.f].every(Number.isFinite))return null;
    const allowed=new Set(['svg','defs','g','path','line','rect','circle','ellipse','polygon','polyline','marker','clipPath','mask','use','linearGradient','radialGradient','stop','title','desc']);
    const nodes=[svg,...svg.querySelectorAll('*')];if(nodes.some(n=>!allowed.has(n.localName)))return null;
    const ids=new Set(nodes.map(n=>n.id).filter(Boolean));
    const norm=v=>v.replace(/url\((?:"|')?([^)"']+)(?:"|')?\)/g,(all,source)=>{
        const at=source.lastIndexOf('#');const id=at>=0?source.slice(at+1):'';
        if(!ids.has(id)||at>0 && new URL(source.slice(0,at),location.href).href!==location.href.split('#')[0])throw new Error('external paint reference');
        return 'url(#'+id+')';
    });
    const clone=svg.cloneNode(true), copies=[clone,...clone.querySelectorAll('*')];
    // Keep source presentation attrs and custom property bindings for our
    // aligned path/use shadow tree. Computed direct declarations otherwise
    // make class-scoped source paint independent from the page stylesheet.
    const paintProps=['fill','fill-opacity','fill-rule','stroke','stroke-width','stroke-opacity','stroke-linecap','stroke-linejoin','stroke-miterlimit','stroke-dasharray','stroke-dashoffset','color','opacity','visibility','vector-effect','paint-order','stop-color','stop-opacity','clip-path','clip-rule','mask','mask-type','marker-start','marker-mid','marker-end'];
    try{
        for(let i=0;i<nodes.length;i++){
            const src=nodes[i],dst=copies[i],cs=getComputedStyle(src),managed=src.hasAttribute('data-d-stroke-align');
            if(cs.filter!=='none'||cs.mixBlendMode!=='normal'||cs.transform!== 'none'&&!src.hasAttribute('transform')&&src!==svg)return null;
            // SVG CSS variables (including palette tokens) are inherited at
            // the vector viewport. Keep actual authored use overrides intact.
            if(i===0)for(const name of cs){if(name.startsWith('--'))dst.style.setProperty(name,cs.getPropertyValue(name));}
            for(const prop of paintProps){
                if(managed&&['fill','stroke','stroke-width'].includes(prop))continue;
                let value=cs.getPropertyValue(prop);if(!value)continue;
                if(prop==='stroke-width'&&cs.vectorEffect==='non-scaling-stroke'&&scale!==1){
                    const n=parseFloat(value);if(!Number.isFinite(n))return null;value=(n*scale)+'px';
                }
                // Owned helper styles reset all CSS with important declarations.
                // Preserve priority when freezing computed paint so all cannot
                // override the explicit context-stroke or mask/clip bindings.
                const priority=dst.style.getPropertyPriority(prop)||
                    (src.closest('[data-d-stroke-def],[data-d-stroke-decoration]')?'important':'');
                dst.style.setProperty(prop,norm(value),priority);
            }
            if(managed&&cs.vectorEffect==='non-scaling-stroke'&&scale!==1){
                const raw=src.getAttribute('data-d-stroke-original-width')||'1';const n=parseFloat(raw);if(!Number.isFinite(n))return null;
                dst.setAttribute('stroke-width','calc(var(--desegnos-stroke-multiplier,1) * '+(n*scale)+'px)');
            }
            // Authoring hooks are inert outside the editor; marker and source
            // ids remain because their fragment references must still resolve.
            for(const attr of [...dst.attributes])if(/^on/i.test(attr.name))dst.removeAttribute(attr.name);
            const href=dst.getAttribute('href')||dst.getAttribute('xlink:href');if(href&&(!href.startsWith('#')||!ids.has(href.slice(1))))return null;
        }
        const group=document.createElementNS('http://www.w3.org/2000/svg','g');
        // Copy inherited palette variables/paint to the outer user-space
        // group, keeping the selected vector's exact screen transform.
        group.setAttribute('style',clone.getAttribute('style')||'');
        for(const name of [...group.style])if(!name.startsWith('--')&&!paintProps.includes(name))group.style.removeProperty(name);
        group.setAttribute('transform','matrix('+[matrix.a,matrix.b,matrix.c,matrix.d,matrix.e,matrix.f].join(' ')+')');
        while(clone.firstChild)group.append(clone.firstChild);
        return new XMLSerializer().serializeToString(group);
    }catch{return null;}
}
