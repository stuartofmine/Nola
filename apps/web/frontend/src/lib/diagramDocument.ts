/** Strip model-hardcoded classDef / style / linkStyle / class color overrides so Nola's
 * Mermaid v11 Neo light/dark tech theme always renders cohesive colors. */
export function stripMermaidHardcodedStyles(source: string): string {
    return source
        .split(/\r?\n/)
        .filter(line => !/^\s*(classDef|style|linkStyle|class)\s+/i.test(line))
        .join('\n')
        .trim();
}

/** Render model diagrams in an opaque sandbox, using only the bundled library.
 * Source never becomes executable HTML; no network or parent-page access. */
export function diagramDocument(source: string, libraryUrl: string, dark: boolean): string {
    const cleanedSource = stripMermaidHardcodedStyles(source);
    const literal = JSON.stringify(cleanedSource).replaceAll('<', '\\u003c').replaceAll('>', '\\u003e');
    const script = new URL(libraryUrl);
    if (!['http:', 'https:'].includes(script.protocol)) throw new Error('Invalid diagram library URL');
    const url = script.href.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');
    const themeVars = dark
        ? {
              darkMode: true,
              background: 'transparent',
              fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", sans-serif',
              fontSize: '13.5px',
              primaryColor: '#151c2c',
              primaryTextColor: '#f1f5f9',
              primaryBorderColor: '#38bdf8',
              secondaryColor: '#131926',
              secondaryTextColor: '#e2e8f0',
              secondaryBorderColor: '#6366f1',
              tertiaryColor: '#111622',
              tertiaryTextColor: '#cbd5e1',
              tertiaryBorderColor: '#334155',
              lineColor: '#38bdf8',
              textColor: '#e2e8f0',
              mainBkg: '#151c2c',
              nodeBorder: '#38bdf8',
              clusterBkg: '#0f1420',
              clusterBorder: '#334155',
              edgeLabelBackground: '#0d111a',
              actorBkg: '#151c2c',
              actorBorder: '#38bdf8',
              actorTextColor: '#f1f5f9',
              signalColor: '#7dd3fc',
              signalTextColor: '#e2e8f0',
          }
        : {
              darkMode: false,
              background: 'transparent',
              fontFamily: 'Inter, -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", sans-serif',
              fontSize: '13.5px',
              primaryColor: '#f0f7ff',
              primaryTextColor: '#0f172a',
              primaryBorderColor: '#0284c7',
              secondaryColor: '#f5f3ff',
              secondaryTextColor: '#1e1b4b',
              secondaryBorderColor: '#6366f1',
              tertiaryColor: '#f8fafc',
              tertiaryTextColor: '#334155',
              tertiaryBorderColor: '#cbd5e1',
              lineColor: '#0284c7',
              textColor: '#0f172a',
              mainBkg: '#f0f7ff',
              nodeBorder: '#0284c7',
              clusterBkg: '#f8fafc',
              clusterBorder: '#cbd5e1',
              edgeLabelBackground: '#ffffff',
              actorBkg: '#f0f7ff',
              actorBorder: '#0284c7',
              actorTextColor: '#0f172a',
              signalColor: '#0369a1',
              signalTextColor: '#0f172a',
          };
    const varsJson = JSON.stringify(themeVars).replaceAll('<', '\\u003c').replaceAll('>', '\\u003e');
    const bg = dark ? '#000000' : '#f6f6f8';
    const dot = dark ? 'rgba(148,163,184,0.14)' : 'rgba(15,23,42,0.08)';
    const fg = dark ? '#f5f5f7' : '#111113';
    const nodeShadow = dark
        ? 'drop-shadow(0 4px 12px rgba(2,6,23,0.55)) drop-shadow(0 0 1px rgba(56,189,248,0.28))'
        : 'drop-shadow(0 3px 10px rgba(15,23,42,0.08))';
    return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src ${script.origin} 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
<style>
html,body{margin:0;padding:0;width:100%;min-height:100%;background-color:${bg};background-image:radial-gradient(${dot} 1px,transparent 1px);background-size:18px 18px;color:${fg};font:13.5px Inter,-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased}
#stage{padding:20px;box-sizing:border-box;min-width:100%;display:flex;justify-content:center;align-items:flex-start}
#diagram{display:inline-block;line-height:0}
#diagram svg{display:block;max-width:none!important;overflow:visible}
.node rect,.node polygon,.node path{rx:10px;ry:10px;stroke-width:1.45px;filter:${nodeShadow}}
.cluster rect{rx:14px;ry:14px;stroke-width:1.15px;stroke-dasharray:5 4}
.edgePath path.path,.flowchart-link{stroke-width:1.65px;stroke-linecap:round}
.edgeLabel{font-size:12px;font-weight:500}
a{pointer-events:none}
</style>
<script src="${url}"></script></head><body><div id="stage"><div id="diagram"></div></div><script>
const source=${literal};
let intrinsicW=0,intrinsicH=0,currentZoom=1;
const post=(status,w,h)=>parent.postMessage({type:'nola-diagram',status,width:Math.ceil(w||0),height:Math.ceil(h||document.documentElement.scrollHeight)},'*');
function applyLayout(z){
  currentZoom=Math.max(0.5,Math.min(3.0,Number(z)||1));
  const svg=document.querySelector('#diagram svg');
  if(!svg||intrinsicW<=0||intrinsicH<=0) return;
  const viewportW=Math.max(240,(window.innerWidth||document.documentElement.clientWidth||360)-40);
  const baseScale=Math.min(1.0,viewportW/intrinsicW);
  const w=Math.max(120,Math.round(intrinsicW*baseScale*currentZoom));
  const h=Math.max(100,Math.round(intrinsicH*baseScale*currentZoom));
  svg.setAttribute('width',String(w));
  svg.setAttribute('height',String(h));
  svg.style.width=w+'px';
  svg.style.height=h+'px';
  svg.style.maxWidth='none';
  document.getElementById('stage').style.justifyContent=w<=viewportW?'center':'flex-start';
  post('ready',w+40,h+40);
}
window.addEventListener('message',(ev)=>{
  if(ev.data&&ev.data.type==='nola-zoom') applyLayout(ev.data.zoom);
});
window.addEventListener('resize',()=>applyLayout(currentZoom));
try {
mermaid.initialize({
  startOnLoad:false,
  securityLevel:'strict',
  look:'neo',
  theme:'base',
  themeVariables:${varsJson},
  suppressErrorRendering:true,
  flowchart:{htmlLabels:false,curve:'basis',nodeSpacing:44,rankSpacing:52,padding:14,useMaxWidth:false},
  sequence:{useMaxWidth:false,actorMargin:48,boxMargin:10,mirrorActors:false}
});
mermaid.render('nola-graph',source).then(result=>{
  const el=document.getElementById('diagram');
  el.innerHTML=result.svg;
  const svg=el.querySelector('svg');
  if(svg){
    const vb=svg.viewBox&&svg.viewBox.baseVal;
    if(vb&&vb.width>0&&vb.height>0){intrinsicW=vb.width;intrinsicH=vb.height;}
    else{const r=svg.getBoundingClientRect();intrinsicW=r.width||480;intrinsicH=r.height||260;svg.setAttribute('viewBox','0 0 '+intrinsicW+' '+intrinsicH);}
    svg.removeAttribute('style');
  }
  requestAnimationFrame(()=>applyLayout(currentZoom));
}).catch(()=>post('failed',0,0));
} catch { post('failed',0,0); }
</script></body></html>`;
}
