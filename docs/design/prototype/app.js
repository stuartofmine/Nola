'use strict';
const icons={plus:'M12 5v14M5 12h14',search:'M21 21l-5-5M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0',chat:'M21 11a8 8 0 0 1-8 8H6l-4 3V11a9 9 0 0 1 19 0Z',grid:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',arrow:'M12 19V5m-6 6 6-6 6 6',back:'m14 6-6 6 6 6',chevron:'m9 5 7 7-7 7',down:'m6 9 6 6 6-6',sun:'M12 3v2m0 14v2M3 12h2m14 0h2M5.6 5.6 1.4 1.4m10 10 1.4 1.4M5.6 18.4 1.4-1.4m10-10 1.4-1.4M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0',moon:'M20 15a9 9 0 0 1-11-11 9 9 0 1 0 11 11Z',more:'M5 12h.01M12 12h.01M19 12h.01',close:'m6 6 12 12M6 18 18 6',check:'m5 12 4 4L19 6',file:'M14 2H5v20h14V7Zm0 0v6h5M8 12h8M8 16h6',models:'M12 3 3 8l9 5 9-5-9-5ZM3 12l9 5 9-5M3 16l9 5 9-5',calendar:'M4 5h16v16H4zM8 2v6m8-6v6M4 11h16',settings:'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM9 2h6l1 4 4 1 2 5-3 3v4l-5 3-3-3H7l-4-4 1-4-2-4 4-3Z',person:'M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM4 22v-3a8 8 0 0 1 16 0v3',clock:'M12 7v5l3 2M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0',copy:'M9 9h12v12H9zM5 15H2V2h13v3',retry:'M3 10a9 9 0 1 1 2 8M3 3v7h7',link:'m9 15 6-6M8 17l-2 2a4 4 0 0 1-6-6l5-5a4 4 0 0 1 6 0m2-1 2-2a4 4 0 0 1 6 6l-5 5a4 4 0 0 1-6 0',stop:'M6 6h12v12H6z',pin:'m8 3 8 0-1 7 4 3v2H5v-2l4-3-1-7ZM12 15v7',folder:'M2 6V3h7l3 3h10v15H2Z',logout:'M9 3H3v18h6M14 7l5 5-5 5M7 12h12',edit:'m16 3 5 5-13 13H3v-5ZM14 5l5 5',bell:'M5 17h14l-2-3V9a5 5 0 0 0-10 0v5Zm5 3h4'};
Object.assign(icons,window.nolaIconPaths);
const svg=(n,cls='')=>`<svg class="${cls}" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[n]||icons.chat}"/></svg>`;
const esc=s=>String(s??'').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const fixtures=[
{id:'design',title:'让 Nola 更像 Nola',preview:'研究 · 一套语言，从对话延伸到整个产品',time:'刚刚',group:'今天',experts:['研究','写作'],pending:true,messages:[{role:'user',text:'我们需要自己的设计语言，整个 Nola 都要优雅、易用。先从手机对话列表开始。'},{role:'研究',text:'我想先保留一个简单的感受：无论有多少能力，你始终留在同一段对话里。\n\n手机上的第一眼，应该是你想继续的事情，而不是功能入口。标题、最近的上下文，再加上必要的参与者信息，就足够认出它。',permission:'pending'},{role:'写作',text:'让内容先被看见，让操作在需要时靠近。\n\n这不仅适用于列表。资料、模型和计划也应该使用同一种排版节奏，但不必长成一模一样的卡片。'}]},
{id:'weekend',title:'周末，去山里走走',preview:'不用赶路，留半天给没有计划的地方',time:'12:36',group:'今天',experts:[],messages:[{role:'user',text:'周末想找个地方走走，不想把行程排得太满。'},{role:'Nola',text:'那就把目标定小一点：一段山路，一顿好吃的，再留一点空白。\n\n上午慢慢出发，在山脚吃午饭；下午选一条能随时折返的路线。天气好的话，坐到太阳往下落再回去。\n\n你更想去安静的山里，还是有水的地方？'}]},
{id:'geometry',title:'把那道几何题讲明白',preview:'换一个辅助线，最后一步就直观了',time:'09:18',group:'今天',experts:['推理'],messages:[{role:'user',text:'能不能不要一上来就列公式？先给我一个直观的思路。'},{role:'推理',text:'可以。我们先把图形看成两块面积相同的区域，再观察它们共有的边。\n\n辅助线的作用不是增加条件，而是让原本分散的条件出现在同一个三角形里。下一步，我们可以把这条线画出来。'}]},
{id:'music',title:'适合雨天的歌',preview:'一点钢琴，一点爵士，不要太伤感',time:'昨天',group:'昨天',experts:[],messages:[{role:'user',text:'给雨天留一份歌单吧。'},{role:'Nola',text:'先从轻一点的钢琴开始，再慢慢转到爵士。不要让每首歌都在表达情绪，有些音乐只要陪着雨声就好。\n\n你想要纯音乐，还是也放几首有人声的？'}]},
{id:'compare',title:'本地模型，怎么选更合适',preview:'研究 · 对比已整理，写作还需要重试',time:'昨天',group:'昨天',experts:['研究','写作'],messages:[{role:'user',text:'帮我从速度、内存和日常体验三个角度，整理一个清楚的比较方法。'},{role:'研究',text:'先固定实际任务，再测同一组输入。分别记录首字延迟、生成速度和峰值内存，不用一个总分掩盖取舍。\n\n日常体验还包括长对话是否稳定、工具调用能否恢复，以及输出是否需要反复修正。'},{role:'写作',text:'',error:true}]},
{id:'photo',title:'给汤圆拍张照片',preview:'这张最像它平时的样子',time:'周日',group:'更早',experts:[],messages:[{role:'user',text:'想给猫拍一张自然一点的照片。'},{role:'Nola',text:'找一扇有柔光的窗，把镜头放到和它眼睛差不多的高度。先别叫它看镜头，让它自己做自己的事。\n\n最有意思的，往往是它刚刚注意到你的那一瞬间。'}]},
{id:'reading',title:'读到一句很喜欢的话',preview:'记下来，改天再回来想一想',time:'周六',group:'更早',experts:[],messages:[{role:'user',text:'有时只想记下一个念头，不需要马上得到答案。'},{role:'Nola',text:'那就先放在这里。等你想继续的时候，我们再从这一句开始。'}]},
{id:'long',title:'一次很长的讨论：跨平台界面如何保持一致，又不失去各自的原生体验',preview:'先统一信息和行为，再决定每端的布局',time:'周五',group:'更早',experts:['研究'],messages:[{role:'user',text:'手机和桌面，应该做到多一致？'},{role:'研究',text:'保持相同的身份、状态含义和操作结果，不必强求相同的布局。\n\n手机的返回路径、键盘避让和单手可达性，桌面的快捷键、多栏和窗口，都是材料本身的特点。尊重它们，反而会让产品更统一。'}]}
];
fixtures.find(value=>value.id==='compare').messages[1].research=true;
let conversations=structuredClone(fixtures);let page='conversations',activeId='design',query='',drafts={},selectedExperts=[],stream=null,searchScroll=0,modalReturn=null,settingsSection='',dataFilter='全部';let defaultModel='Qwen · 日常',models=[{name:'五档推理 · 演示模型',provider:'API 连接',info:'仅用于档位布局，无端点与凭据',state:'未配置 · 原型演示',reasoningEfforts:['none','low','medium','high','xhigh']},{name:'Qwen · 日常',provider:'本地模型',info:'快速回答、日常交流',state:'可用'},{name:'Claude · 深入',provider:'API 连接',info:'长文写作、复杂推理',state:'演示连接'},{name:'DeepSeek · 推理',provider:'API 连接',info:'数学与代码分析',state:'演示连接'}];let documents=[{name:'Nola 设计语言草案',type:'文档',info:'12 分钟前 · 个人工作区',size:'15 页'},{name:'产品研究摘记',type:'笔记',info:'昨天 · 手动整理',size:'8 条'},{name:'交互设计参考',type:'链接',info:'周日 · wxad.design',size:'3 篇'}];let plans=[{name:'每周留一点时间复盘',time:'每周日 20:00',next:'周日，20:00',on:true},{name:'整理这一周的阅读摘记',time:'每周五 18:30',next:'周五，18:30',on:false}];documents.push({name:'研究资料库',type:'数据源',info:'昨天 · 示例连接',location:'https://example.invalid/research',policy:'每次确认',health:'待检查',size:'演示',content:'这是数据源连接的演示配置，不含真实资料。'});let theme=localStorage.getItem('nola-prototype-theme')||'light';let reduced=localStorage.getItem('nola-prototype-reduced')==='true';
// Main is the only user-facing speaker; specialist records remain in their own child histories.
for(const c of conversations){
    const specialist=c.messages.filter(m=>!['user','Nola'].includes(m.role));
    c.expertHistory=Object.fromEntries((c.experts||[]).map(name=>[name,[{role:'main_agent',author:'Nola',text:'请根据你的职责完成这项子任务，并把结果交回主会话。'},...specialist.filter(m=>m.role===name)]]));
    let summarized=false;
    c.messages=c.messages.flatMap(m=>{
        if(['user','Nola'].includes(m.role))return [m];
        if(summarized)return [];summarized=true;
        const body=specialist.filter(item=>item.text).map(item=>item.text).join('\n\n');
        return [{role:'Nola',text:'我整理了相关分析。'+(body?'\n\n'+body:''),expertTasks:specialist.map(item=>({name:item.role,status:item.error?'未完成 · 可在专家会话核查':'已完成',summary:item.error?'演示子任务中断，已有结果保留。':item.text.split('\n\n')[0]})),...(m.permission?{permission:m.permission}:{}),...(specialist.some(item=>item.research)?{research:true}:{}),...(specialist.some(item=>item.error)?{error:false}:{})}];
    });
}
window.expertProcessHTML=function(m,cid){
    if(!m?.expertTasks?.length)return '';
    const incomplete=m.expertTasks.some(t=>t.status.includes('未完成'));
    return `<details class="expert-process-card"><summary><span>专家协作 · ${esc(m.expertTasks.map(t=>t.name).join('、'))}</span><small>${incomplete?'部分未完成':'已完成'}</small></summary><div class="expert-process-list">${m.expertTasks.map(t=>{const child=window.expertRolesModule?.childContexts?.(cid)?.find(x=>x.contextID===t.contextID);return `<div class="expert-process-item"><div><strong>${esc(t.name)}</strong><span>${esc(t.status)}</span><p>${esc(t.summary)}</p></div>${child?`<button type="button" class="text-action" data-action="eh:inspect:${encodeURIComponent(cid)}:${encodeURIComponent(child.contextID)}">查看专家会话</button>`:''}</div>`;}).join('')}</div></details>`;
};
if(new URLSearchParams(location.search).get('models')==='empty'){models=[];defaultModel='';for(const c of conversations)delete c.model;const first=conversations.find(c=>c.id===activeId);if(first){first.title='新对话';first.messages=[];first.preview='';first.experts=[];}}
const app=document.getElementById('app'),dialog=document.getElementById('dialog');
function applyTheme(){document.documentElement.dataset.theme=theme;document.documentElement.classList.toggle('reduced',reduced);localStorage.setItem('nola-prototype-theme',theme);localStorage.setItem('nola-prototype-reduced',reduced)}applyTheme();
function iconButton(n,label,action,cls=''){return `<button class="icon-btn ${cls}" aria-label="${label}" data-action="${action}" title="${label}">${svg(n)}</button>`}
function current(){return conversations.find(c=>c.id===activeId)}
function navigate(p,id){saveDraft();if(window.architectureModule?.getMode()==='desktop'&&p==='conversations'){window.architectureModule.openSection('chat');return;}if(window.architectureModule?.getMode()==='desktop'&&!['workspace','chat','conversations'].includes(p)){window.architectureModule.openRoute(p);return;}window.architectureModule?.beforeNavigate(p);if(dialog.open)closeDialog();if(page==='conversations')searchScroll=window.scrollY;if(id)activeId=id;page=p;settingsSection='';history.pushState({page:p,id:activeId},'',`#${p}${p==='chat'?'/'+activeId:''}`);render();if(p==='chat'){selectedExperts=window.expertRolesModule?.draftNames(activeId)||[];if(!window.mobileIM?.active()){render();scrollBottom()}}else window.scrollTo(0,p==='conversations'?searchScroll:0);window.architectureModule?.nav()}
function saveDraft(){const t=document.querySelector('#compose');if(t)drafts[t.closest('.studio-center')?.dataset.context||activeId]=t.value}
function rail(){return `<aside class="rail">${window.architectureModule?.getMode()==='desktop'?'':`<div class="brand"><span class="mark">n</span>Nola <span class="meta">原型</span></div>`}${window.architectureModule?.getMode()==='desktop'?`<div class="rail-list">${window.sidebarNavigation.sidebar()}</div>`:`<nav class="rail-nav"><button class="nav-item ${['conversations','chat'].includes(page)?'active':''}" data-action="nav:conversations">${svg('chat')}对话</button><button class="nav-item ${!['conversations','chat'].includes(page)?'active':''}" data-action="nav:workspace">${svg('grid')}工作区</button><button class="nav-item" data-action="nav:manage">${svg('folder')}资源与能力</button></nav>`}<div class="rail-footer"><button class="sidebar-settings" data-action="nav:settings">${svg('settings')}<span>设置</span></button></div></aside>`}
function mobileBrand(){return `<div class="mobile-brand"><div class="brand"><span class="mark">n</span>Nola<small>原型</small></div>${iconButton(theme==='light'?'moon':'sun','切换外观','theme')}</div>`}
function bottomNav(){if(window.architectureModule?.getMode()==='mobile')return window.mobileIM.bottomNav();const selected=page==='workspace'?'workspace':page==='conversations'?'conversations':['settings','models','capabilities'].includes(page)?'settings':'information';return `<nav class="bottom-nav" aria-label="主导航">${[['workspace','sun','今日'],['conversations','chat','对话'],['information','folder','信息'],['settings','settings','设置']].map(([id,ic,label])=>`<button class="${selected===id?'active':''}" ${selected===id?'aria-current="page"':''} data-action="nav:${id}">${svg(ic)}<span>${label}</span></button>`).join('')}</nav>`}
function informationView(){return `<section class="page mobile-information">${mobileBrand()}${pageHead('信息','把值得留下的，整理在一起。')}<div class="objects">${[['knowledge','file','会话知识点','整理要点，保留来源对话'],['data','folder','资料与数据源','文档、连接与访问策略'],['memory','person','长期记忆','分类、依据与置信度'],['plans','calendar','计划','安排、状态与运行历史'],['activity','clock','活动与结果','需要回应的事项与执行记录']].map(([id,ic,t,sub])=>`<button class="object-row" data-action="nav:${id}"><div class="object-icon">${svg(ic)}</div><div class="object-copy"><h3>${t}</h3><p>${sub}</p></div>${svg('chevron')}</button>`).join('')}</div><p class="demo-banner">信息保持各自的来源与权限。知识点、Wiki、回忆和长期记忆不是同一份内容。</p></section>`}

function isChatSurface(){return page==='chat'||(page==='workspace'&&window.architectureModule?.getMode()==='desktop')}
function render(){window.architectureModule?.capture();const oldPanel=document.querySelector('.inspector-content');const panelScroll=oldPanel?.scrollTop,panelKey=oldPanel?.dataset.panelKey;const oldTranscript=document.querySelector('#transcript');const priorScroll=oldTranscript?.scrollTop;document.body.classList.toggle('chat-open',page==='chat');window.mobileIM?.capture();app.innerHTML=`<div class="shell">${window.architectureModule?.topbar()||''}${rail()}<main>${window.mobileIM?.view(page)||(window.architectureModule?.getMode()==='mobile'&&page==='information'?informationView():null)||window.architectureModule?.view(page)||window.workspaceModule?.view(page)||window.manageModule?.view(page)||window.enhancedModule?.view(page)||(page==='chat'?chatView():page==='conversations'?listView():page==='workspace'?workspaceView():page==='models'?modelsView():page==='data'?dataView():page==='plans'?plansView():settingsView())}</main>${window.architectureModule?.settingsOverlay?.()||''}${page!=='chat'?bottomNav():''}</div>`;bind();window.mobileIM?.afterRender();window.workspaceModule?.afterRender();window.manageModule?.bind();window.assistantModule?.afterRender?.();window.architectureModule?.afterRender?.();window.sidebarNavigation?.bind();const newPanel=document.querySelector('.inspector-content');if(newPanel&&panelKey===newPanel.dataset.panelKey)newPanel.scrollTop=panelScroll||0;if(!window.mobileIM?.active()&&window.architectureModule?.getMode()!=='desktop'&&priorScroll!==undefined&&isChatSurface()&&document.querySelector('#transcript'))document.querySelector('#transcript').scrollTop=priorScroll;}
function listView(){let found=conversations.filter(c=>(c.title+' '+c.preview).toLowerCase().includes(query.toLowerCase()));return `<section class="page">${mobileBrand()}<header class="page-head"><div><div class="eyebrow">YOUR CONVERSATIONS</div><h1>对话</h1></div><button class="text-action" data-action="new">${svg('plus')}新对话</button></header><label class="search">${svg('search')}<input id="search" aria-label="搜索对话" placeholder="找回一段对话" value="${esc(query)}" autocomplete="off"><kbd>⌘ K</kbd></label><div id="conversation-list">${renderRows(found)}</div><div class="list-intro"><span>从上次的想法，继续往前。</span><span>${conversations.length} 段对话</span></div></section>`}
function renderRows(found){if(!found.length)return `<div class="empty-state">${svg('search')}<h2>没有找到这段对话</h2><p>试试另一个关键词，或开始一段新的对话。</p><button class="text-action" data-action="clear-search">清除搜索</button></div>`;let group='';return found.map(c=>{let label='';if(c.group!==group&&!query){group=c.group;label=`<div class="group-label"><span>${group}</span><span></span></div>`}return `${label}<button class="conversation" data-action="chat:${c.id}"><span class="row-top"><span class="row-title">${esc(c.title)}</span><span class="row-time">${esc(c.time)}</span></span><div class="row-sub">${esc(c.preview)}</div>${c.pending?`<div class="context pending">${svg('clock')}等你确认保存草案${c.experts.length?' · '+esc(c.experts.join(' · ')):''}</div>`:c.experts.length?`<div class="context">${c.experts.map(e=>`<span class="tiny-mark">${e==='研究'?'研':e==='写作'?'写':'理'}</span>`).join('')}<span>${c.experts.join(' · ')}</span></div>`:''}</button>`}).join('')}
function conversationControls(c){const modelLabel=(c.connectedHost?c.connectedHost+' · ':'')+(c.externalAgent?c.externalAgent+' · ':'')+(c.model||defaultModel);const folderLabel=c.workspace&&c.workspace!=='临时工作区'?c.workspace:'工作区';return {modelLabel,folderLabel}}
function modelSetupPrompt(){return `<section class="model-setup-prompt" aria-label="配置聊天模型"><div class="model-setup-copy"><span class="mark" style="width:32px;height:32px;font-size:17px">n</span><div><h2>选择一种方式，开始使用 Nola</h2><p>输入草稿会自动保留，随时可以切换。</p></div></div><div class="onboarding-paths"><button type="button" class="onboarding-path-card" data-action="open-local-models"><strong>本地离线模型</strong><span>自动匹配这台设备，私密运行</span></button><button type="button" class="onboarding-path-card" data-action="model-source:service"><strong>连接 API 密钥</strong><span>OpenAI、Anthropic、DeepSeek 等</span></button><button type="button" class="onboarding-path-card" data-action="model-source:chatgpt"><strong>ChatGPT 授权</strong><span>通过官方登录，无需手填密钥</span></button></div></section>`}
function desktopReasoning(c) {
    const options = models.find(model => model.name === (c.model || defaultModel))?.reasoningEfforts || [];
    const selected = options.includes(c.desktopEffort) ? c.desktopEffort : 'automatic';
    return {options, selected};
}
const effortLabels = {automatic:'自动', none:'无', minimal:'极低', low:'低', medium:'中', high:'高', xhigh:'极高'};
function chatView(){let c=current();if(!c)return '';const reasoning=desktopReasoning(c),effort=effortLabels[reasoning.selected]||reasoning.selected,perm=c.permissionMode||'谨慎',ctrl=conversationControls(c);return `<section class="chat ${!models.length&&!c.messages.length?'needs-model':''}"><header class="chat-header">${iconButton('back','返回对话列表','nav:conversations','back')}<div class="chat-heading"><h1>${esc(c.title)}</h1><p>Nola · 日常对话</p></div>${iconButton('file','知识点、Wiki 与回忆','ws-context:'+c.id)}${iconButton('person','选择专家','experts')}${iconButton('more','会话操作','chat-menu')}</header><div class="transcript" id="transcript"><div class="messages">${c.messages.length?c.messages.map((m,i)=>messageHTML(m,i,c)).join(''):!models.length?`<div class="empty-chat model-setup-empty">${modelSetupPrompt()}</div>`:`<div class="empty-chat"><div class="mark">n</div><h2>从一个念头开始。</h2><p>一个问题，一件想做的事，<br>或者，只是聊聊。</p><div class="suggestions"><button data-action="suggest:把一个想法讲清楚">把一个想法讲清楚</button><button data-action="suggest:一起规划周末">一起规划周末</button></div></div>`}${stream?.id===c.id&&!Number.isInteger(stream.retryIndex)?`<div class="message"><div class="signature"><span class="sig-mark">n</span>Nola<small>演示生成中</small></div><span class="flowing-status" role="status">正在处理中<span class="flow-highlight" aria-hidden="true">正在处理中</span></span></div>`:''}</div></div><footer class="composer-wrap"><div class="composer-inner">${!models.length&&c.messages.length?modelSetupPrompt():''}${selectedExperts.length&&!window.expertRolesModule?`<div class="expert-chips">${selectedExperts.map(e=>`<button class="expert-chip" data-action="experts">${esc(e)} ${svg('down')}</button>`).join('')}</div>`:''}<div class="composer-above-strip" role="group" aria-label="工作区与专家"><button type="button" class="composer-subtle-pill" data-action="dk-workspace" title="选择工作区">${svg('folder')}<span>${esc(ctrl.folderLabel)}</span></button><button type="button" class="composer-subtle-pill ${selectedExperts.length?'has-experts':''}" data-action="experts" title="选择协作专家">${svg('person')}<span>@ 专家${selectedExperts.length?' · '+selectedExperts.length:''}</span></button></div><form id="composer-form" class="composer"><textarea id="compose" aria-label="消息" placeholder="继续聊聊…" rows="2">${esc(drafts[c.id]||'')}</textarea><div class="composer-tools"><div class="composer-tools-left">${iconButton('plus','添加资料','attach')}<button type="button" class="composer-pill" data-action="composer-plan" aria-label="计划模式" aria-pressed="${!!c.planMode}" ${stream?'disabled':''}>${c.planMode?'Plan':'Build'}</button></div><div class="composer-tools-right">${models.length?`<button type="button" class="composer-pill model-picker" data-action="choose-model" title="切换模型与执行位置">${svg('models')}<span>${esc(ctrl.modelLabel)}</span>${svg('down')}</button>`:''}${reasoning.options.length?`<button type="button" class="composer-pill" data-action="composer-effort" aria-label="推理强度：${esc(effort)}" title="推理强度"><span>${esc(effort)}</span>${svg('down')}</button>`:''}<button type="button" class="composer-pill ${perm==='全部允许'?'is-permissive':''}" data-action="composer-permission" aria-label="权限模式：${esc(perm)}" title="权限模式"><span>${esc(perm)}</span>${svg('down')}</button><button type="button" class="icon-btn" aria-label="开始听写" title="开始听写" data-action="composer-dictation"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="12" rx="3" fill="none" stroke="currentColor"/><path d="M5 11a7 7 0 0 0 14 0M12 18v4"/></svg></button>${stream?.id===c.id?`<button type="button" class="send" aria-label="停止当前演示生成" data-action="stop">${svg('stop')}</button>`:`<button type="submit" class="send" aria-label="发送消息" ${!models.length?'disabled':''}>${svg('arrow')}</button>`}</div></div></form><p class="composer-note">交互原型 · 内容与操作均为本地演示</p></div></footer></section>`}
function inlineExpertHTML(message,parentID) {
    let cursor=0,html='';
    for(const m of message.sendContext?.mentions||[]){
        if(m.start<cursor||message.text.slice(m.start,m.start+m.text.length)!==m.text)return esc(message.text);
        const ref=message.sendContext.mainExpertSelection?.selected_experts.find(r=>r.agent_id===m.id);
        const profile=parentID&&ref?.context_conversation_id
            ? [parentID,ref.context_conversation_id,m.id].map(encodeURIComponent).join(':') : null;
        const name=profile
            ? `<button type="button" class="er-inline-name" data-action="eh:profile:${esc(profile)}" aria-label="查看专家资料，${esc(m.text)}">${esc(m.text)}</button>`
            : `<strong class="er-inline-name">${esc(m.text)}</strong>`;
        html+=esc(message.text.slice(cursor,m.start))+name;
        cursor=m.start+m.text.length;
    }
    return html+esc(message.text.slice(cursor));
}
function messageHTML(m,i,c){if(m.role==='user')return `<article class="message user"><div class="user-stack"><div class="user-body">${inlineExpertHTML(m,c.id)}</div>${messageActions(m,i,c)}</div></article>`;return `<article class="message"><div class="signature"><span class="sig-mark">n</span>Nola${stream?.id===c.id&&stream.retryIndex===i?'<small>演示生成中</small>':''}</div>${m.error?`<div class="inline-block"><h3>这次回复没有完成</h3><p>演示连接中断。已有内容已保留。</p></div>`:`<div class="prose">${m.text.split('\n\n').map(p=>`<p>${esc(p)}</p>`).join('')}</div>`}${window.expertProcessHTML?.(m,c.id)||''}${window.replyPresentation?.message(m,c.id+':'+i)||''}${m.permission?permissionHTML(m.permission,i,c):''}${m.stopped?'<div class="context">当前演示生成已停止</div>':''}${messageActions(m,i,c)}</article>`}
function permissionHTML(status,i,c){if(status==='pending')return `<div class="inline-block permission-card"><div class="permission-head"><h3>允许保存设计草案？</h3><span class="local-fit-badge">这台 Mac</span></div><p>将「Nola 设计语言草案.md」写入个人工作区，不会对外发送。</p><div class="actions"><button class="primary" data-action="approve:${i}:${c.id}">允许一次</button><button class="text-action" data-action="deny:${i}:${c.id}">暂不保存</button></div><details class="local-tech-details"><summary>查看参数与补充说明</summary><p class="meta" style="margin-top:6px">目标文件：Nola 设计语言草案.md · 仅本次操作有效（演示）</p></details></div>`;if(status==='approved')return `<div class="inline-block"><div class="file-result">${svg('file')}<div><span>Nola 设计语言草案</span><small>已保存至演示工作区</small></div></div><button class="text-action" data-action="nav:data">查看资料 ${svg('chevron')}</button></div>`;return `<div class="inline-block"><h3>这次没有保存</h3><p>草案仍留在对话里，未执行保存操作。</p><button class="text-action" data-action="reapprove:${i}:${c.id}">重新提出保存请求</button></div>`}
function pageHead(title,sub,action='',label=''){return `<header class="page-head"><div><h1>${title}</h1>${sub?`<p>${sub}</p>`:''}</div>${action?`<button class="text-action" data-action="${action}">${svg('plus')}${label}</button>`:''}</header>`}
function crumbs(title){if(window.architectureModule?.getMode()==='mobile'){if(page==='settings'&&!settingsSection)return mobileBrand();const target=['models','capabilities','settings'].includes(page)?'settings':'information';return `<div class="subnav"><button data-action="nav:${target}">${target==='settings'?'设置':'信息'}</button>${svg('chevron')}<span>${title}</span></div>`}return ''}
function workspaceView(){return `<section class="page wide">${mobileBrand()}${pageHead('工作区','让需要的能力，各就其位。')}<div class="workspace-hero"><div class="eyebrow">PERSONAL SPACE</div><h2>你的空间</h2><p>资料、模型和计划，在这里安静地协作。</p></div><div class="workspace-grid">${[['data','file','资料','留下有用的内容，随时回到对话','3 份资料'],['models','models','模型','为不同的想法，选择合适的能力','3 个模型'],['plans','calendar','计划','把重要的小事，交给合适的时刻','1 个计划已开启'],['settings','settings','设置','让 Nola 按你的方式工作','外观与偏好']].map(([p,ic,t,d,m])=>`<button class="workspace-link" data-action="nav:${p}">${svg(ic)}<div><h3>${t}</h3><p>${d}</p><p class="meta">${m}</p></div>${svg('chevron','chevron')}</button>`).join('')}</div><div class="section-heading"><h2>最近留下的</h2><button class="text-action" data-action="nav:data">全部资料 ${svg('chevron')}</button></div><button class="object-row" data-action="document:0"><div class="object-icon">${svg('file')}</div><div class="object-copy"><h3>Nola 设计语言草案</h3><p>来自「让 Nola 更像 Nola」</p></div><span class="object-meta">12 分钟前</span></button><div class="demo-banner">这是可交互的设计原型。所有连接、文件与计划都为演示，不会访问真实账户。</div></section>`}
let modelSetupDraft={endpoint:'',modelId:'',protocol:'chat_completions',name:''},modelSetupReturn=null,modelSetupSource='overview';
// Prototype-only account flow. No auth URL, account Store or network operation.
let accountPreviewPhase = 'intro';
function chatGPTSetupPrototype() {
    const phases=['intro','waiting','saved','models','enabled'];
    const stage=phases.indexOf(accountPreviewPhase);
    const steps=['浏览器登录','自动保存账户','选择模型'];
    const progress=stage>=3?2:stage>=2?1:0;
    let body='';
    if(stage===0) body=`<h2>连接你的 ChatGPT 账户</h2><p>Nola 使用独立官方授权；不复制 Codex 登录文件，不把订阅令牌当作 API 密钥。</p><button class="primary" data-action="account-preview-phase:waiting">预览授权步骤</button>`;
    if(stage===1) body=`<h2>在浏览器中确认，然后回到 Nola</h2><p>正式产品会自动打开官方授权页面，授权成功后自动保存账户。此原型不会打开网页或发起登录。</p><div class="action-wrap"><button class="primary" data-action="account-preview-phase:saved">演示：授权成功并自动保存</button><button data-action="account-preview-phase:cancelled">取消此演示</button></div>`;
    if(stage===2) body=`<span class="account-status">账户已保存 · 演示</span><h2>接下来，选择模型</h2><p>账户已保存不等于模型已启用。继续查看目录并选择要加入聊天的模型，无需再次登录。</p><button class="primary" data-action="account-preview-phase:models">选择模型</button>`;
    if(stage===3) body=`<h2>选择这个账户的模型</h2><p>以下是固定的虚构目录，不是你的账户或真实能力探测。</p><label class="account-model-choice"><input type="checkbox" id="account-demo-model" checked><span><strong>ChatGPT · 演示模型</strong><small>单模型 effort：low / medium / high</small></span></label><p class="account-boundary">Ultra 是多代理模式，不是单模型 effort，不进入请求。公开推理摘要可能为空。</p><button class="primary" data-action="account-preview-enable">启用所选演示模型</button>`;
    if(stage===4) body=`<span class="account-status">演示模型已加入 · 未实测</span><h2>现在可以在原型聊天中选择</h2><p>没有发送模型请求，也没有变更你的账户、密钥或日常默认模型。</p><button class="primary" data-action="choose-model">查看聊天模型选择</button>`;
    if(accountPreviewPhase==='cancelled') body=`<h2>授权演示已取消</h2><p>没有发起登录或保存凭据。真实产品取消待处理流程，不等于撤销你已在服务端授予的访问。</p><button data-action="account-preview-phase:intro">返回账户说明</button>`;
    return `<section class="account-setup" aria-label="ChatGPT 账户流程演示"><ol class="account-steps">${steps.map((text,i)=>`<li ${i===progress?'aria-current="step"':''}><span>${i+1}</span>${text}</li>`).join('')}</ol><div class="account-stage" aria-live="polite">${body}</div><p class="dialog-note">交互原型：所有状态均为本地演示，不联网、不登录、不收集凭据。</p>${stage>0?'<button class="text-action" data-action="account-preview-phase:intro">重新查看流程</button>':''}</section>`;
}
function modelSourceTabs(){return `<div class="tabs" role="tablist" aria-label="模型来源">${[['service','API 账户'],['chatgpt','ChatGPT 授权'],['import','配置文件导入'],['local','本地模型'],['host','宿主机']].map(([id,title])=>`<button role="tab" aria-selected="${modelSetupSource===id}" data-action="model-source:${id}">${title}</button>`).join('')}</div>`}

const isChinaLocale = (() => {
    try {
        const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || '';
        const lang = (navigator.language || '').toLowerCase();
        return new Date().getTimezoneOffset() === -480 && (lang.startsWith('zh') || /shanghai|chongqing|harbin|urumqi|beijing/i.test(tz));
    } catch { return true; }
})();
const localSetup = {
    engine: 'llama.cpp',
    source: isChinaLocale ? 'ModelScope' : 'Hugging Face',
    query: '',
    candidates: [],
    installedList: [
        {id: 'qwen3.5-2b', title: 'Qwen3.5 · 2B', repo: 'unsloth/Qwen3.5-2B-GGUF', engine: 'llama.cpp', size: '1.34 GB', active: false}
    ],
    downloading: null,
    searched: false,
    engineLocal: true,
    engineReady: {'llama.cpp': true, vLLM: false, MLX: true},
    sourceAutoDetected: null
};
function parseDirectLocalInput(raw) {
    const text = (raw || '').trim();
    if (!text) return null;
    const hf = text.match(/^https?:\/\/(?:www\.)?(?:huggingface\.co|hf-mirror\.com)\/([^/\s?#]+\/[^/\s?#]+)/i);
    if (hf) return {repo: hf[1], source: 'Hugging Face', direct: true};
    const ms = text.match(/^https?:\/\/(?:www\.)?modelscope\.cn\/models\/([^/\s?#]+\/[^/\s?#]+)/i);
    if (ms) return {repo: ms[1], source: 'ModelScope', direct: true};
    if (/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(text)) return {repo: text, source: localSetup.source, direct: true};
    return null;
}
function refreshLocalSetupPlan() {
    const parsed = parseDirectLocalInput(localSetup.query);
    localSetup.sourceAutoDetected = null;
    if (parsed) {
        if (parsed.source !== localSetup.source) {
            localSetup.source = parsed.source;
            localSetup.sourceAutoDetected = parsed.source;
        }
        const shortName = parsed.repo.split('/')[1] || parsed.repo;
        localSetup.candidates = [{
            title: shortName,
            summary: '自定义直链解析 · 自动匹配当前硬件最佳量化',
            fit: '流畅运行',
            fitTone: 'good',
            name: parsed.repo,
            variant: localSetup.engine === 'MLX' ? 'MLX 4-bit' : 'Q4_K_M · 自动匹配',
            size: '2.6 GB',
            memory: '4.1 GB',
            context: 32768
        }];
        localSetup.searched = true;
        return;
    }
    const examples = {
        'llama.cpp': [
            {title:'Qwen3.5 · 2B', summary:'轻量日常对话与工具调用，响应极快', fit:'流畅运行', fitTone:'good', name:'unsloth/Qwen3.5-2B-GGUF', variant:'Unsloth Dynamic · Q4_K_XL', size:'1.34 GB', memory:'3.4 GB', context:65536},
            {title:'DeepSeek-R1 · 7B', summary:'中文推理与长文整理均衡之选', fit:'适中运行', fitTone:'ok', name:'unsloth/DeepSeek-R1-Distill-Qwen-7B-GGUF', variant:'Q4_K_M', size:'4.7 GB', memory:'8.6 GB', context:32768, limit:'内存占用偏高，建议 32K 上下文以保持流畅。'}
        ],
        vLLM: [{title:'Qwen2.5 · 3B Instruct', summary:'适合高吞吐本地服务部署', fit:'适中运行', fitTone:'ok', name:'Qwen/Qwen2.5-3B-Instruct', variant:'safetensors BF16', size:'6.2 GB', memory:'9.4 GB', context:16384, limit:'按演示设备内存预算自动调整上下文。'}],
        MLX: [{title:'Qwen2.5 · 3B · MLX', summary:'Apple Silicon 原生加速，低功耗静音', fit:'流畅运行', fitTone:'good', name:'mlx-community/Qwen2.5-3B-Instruct-4bit', variant:'MLX 4-bit', size:'1.9 GB', memory:'4.2 GB', context:32768}]
    };
    const q = localSetup.query.toLowerCase();
    localSetup.candidates = examples[localSetup.engine].filter(sample => !q || (sample.title + ' ' + sample.name + ' ' + sample.summary).toLowerCase().includes(q));
    localSetup.searched = true;
}
refreshLocalSetupPlan();
function localEngineSetupPrototype() {
    const engine=localSetup.engine, ready=localSetup.engineReady[engine];
    if (ready) return '';
    const guide=engine==='vLLM'?'https://docs.vllm.ai/projects/vllm-metal/en/stable/installation/':'https://github.com/ggml-org/llama.cpp/blob/master/docs/install.md';
    const alternative=Object.keys(localSetup.engineReady).find(value=>value!==engine && localSetup.engineReady[value]);
    return `<section class="detail-section local-engine-banner" aria-label="运行状态"><h3>${esc(engine)} 尚未安装</h3>
        <p>${localSetup.engineLocal?'下载模型后将引导一键安装引擎，也可以先切换到已就绪引擎。':'请在宿主机本机安装引擎，再回到这里重新检测。模型可先下载。'}</p>
        <div class="action-wrap">
            ${localSetup.engineLocal?`<button class="secondary" data-action="local-engine-install">安装 ${esc(engine)}（演示）</button>`:''}
            ${alternative?`<button class="text-action" data-action="local-engine-switch:${alternative}">切换到 ${alternative}</button>`:''}
            <a href="${guide}" target="_blank" rel="noopener noreferrer">官方安装指南</a>
            <button class="text-action" data-action="local-engine-recheck">重新检测</button>
        </div></section>`;
}
function localModelSetupPrototype() {
    const installed = localSetup.installedList.length ? `<section class="detail-section local-installed-section"><h2>我的本地模型</h2><div class="local-card-list">${localSetup.installedList.map((item, idx) => `<div class="local-model-card ${item.active ? 'is-active' : ''}"><div class="local-model-main"><div class="local-model-head"><strong>${esc(item.title)}</strong><span class="local-fit-badge ${item.active ? 'is-good' : ''}">${item.active ? '运行中 · 默认' : '已就绪'}</span></div><p class="muted">${esc(item.size)} · ${esc(item.engine)}</p></div><div class="local-model-actions">${item.active ? `<button class="text-action" data-action="local-stop-installed:${idx}">停止</button>` : `<button class="primary" data-action="local-use-installed:${idx}">切换并使用</button>`}</div></div>`).join('')}</div></section>` : '';
    const downloading = localSetup.downloading ? `<section class="detail-section local-download-card" aria-live="polite"><div class="local-model-head"><strong>正在从 ${esc(localSetup.downloading.source)} 下载 ${esc(localSetup.downloading.title)}</strong><span class="local-fit-badge">${localSetup.downloading.error ? '已中断' : localSetup.downloading.percent + '%'}</span></div><div class="local-progress-track"><div class="local-progress-fill" style="width:${localSetup.downloading.percent}%"></div></div><p class="muted">${localSetup.downloading.error ? '网络连接中断，已下载部分已保留，可继续断点续传。' : `${localSetup.downloading.downloaded} / ${localSetup.downloading.size} · ${localSetup.downloading.speed} · 约剩 ${localSetup.downloading.eta}`}</p><div class="action-wrap">${localSetup.downloading.error ? `<button class="primary" data-action="local-download-retry">重试下载（演示）</button>` : `<button class="text-action" data-action="local-download-fail">模拟中断</button><button class="primary" data-action="local-download-finish">演示完成并启用</button>`}<button class="text-action" data-action="local-download-cancel">取消</button></div></section>` : '';
    const plans = localSetup.candidates.map((demo,index) => `<article class="local-model-card local-model-preview">
        <div class="local-model-main">
            <div class="local-model-head"><strong>${esc(demo.title)}</strong><span class="local-fit-badge is-${demo.fitTone||'good'}">${esc(demo.fit||'流畅运行')}</span></div>
            <p>${esc(demo.summary||'')}</p>
            <p class="muted">下载 ${esc(demo.size)} · 预计内存 ${esc(demo.memory)} · ${esc(localSetup.source)}</p>
            ${demo.limit?`<p class="muted">${esc(demo.limit)}</p>`:''}
            <details class="local-tech-details"><summary>技术详情</summary><p class="muted">仓库：${esc(demo.name)} · 量化：${esc(demo.variant)} · 推荐上下文：${demo.context.toLocaleString('zh-CN')} tokens</p></details>
        </div>
        <div class="local-model-actions"><button class="primary" data-action="local-confirm-plan:${index}">下载并使用</button></div>
    </article>`).join('');
    return `<section class="page">${crumbs('模型')}${pageHead('本地模型','按你的设备在线匹配，离线私密运行。')}${modelSourceTabs()}
        ${installed}
        ${downloading}
        <section class="detail-section">
            <div class="local-toolbar-meta">
                <span class="local-device-pill">Apple M5 · 16 GB 内存 · 可用 18 GB</span>
                <div class="local-pills">
                    <div class="segment" role="group" aria-label="下载来源">${['ModelScope','Hugging Face'].map(src=>`<button type="button" class="${localSetup.source===src?'selected':''}" data-action="local-source:${src}">${src==='ModelScope'?'ModelScope（中国推荐）':'Hugging Face'}</button>`).join('')}</div>
                    <div class="segment" role="group" aria-label="推理引擎">${['llama.cpp','MLX','vLLM'].map(eng=>`<button type="button" class="${localSetup.engine===eng?'selected':''}" data-action="local-engine:${eng}">${eng}</button>`).join('')}</div>
                </div>
            </div>
            ${localSetup.sourceAutoDetected ? `<p class="muted" style="margin-top:8px">已根据链接自动切换到 ${esc(localSetup.sourceAutoDetected)}。</p>` : ''}
            <form class="local-search-form" id="local-model-plan">
                <input name="query" value="${esc(localSetup.query)}" placeholder="搜索模型，或直接粘贴 Hugging Face / ModelScope 链接或 owner/repo" autocomplete="off">
                <button class="primary" type="submit">${localSetup.query?'搜索 / 解析':'刷新推荐'}</button>
            </form>
        </section>
        ${localEngineSetupPrototype()}
        <section class="detail-section">
            <h2>${localSetup.query ? '匹配结果' : '为你推荐（在线动态匹配）'}</h2>
            <div class="local-card-list">${plans || (localSetup.searched && localSetup.query ? '<p class="muted">未找到匹配模型，试试输入完整仓库名（如 unsloth/Qwen3.5-2B-GGUF）或粘贴链接。</p>' : '')}</div>
        </section>
        <details class="prototype-state-controls"><summary>演示连接方式</summary><button class="text-action" data-action="local-engine-trust:local" aria-pressed="${localSetup.engineLocal}">本机</button><button class="text-action" data-action="local-engine-trust:remote" aria-pressed="${!localSetup.engineLocal}">远程宿主机</button></details></section>`;
}
document.addEventListener('submit', event => {
    if (event.target.id !== 'local-model-plan') return;
    event.preventDefault();
    const form = new FormData(event.target);
    localSetup.query = String(form.get('query') || '').trim();
    refreshLocalSetupPlan();
    render();
});
document.addEventListener('input', event => {
    const form = event.target.closest('#local-model-plan');
    if (!form) return;
    const current = new FormData(form);
    localSetup.query = String(current.get('query') || '').trim();
    const parsed = parseDirectLocalInput(localSetup.query);
    if (parsed && parsed.source !== localSetup.source) {
        localSetup.source = parsed.source;
        localSetup.sourceAutoDetected = parsed.source;
    }
    if (!localSetup.query) {
        refreshLocalSetupPlan();
        render();
        return;
    }
    localSetup.searched = false;
    form.querySelector('[type="submit"]').textContent = parsed ? '解析直链' : '搜索 / 解析';
});
const apiProviderPresets = [
    {id:'openai', label:'OpenAI', endpoint:'https://api.openai.com/v1', protocol:'responses', modelId:'gpt-4.1'},
    {id:'anthropic', label:'Anthropic', endpoint:'https://api.anthropic.com/v1', protocol:'anthropic', modelId:'claude-sonnet-4-5'},
    {id:'deepseek', label:'DeepSeek', endpoint:'https://api.deepseek.com/v1', protocol:'chat_completions', modelId:'deepseek-chat'},
    {id:'openrouter', label:'OpenRouter', endpoint:'https://openrouter.ai/api/v1', protocol:'chat_completions', modelId:'openai/gpt-4.1-mini'},
    {id:'ollama', label:'Ollama', endpoint:'http://127.0.0.1:11434/v1', protocol:'chat_completions', modelId:'qwen2.5:7b'},
    {id:'custom', label:'自定义', endpoint:'', protocol:'chat_completions', modelId:''}
];
function modelsView(){if(['overview','chatgpt','import'].includes(modelSetupSource)){const intro=modelSetupSource==='overview'?`<div class="objects">${[['local','models','本地离线模型','按设备动态匹配，UTC+8 默认 ModelScope'],['service','link','连接 API 服务','OpenAI、Anthropic、DeepSeek 或自定义地址'],['chatgpt','person','ChatGPT 授权','通过官方授权连接账户，与 API 密钥分开'],['import','file','从本机导入配置','从 Codex、OpenCode 等预览并导入']].map(([id,ic,title,desc])=>`<button class="object-row" data-action="model-source:${id}"><div class="object-icon">${svg(ic)}</div><div class="object-copy"><h3>${title}</h3><p>${desc}</p></div>${svg('chevron')}</button>`).join('')}</div>`:modelSetupSource==='chatgpt'?`${chatGPTSetupPrototype()}`:`<div class="detail-section"><h2>预览后导入 API 配置</h2><p>选择 Codex、OpenCode 等来源的 API 配置；先核对服务地址、模型和密钥状态，再确认导入。</p><p>ChatGPT 订阅登录不是 API 配置，请使用上方「ChatGPT 授权」。来源缺少密钥时会明确显示，不能把空连接标为可用。</p><button class="text-action" data-action="model-source:chatgpt">改用 ChatGPT 授权</button><p class="dialog-note">原型不读取本机文件，真实文件选择与预览在客户端执行。</p></div>`;return `<section class="page model-setup-page">${crumbs('模型')}${pageHead('模型','先选方式，再快速启用。')}${modelSourceTabs()}${intro}</section>`;}if(modelSetupSource==='local')return localModelSetupPrototype();if(modelSetupSource==='host')return `<section class="page">${crumbs('模型')}${pageHead('模型','')}${modelSourceTabs()}<div class="model-setup-form"><p>在「设置 → 连接」中配对要使用的 Nola 服务器。</p><a href="scenarios.html?scene=host-pair&amp;platform=mac">打开连接设置</a></div></section>`;return `<section class="page model-setup-page">${crumbs('模型')}${pageHead('模型','已配置模型置顶展示，新增 API 可从常用服务商一键填充。')}${modelSourceTabs()}${models.length?`<section class="detail-section" style="margin-top:16px"><h2>已配置模型 <span class="meta">${models.length}</span></h2><div class="objects">${models.map((m,i)=>`<div class="object-row object-row-with-switch"><button type="button" class="object-copy" style="text-align:left;padding:0" data-action="model:${i}"><h3>${esc(m.name)}</h3><p>${esc(m.provider)} · ${esc(m.endpoint||m.info)}</p></button>${m.name===defaultModel?'<span class="local-fit-badge is-good">当前默认</span>':`<button type="button" class="text-action" data-action="default-model:${i}">设为默认</button>`}</div>`).join('')}</div></section>`:''}<section class="detail-section"><h2>添加 API 模型</h2><div class="provider-presets" role="group" aria-label="常用服务商预设">${apiProviderPresets.map(p=>`<button type="button" class="composer-pill ${modelSetupDraft.endpoint===p.endpoint&&p.endpoint?'has-experts':''}" data-action="api-preset:${p.id}">${esc(p.label)}</button>`).join('')}</div><form id="model-setup-form" class="model-setup-form"><label>服务地址<input name="endpoint" type="url" value="${esc(modelSetupDraft.endpoint)}" placeholder="https://api.openai.com/v1" autocomplete="url" required></label><label>API 密钥 <span class="meta">本地服务可留空</span><input name="secret" type="password" placeholder="原型中请勿输入真实密钥" autocomplete="off"></label><label>默认模型 ID<input name="modelId" value="${esc(modelSetupDraft.modelId)}" placeholder="例如 gpt-4.1 或 deepseek-chat" autocapitalize="none" spellcheck="false" required></label><button type="button" class="text-action" data-action="model-discovery-preview">自动获取模型列表</button><details class="model-setup-advanced"><summary>高级设置（接口协议与显示名称）</summary><label>接口协议<select name="protocol"><option value="chat_completions" ${modelSetupDraft.protocol==='chat_completions'?'selected':''}>Chat Completions</option><option value="responses" ${modelSetupDraft.protocol==='responses'?'selected':''}>Responses</option><option value="anthropic" ${modelSetupDraft.protocol==='anthropic'?'selected':''}>Anthropic Messages</option></select></label><label>连接名称 <span class="meta">选填</span><input name="name" value="${esc(modelSetupDraft.name)}" placeholder="默认使用服务域名"></label></details><p id="model-setup-error" role="alert" hidden></p><button class="primary" type="submit">保存并使用</button><p class="dialog-note">交互原型：仅更新本页演示状态，不保存密钥、不联网。</p></form></section></section>`}
function bindModelSetup(root){const form=root.querySelector('#model-setup-form');if(!form)return;form.oninput=()=>{const f=new FormData(form);for(const k of ['endpoint','modelId','protocol','name'])modelSetupDraft[k]=String(f.get(k)||'')};form.onsubmit=e=>{e.preventDefault();const f=new FormData(form),endpoint=String(f.get('endpoint')).trim(),modelId=String(f.get('modelId')).trim();let url;try{url=new URL(endpoint);if(!['https:','http:'].includes(url.protocol)||url.username||url.password||url.search||url.hash||!modelId)throw Error()}catch{const error=form.querySelector('#model-setup-error');error.textContent='请填写有效的 HTTP(S) 服务地址和模型 ID，地址中不要包含密钥或查询参数。';error.hidden=false;return}const protocol=String(f.get('protocol')),name=String(f.get('name')).trim()||url.hostname;const model={name:modelId,provider:'API 连接',info:name,endpoint,modelId,protocol,state:'已启用 · 未测试'};const existing=models.findIndex(m=>m.endpoint===endpoint&&m.modelId===modelId&&m.protocol===protocol);if(existing<0)models.push(model);else models[existing]=model;defaultModel=model.name;form.querySelector('[name=secret]').value='';modelSetupDraft={endpoint:'',modelId:'',protocol:'chat_completions',name:''};if(modelSetupReturn){const id=modelSetupReturn;modelSetupReturn=null;const c=conversations.find(c=>c.id===id);if(c)c.model=model.name;navigate('chat',id)}else render();toast('演示配置已保存，并设为默认模型；未执行联网测试')}}

function dataView(){let found=documents.filter(d=>dataFilter==='全部'||d.type===dataFilter);return `<section class="page">${crumbs('资料')}${pageHead('资料','让值得保留的内容，有一个位置。','add-document','添加资料')}<div class="tabs" role="group" aria-label="资料类型">${['全部','文档','笔记','链接'].map(t=>`<button class="${dataFilter===t?'selected':''}" data-action="data-filter:${t}">${t}</button>`).join('')}</div><div class="objects">${found.length?found.map(d=>{let i=documents.indexOf(d);return `<button class="object-row" data-action="document:${i}"><div class="object-icon">${svg(d.type==='链接'?'link':d.type==='笔记'?'edit':'file')}</div><div class="object-copy"><h3>${esc(d.name)}</h3><p>${esc(d.info)}</p></div><span class="object-meta">${esc(d.size)}</span>${svg('chevron','chevron')}</button>`}).join(''):`<div class="empty-state">${svg('file')}<h2>还没有${dataFilter}</h2><p>添加一份资料，或从对话里保存。</p><button class="primary" data-action="add-document">添加资料</button></div>`}</div></section>`}
function plansView(){return `<section class="page">${crumbs('计划')}${pageHead('计划','在合适的时候，继续重要的事。','add-plan','新建计划')}<div class="objects">${plans.map((p,i)=>`<div class="object-row"><div class="object-icon">${svg('calendar')}</div><button class="object-copy" style="text-align:left;padding:0" data-action="plan:${i}"><h3>${esc(p.name)}</h3><p>${esc(p.time)}</p><p class="meta">${p.on?'下一次：'+esc(p.next):'已暂停'}</p></button><button class="toggle" role="switch" aria-label="${esc(p.name)}" aria-checked="${p.on}" data-action="toggle-plan:${i}"></button></div>`).join('')}</div><div class="demo-banner">计划开关仅改变本页演示状态，不会创建定时任务或发送通知。</div></section>`}
function settingsView(){if(settingsSection)return settingsDetail();return `<section class="page">${crumbs('设置')}${pageHead('设置','简单一点，更像你的习惯。')}<div class="objects">${[['appearance','sun','外观',theme==='light'?'浅色 · 纯白背景':'深色 · 纯黑背景'],['chat','chat','对话与输入','草稿、字体与回复显示'],['privacy','person','隐私与数据','仅本地演示，无真实账户'],['prototype','grid','关于原型','设计语言 v0.2 · 演示控制']].map(([id,ic,t,sub])=>`<button class="object-row" data-action="settings-section:${id}"><div class="object-icon">${svg(ic)}</div><div class="object-copy"><h3>${t}</h3><p>${sub}</p></div>${svg('chevron','chevron')}</button>`).join('')}</div></section>`}
function settingsDetail(){let name={appearance:'外观',chat:'对话与输入',privacy:'隐私与数据',prototype:'关于原型'}[settingsSection];return `<section class="page"><div class="subnav"><button data-action="settings-back">设置</button>${svg('chevron')}<span>${name}</span></div>${pageHead(name,'')}${settingsSection==='appearance'?`<div class="settings-row"><div><h3>主题</h3><p>黑与白，是内容的底色。</p></div><div class="segment"><button class="${theme==='light'?'selected':''}" data-action="set-theme:light">浅色</button><button class="${theme==='dark'?'selected':''}" data-action="set-theme:dark">深色</button></div></div><div class="settings-row"><div><h3>减少动态效果</h3><p>保留清楚反馈，减少位移与过渡。</p></div><button class="toggle" role="switch" aria-label="减少动态效果" aria-checked="${reduced}" data-action="reduce-motion"></button></div>`:settingsSection==='chat'?`<div class="settings-row"><div><h3>保留会话草稿</h3><p>在当前页面会话内，切换后继续输入。</p></div><span class="badge">已开启</span></div><div class="settings-row"><div><h3>发送方式</h3><p>Enter 发送，Shift + Enter 换行。中文输入法候选期间不发送。</p></div></div><div class="settings-row"><div><h3>字体大小</h3><p>跟随浏览器文字设置，支持放大阅读。</p></div><span class="meta">系统</span></div>`:settingsSection==='privacy'?`<div class="detail-section"><h2>你的演示，不离开浏览器</h2><p>此原型不调用模型、不连接资料库、不执行工具，也不收集输入。外观偏好保存在本机，演示会话仅在本页内存中。</p><p>请不要在演示表单中填写真实密钥或敏感资料。</p></div>`:`<div class="detail-section"><h2>Nola · 交互原型</h2><p>设计语言 v0.2。用同一种阅读节奏、身份表达和操作逻辑，连接手机与桌面。</p></div><div class="settings-row"><div><h3>长列表样例</h3><p>补充到 30 条，检查滚动与返回位置。</p></div><button class="text-action" data-action="long-list">加载</button></div><div class="settings-row"><div><h3>恢复初始演示</h3><p>清空本次页面中的模拟修改，不影响真实数据。</p></div><button class="text-action" data-action="reset">恢复</button></div>`}</section>`}
function toast(t){const e=document.getElementById('toast');e.textContent=t;e.classList.add('visible');clearTimeout(toast.timer);toast.timer=setTimeout(()=>e.classList.remove('visible'),2600)}
function openDialog(title,body){if(!dialog.open)modalReturn=document.activeElement;dialog.innerHTML=`<div class="sheet-title"><h2>${title}</h2>${iconButton('close','关闭','close')}</div>${body}`;dialog.showModal();bind(dialog)}
function restoreDialogFocus(){if(dialog.open)return;const active=document.activeElement;if(active&&active!==document.body&&active!==dialog&&!dialog.contains(active))return;if(modalReturn?.isConnected)modalReturn.focus()}
function closeDialog(){dialog.close();restoreDialogFocus()}
dialog.addEventListener('click',e=>{if(e.target===dialog){const r=dialog.getBoundingClientRect();if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)closeDialog()}});
dialog.addEventListener('close',restoreDialogFocus);
function expertDialog(){openDialog('选择一起思考的专家',`<p class="dialog-note">由 Nola 统一分派子任务，并整理结果回复你。</p>${[['研究','比较、分析，找到关键依据'],['写作','整理表达，让想法更清楚'],['推理','拆解问题，检验每一步']].map(([n,d])=>`<button class="choice-row" role="checkbox" aria-checked="${selectedExperts.includes(n)}" data-action="expert:${n}"><span class="tiny-mark">${n[0]}</span><div><h3>${n}</h3><p>${d}</p></div><span class="check">${selectedExperts.includes(n)?svg('check'):''}</span></button>`).join('')}<div class="dialog-actions"><button class="primary" data-action="experts-done">完成</button></div>`)}
function modelDialog(i){let m=models[i];openDialog(m.name,`<p class="muted">${esc(m.info)}</p><dl><div><dt>提供方</dt><dd>${esc(m.provider)}</dd></div><div><dt>状态</dt><dd>${esc(m.state)} · 仅为原型示例</dd></div><div><dt>当前用途</dt><dd>普通对话与工具协作</dd></div></dl><div class="dialog-actions"><button class="text-action" data-action="close">返回</button><button class="primary" data-action="default-model:${i}">${defaultModel===m.name?'已是默认模型':'设为默认模型'}</button></div>`)}
function formDialog(kind){let config={model:['添加模型','模型名称','例如：我的本地模型','提供方式',['本地模型','API 连接']],document:['添加资料','资料名称','例如：一段阅读摘记','资料类型',['文档','笔记','链接']],plan:['新建计划','计划名称','例如：每周整理阅读摘记','执行时间',['每周日 20:00','每天 09:00','每周五 18:30']]}[kind];openDialog(config[0],`<form id="edit-form" data-kind="${kind}"><label for="object-name">${config[1]}</label><input id="object-name" name="name" placeholder="${config[2]}" required maxlength="100" autocomplete="off"><label for="object-kind">${config[3]}</label><select id="object-kind" name="kind">${config[4].map(s=>`<option>${s}</option>`).join('')}</select>${kind==='document'?'<label for="object-content">内容摘要</label><textarea id="object-content" name="content" placeholder="写下一点值得保留的内容"></textarea>':''}<p class="dialog-note">仅添加本地演示项，不建立真实连接或计划。请勿输入密钥或敏感信息。</p><div class="dialog-actions"><button type="button" class="text-action" data-action="close">取消</button><button type="submit" class="primary">${kind==='plan'?'创建演示计划':'添加'}</button></div></form>`);dialog.querySelector('input').focus()}
function docDialog(i){let d=documents[i];openDialog(d.name,`<p class="muted">${esc(d.type)} · 个人工作区</p><div class="detail-section"><h3>内容预览</h3><p>${esc(d.content||'让内容先被看见，让操作在需要时靠近。使用一致的阅读节奏、稳定的身份和原位接续的交互，连接 Nola 的每一个页面。')}</p></div><dl><div><dt>来源</dt><dd>${esc(d.info)}</dd></div><div><dt>状态</dt><dd>演示资料 · 非真实文件</dd></div></dl><div class="dialog-actions"><button class="text-action" data-action="close">关闭</button><button class="primary" data-action="discuss-document:${i}">在对话中使用</button></div>`)}
function handle(action){if(window.expertHistoryModule?.handle(action))return;if(window.expertRolesModule?.handle(action))return;if(window.updatePreview?.handle(action))return;if(window.mobileIM?.handle(action))return;let [a,...parts]=action.split(':'),v=parts[0];saveDraft();
if(window.sidebarNavigation?.handle(action)||window.deliverablesModule?.handle(action)||window.deliveryModule?.handle(action)||window.architectureModule?.handle(action)||window.assistantModule?.handle(action)||window.workspaceModule?.handle(action)||window.manageModule?.handle(action)||window.enhancedModule?.handle(action))return;
if(a==='nav'){navigate(v);return}if(a==='chat'){navigate('chat',v);return}
if(a==='theme'){theme=theme==='light'?'dark':'light';applyTheme();render();return}
if(a==='set-theme'){theme=v;applyTheme();render();return}
if(a==='reduce-motion'){reduced=!reduced;applyTheme();render();return}
if(a==='new'){let id='new-'+Date.now();conversations.unshift({id,title:'新对话',preview:'从一个念头开始',time:'刚刚',group:'今天',experts:[],messages:[]});selectedExperts=[];navigate('chat',id);document.querySelector('#compose')?.focus();return}
if(a==='clear-search'){query='';render();(document.querySelector('#left-search')||document.querySelector('#search'))?.focus();return}
if(a==='close'){closeDialog();return}
if(a==='experts'){expertDialog();return}
if(a==='composer-plan'){if(!stream){current().planMode=!current().planMode;render()}return}
if(a==='composer-dictation'){openDialog('听写','<p class="dialog-note">在 Mac 客户端可用麦克风将语音转成草稿。</p>');return}
if(a==='composer-effort'){
    const {options,selected}=desktopReasoning(current());
    if(options.length)openDialog('推理强度',['automatic',...options].map(key=>`<button class="choice-row" data-action="composer-effort-set:${esc(key)}"><span>${esc(effortLabels[key]||key)}</span>${selected===key?svg('check'):''}</button>`).join(''));
    return
}
if(a==='composer-effort-set'){if(v==='automatic'||desktopReasoning(current()).options.includes(v))current().desktopEffort=v;closeDialog();render();return}
if(a==='conversation-access'){conversationAccessPreview.open(current().id,'desktop');return}
if(a==='composer-permission'){const cur=current().permissionMode||'谨慎';openDialog('权限模式',[['谨慎','写入和命令前先确认'],['全部允许','此对话自动允许工具操作，仍受工作区边界约束']].map(([k,desc])=>`<button class="choice-row" data-action="composer-permission-set:${k}"><div><h3>${k}</h3><p>${desc}</p></div>${cur===k?svg('check'):''}</button>`).join('')+'<p class="dialog-note">仅更新当前会话演示状态，不授予真实系统权限。</p>');return}
if(a==='composer-permission-set'){current().permissionMode=v;closeDialog();render();return}
if(a==='expert'){selectedExperts=selectedExperts.includes(v)?selectedExperts.filter(e=>e!==v):[...selectedExperts,v];dialog.close();expertDialog();return}
if(a==='experts-done'){current().experts=[...selectedExperts];closeDialog();render();return}
if(a==='model-discovery-preview'){openDialog('发现模型',`<p class="dialog-note">原型不发送请求。正式产品使用当前服务地址、密钥和协议查询模型目录；失败后仍可手填模型 ID。</p><div class="dialog-actions"><button class="text-action" data-action="close">关闭</button></div>`);return}
if(a==='prototype-chatgpt-auth'){modelSetupSource='chatgpt';closeDialog();navigate('models');return}
if(a==='account-preview-phase'){accountPreviewPhase=v;render();return}
if(a==='account-preview-enable'){if(!document.querySelector('#account-demo-model')?.checked){toast('请先选择一个演示模型');return}if(!models.some(m=>m.modelId==='prototype-account-model'))models.push({name:'ChatGPT · 演示模型',modelId:'prototype-account-model',provider:'ChatGPT 授权 · 演示',info:'low / medium / high · 未实测',state:'演示配置 · 未验证'});accountPreviewPhase='enabled';render();return}
if(a==='local-source'){localSetup.source=v;localSetup.sourceAutoDetected=null;refreshLocalSetupPlan();render();return}
if(a==='local-engine'){localSetup.engine=v;refreshLocalSetupPlan();render();return}
if(a==='local-engine-install' && localSetup.engineLocal && ['llama.cpp','vLLM'].includes(localSetup.engine)){localSetup.engineReady[localSetup.engine]=true;render();return}
if(a==='local-engine-trust'){localSetup.engineLocal=v==='local';render();return}
if(a==='local-engine-switch' && localSetup.engineReady[v]){localSetup.engine=v;refreshLocalSetupPlan();render();return}
if(a==='local-engine-recheck'){toast('演示引擎状态已刷新');return}
if(a==='local-confirm-plan'){const chosen=localSetup.candidates[Number(v)];if(!chosen)return;localSetup.downloading={title:chosen.title,repo:chosen.name,engine:localSetup.engine,source:localSetup.source,size:chosen.size,downloaded:'0.62 GB',percent:46,speed:'18.4 MB/s',eta:'38 秒',error:false};render();return}
if(a==='local-download-fail'&&localSetup.downloading){localSetup.downloading.error=true;render();return}
if(a==='local-download-retry'&&localSetup.downloading){localSetup.downloading.error=false;localSetup.downloading.percent=72;localSetup.downloading.downloaded='0.96 GB';localSetup.downloading.eta='16 秒';render();return}
if(a==='local-download-cancel'){localSetup.downloading=null;render();return}
if(a==='local-download-finish'&&localSetup.downloading){const dl=localSetup.downloading;localSetup.installedList.forEach(x=>x.active=false);localSetup.installedList.unshift({id:'dl-'+Date.now(),title:dl.title,repo:dl.repo,engine:dl.engine,size:dl.size,active:true});localSetup.downloading=null;render();toast('演示下载完成并已切换为默认本地模型');return}
if(a==='local-use-installed'){const idx=Number(v);localSetup.installedList.forEach((x,i)=>x.active=(i===idx));render();toast('已切换并启动演示本地模型');return}
if(a==='local-stop-installed'){const idx=Number(v);if(localSetup.installedList[idx])localSetup.installedList[idx].active=false;render();toast('已停止演示本地模型');return}
if(a==='open-local-models'){modelSetupSource='local';closeDialog();if(architectureModule?.getMode()==='desktop')architectureModule.openSettings('providers');else navigate('models');return}
if(a==='api-preset'){const p=apiProviderPresets.find(x=>x.id===v);if(p){modelSetupDraft={endpoint:p.endpoint,modelId:p.modelId,protocol:p.protocol,name:p.id==='custom'?'':p.label};render();}return}
if(a==='model-source'){modelSetupSource=v;if(architectureModule?.getMode()==='desktop')architectureModule.openSettings('providers');else render();return}
if(a==='conversation-search'){openDialog('搜索对话',`<label>搜索当前对话<input id="conversation-search" type="search" autocomplete="off"></label><p id="conversation-search-count" role="status" class="meta">输入关键词查找当前对话</p>`);return}
if(a==='configure-chat-model'){modelSetupSource='overview';modelSetupReturn=activeId;closeDialog();navigate('models');return}
if(a==='choose-model'){const c=current();openDialog('模型、外部代理与执行位置',`<h3 style="font-size:13px;color:var(--muted);margin-bottom:6px">服务商与本地模型</h3>${models.map((m,i)=>`<button class="choice-row" data-action="chat-model:${i}"><div><h3>${esc(m.name)}</h3><p>${esc(m.provider)} · ${esc(m.info)}</p></div>${m.name===(c.model||defaultModel)&&!c.externalAgent?svg('check'):''}</button>`).join('')}<h3 style="font-size:13px;color:var(--muted);margin:14px 0 6px">外部代理（CLI）</h3>${[['','Nola 内置','使用所选服务商或本地模型'],['Claude Code · 演示','Claude Code · 演示','通过已安装的外部编程 CLI 执行（演示）'],['Codex · 演示','Codex · 演示','使用外部 Codex CLI 执行（演示）']].map(([val,name,desc])=>`<button class="choice-row" data-action="chat-agent:${esc(val)}"><div><h3>${name}</h3><p>${desc}</p></div>${(c.externalAgent||'')===val?svg('check'):''}</button>`).join('')}<h3 style="font-size:13px;color:var(--muted);margin:14px 0 6px">执行位置</h3><button class="choice-row" data-action="chat-host:"><div><h3>这台 Mac</h3><p>本地直接执行（未配置远端服务器时不在输入栏展示）</p></div>${!c.connectedHost?svg('check'):''}</button><button class="choice-row" data-action="chat-host:演示服务器"><div><h3>演示服务器（已配对样例）</h3><p>将此会话转发到远端 Nola Host 执行（演示）</p></div>${c.connectedHost==='演示服务器'?svg('check'):''}</button><div class="action-wrap"><button class="text-action" data-action="chat-params">本会话模型参数…</button><button class="text-action" data-action="open-local-models">管理与下载本地模型…</button><button class="text-action" data-action="configure-chat-model">全部模型设置…</button></div><p class="dialog-note">合并展示模型、外部代理、已配对主机与会话参数；原型不产生真实调用。</p>`);return}
if(a==='chat-model'){current().model=models[Number(v)].name;current().externalAgent='';closeDialog();render();toast('仅此会话的模型已更新');return}
if(a==='chat-agent'){current().externalAgent=v||'';closeDialog();render();return}
if(a==='chat-host'){current().connectedHost=v||'';closeDialog();render();return}
if(a==='chat-params'){const c=current();openDialog('本会话模型参数',`<form id="chat-params-form"><label for="chat-params-prompt">会话系统提示词（可选）</label><textarea id="chat-params-prompt" name="instructions" rows="4" placeholder="仅作用于本会话的提示词与采样参数，保存在会话配置中">${esc(c.instructions||'')}</textarea><p class="dialog-note">采样温度、输出上限与提示词模板统一归属本会话模型参数。</p><div class="dialog-actions"><button type="button" class="text-action" data-action="choose-model">返回</button><button type="submit" class="primary">保存参数</button></div></form>`);dialog.querySelector('#chat-params-form').onsubmit=e=>{e.preventDefault();c.instructions=dialog.querySelector('#chat-params-prompt').value;closeDialog();render();toast('已保存本会话参数（演示）')};return}
if(a==='default-model'){defaultModel=models[Number(v)].name;closeDialog();render();toast('默认模型已更新（演示）');return}
if(a==='model'){enhancedModule.model(Number(v));return}
if(a==='add-model'){enhancedModule.modelForm();return}
if(a==='add-document'){formDialog('document');return}
if(a==='add-plan'){enhancedModule.planForm();return}
if(a==='document'){docDialog(Number(v));return}
if(a==='data-filter'){dataFilter=v;render();return}
if(a==='toggle-plan'){plans[Number(v)].on=!plans[Number(v)].on;render();return}
if(a==='plan'){enhancedModule.plan(Number(v));return}
if(a==='plan-switch'){plans[Number(v)].on=!plans[Number(v)].on;closeDialog();render();return}
if(a==='settings-section'){settingsSection=v;render();window.scrollTo(0,0);return}
if(a==='settings-back'){settingsSection='';render();return}
if(a==='suggest'){drafts[activeId]=parts.join(':');render();document.querySelector('#compose')?.focus();return}
if(a==='approve'||a==='deny'||a==='reapprove'){let cid=parts[1],c=conversations.find(c=>c.id===cid),m=c?.messages[Number(v)];if(!m)return;if(a==='reapprove')m.permission='pending';else if(m.permission==='pending')m.permission=a==='approve'?'approved':'denied';if(a==='approve'&&m.permission==='approved'&&!m.savedDocument){documents.unshift({name:'Nola 设计语言草案',type:'文档',info:'刚刚 · 来自「'+c.title+'」',content:m.text,size:'演示',sourceId:c.id});m.savedDocument=true}c.pending=c.messages.some(m=>m.permission==='pending');render();return}
if(a==='retry'){let c=current(),m=c.messages[Number(v)];if(!m?.error||stream)return;m.error=false;m.text='正在重新整理表达…';stream={id:c.id,retryIndex:Number(v),timer:setTimeout(()=>{m.text='可以把结论整理为三个维度：\n\n速度看等待时间，资源看实际占用，体验看任务能否稳定完成。先用同一组真实任务比较，再决定你愿意为哪一种优势作取舍。';stream=null;if(isChatSurface()&&activeId===c.id)render();},1200)};render();return}
if(a==='stop'){if(stream){clearTimeout(stream.timer);let c=conversations.find(c=>c.id===stream.id);if(Number.isInteger(stream.retryIndex)){c.messages[stream.retryIndex].error=true;c.messages[stream.retryIndex].text=''}else c.messages.push({role:'Nola',text:'已停止这次演示生成。你可以修改问题，或继续聊。',stopped:true});stream=null;render()}return}
if(a==='copy'){copyMessage(activeId,Number(v));return}
if(a==='message-copy'){copyMessage(v,Number(parts[1]));return}
if(a==='message-edit'){editMessage(v,Number(parts[1]));return}
if(a==='message-edit-cancel'){pendingMessageEdit=null;closeDialog();return}
if(a==='message-edit-submit'){submitMessageEdit();return}
if(a==='message-retry'){if(v===activeId)handle('retry:'+parts[1]);return}
if(a==='attach'){openDialog('带一份资料进来',documents.map((d,i)=>`<button class="choice-row" data-action="attach-document:${i}">${svg('file')}<div><h3>${esc(d.name)}</h3><p>${esc(d.type)} · 演示资料</p></div>${svg('plus')}</button>`).join(''));return}
if(a==='attach-document'){let d=documents[Number(v)];if(d.policy==='禁止访问'){toast('此演示资料禁止访问，请先调整策略');return}drafts[activeId]=(drafts[activeId]||'')+`\n参考「${d.name}」：`;closeDialog();render();document.querySelector('#compose')?.focus();toast('已引用演示资料');return}
if(a==='discuss-document'){let d=documents[Number(v)];if(d.policy==='禁止访问'){toast('此演示资料禁止访问，请先调整策略');return}closeDialog();handle('new');drafts[activeId]=`一起看看「${d.name}」`;render();return}
if(a==='chat-menu'){openDialog('这段对话',`<button class="choice-row" data-action="ws-context:${activeId}">${svg('file')}<div><h3>知识点、Wiki 与回忆</h3><p>整理内容与会话上下文</p></div></button>${window.deliveryModule?.snapshot?.().goal?`<button class="choice-row" data-action="gp-detail:verify">${svg('clock')}<div><h3>目标与执行</h3><p>进度、等待与来源记录</p></div></button>`:''}<button class="choice-row" data-action="rename">${svg('edit')}<div><h3>修改标题</h3></div></button><button class="choice-row" data-action="chat-details">${svg('person')}<div><h3>参与者与上下文</h3></div></button><p class="dialog-note">本页为交互原型，操作仅影响当前演示。</p>`);return}
if(a==='rename'){openDialog('修改对话标题',`<form id="rename-form"><label for="rename-title">标题</label><input id="rename-title" required maxlength="160" value="${esc(current().title)}"><div class="dialog-actions"><button type="button" class="text-action" data-action="close">取消</button><button class="primary" type="submit">保存</button></div></form>`);return}
if(a==='chat-details'){openDialog('参与者与上下文',`<p class="muted">${esc(current().title)}</p><dl><div><dt>参与者</dt><dd>你、Nola</dd></div><div><dt>消息</dt><dd>${current().messages.length} 条演示消息</dd></div><div><dt>来源</dt><dd>本地虚构示例，不读取真实会话</dd></div></dl>`);return}
if(a==='long-list'){if(conversations.length<30)for(let i=conversations.length;i<30;i++)conversations.push({id:'sample-'+i,title:['关于一段旅途的想法','一个还没想明白的问题','给明天留一点空白','读书时记下的细节'][i%4]+' · '+(i+1),preview:'这是用于长列表与返回位置测试的演示内容',time:'更早',group:'更早',experts:[],messages:[{role:'Nola',text:'这是一条长列表测试会话。返回后应恢复原来的列表位置。'}]});toast('已补充至 30 条演示会话');return}
if(a==='reset'){openDialog('恢复初始演示？',`<p class="muted">本次添加的演示会话、模型、资料和计划将清空。不会影响任何真实数据。</p><div class="dialog-actions"><button class="text-action" data-action="close">取消</button><button class="primary" data-action="confirm-reset">恢复演示</button></div>`);return}
if(a==='confirm-reset'){closeDialog();location.reload()}
}
function bind(root=app){bindModelSetup(root);const transcriptSearch=root.querySelector('#conversation-search');if(transcriptSearch)transcriptSearch.oninput=()=>{const q=transcriptSearch.value.trim().toLowerCase();let count=0;document.querySelectorAll('#transcript .message').forEach(el=>{const found=!!q&&el.textContent.toLowerCase().includes(q);el.classList.toggle('search-match',found);if(found)count++});root.querySelector('#conversation-search-count').textContent=q?`找到 ${count} 条消息`:'输入关键词查找当前对话'};root.querySelectorAll('[data-action]').forEach(el=>{if(el.tagName==='BUTTON'&&!el.getAttribute('type'))el.type='button';el.onclick=()=>handle(el.dataset.action)});let search=root.querySelector('#search');if(search)search.oninput=e=>{query=e.target.value;document.querySelector('#conversation-list').innerHTML=renderRows(conversations.filter(c=>(c.title+' '+c.preview).toLowerCase().includes(query.toLowerCase())));bind(document.querySelector('#conversation-list'))};let compose=root.querySelector('#compose');if(compose){compose.oninput=()=>{drafts[activeId]=compose.value;compose.style.height='auto';compose.style.height=Math.min(140,compose.scrollHeight)+'px'};compose.onkeydown=e=>{if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing){e.preventDefault();sendMessage()}}}let form=root.querySelector('#composer-form');if(form)form.onsubmit=e=>{e.preventDefault();sendMessage()};let ef=root.querySelector('#edit-form');if(ef)ef.onsubmit=e=>{e.preventDefault();let f=new FormData(ef),name=String(f.get('name')).trim(),kind=String(f.get('kind'));if(!name)return;let type=ef.dataset.kind;if(type==='model')models.push({name,provider:kind,info:'自定义演示模型',state:'未连接'});if(type==='document')documents.unshift({name,type:kind,info:'刚刚 · 手动添加',size:'演示',content:String(f.get('content')||'')});if(type==='plan')plans.push({name,time:kind,next:kind,on:true});closeDialog();render();toast('已添加本地演示项')};let rf=root.querySelector('#rename-form');if(rf)rf.onsubmit=e=>{e.preventDefault();let t=rf.querySelector('input').value.trim();if(!t)return;current().title=t;closeDialog();render()};window.expertRolesModule?.bind(root)}
function sendMessage(){if(window.expertRolesModule?.validateSend?.()===false)return;if(!models.length){handle('configure-chat-model');return}if(stream)return;let t=document.querySelector('#compose')?.value;if(!t?.trim())return;let c=current();c.messages.push({role:'user',text:t,sendContext:{experts:[...selectedExperts],model:c.model||defaultModel,reasoningEffort:desktopReasoning(c).selected,planMode:!!c.planMode,permissionMode:c.permissionMode||'谨慎',...window.expertRolesModule?.sendContext?.(c.id)}});if(c.title==='新对话')c.title=t.length>26?t.slice(0,26)+'…':t;c.preview=t;c.time='刚刚';drafts[c.id]='';let id=c.id,tasks=demoExpertTasks(c.messages.at(-1).sendContext),exp=tasks.map(task=>task.name),replyText=window.expertRolesModule?.demoMainReply?.(c.id);window.expertRolesModule?.afterSend?.(c.id);const sentInput=document.querySelector('#compose');if(sentInput)sentInput.value='';stream={id,roles:['Nola'],timer:setTimeout(()=>{let target=conversations.find(x=>x.id===id);target.messages.push({role:'Nola',text:exp.length?(replyText||'我已整理专家的核对结果，详细依据可在本会话的任务详情中查看。'):'我听到了。我们可以慢慢把这个想法展开。\n\n你更想先聊聊其中的感受，还是一起找一个具体的下一步？',...(exp.length?{expertTasks:tasks}:{})});target.preview='Nola · 我们可以从一个具体的下一步开始';stream=null;if(isChatSurface()&&activeId===id){let atBottom=document.querySelector('#transcript');let follow=atBottom&&atBottom.scrollHeight-atBottom.scrollTop-atBottom.clientHeight<120;render();if(follow)scrollBottom();else toast('有新的演示回复')}},new URLSearchParams(location.search).get('stream')==='hold'?3600000:2000)};render();scrollBottom()}
function scrollBottom(){requestAnimationFrame(()=>{let e=document.querySelector('#transcript');if(e)e.scrollTop=e.scrollHeight})}
window.addEventListener('popstate',e=>window.architectureModule.restore(e));
document.addEventListener('keydown',e=>{if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='k'){e.preventDefault();if(window.architectureModule?.getMode()==='desktop'){window.architectureModule.openSection('chat');document.querySelector('#left-search')?.focus()}else{navigate('conversations');document.querySelector('#search')?.focus()}}});
conversations.forEach(c=>c.messages.forEach(m=>{if(m.role==='user')m.sendContext={experts:[...c.experts],model:c.model||defaultModel}}));
// Fixtures attach identities explicitly, just as selecting a candidate does.
for(const conversation of conversations){
    const children=expertRolesModule.childContexts(conversation.id);
    for(const message of conversation.messages){
        for(const task of message.expertTasks||[]){
            task.contextID=children.find(child=>child.displayName===task.name)?.contextID;
        }
    }
}
const designExample=conversations.find(c=>c.id==='design').messages[0];
const researchExample=expertRolesModule.childContexts('design').find(c=>c.agentID==='expert-research');
designExample.text='请 @研究 看看手机对话列表，给出第一轮修改建议。';
designExample.sendContext.mentions=[{id:researchExample.agentID,start:2,text:'@研究'}];
designExample.sendContext.mainExpertSelection={version:1,selected_experts:[expertRolesModule.reference(researchExample.agentID,researchExample)]};
function demoExpertTasks(context){
    // This replay has one scripted delegation. Other mentions demonstrate a Main-only response.
    const assigned=(context?.mainExpertSelection?.selected_experts||[]).filter(ref=>ref.agent_id==='expert-code');
    return assigned.map(ref=>{
        const name=context.mentions.find(m=>m.id===ref.agent_id).text.slice(1);
        return {name,contextID:ref.context_conversation_id,status:'已完成',summary:'已完成子任务核对并将结果交回 Nola。'};
    });
}
window.architectureModule.start();
