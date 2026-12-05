// SPDX-License-Identifier: Apache-2.0
// iPhone screens backed by in-memory prototype fixtures.
'use strict';
window.iosMobile = (() => {
    const groups = {service:'服务地址', local:'本地模型', host:'宿主机'};
    let tab = 'service', activitySource = '全部', activityQuery = '', attention = false;
    const localModels = [
        {name:'Qwen3.5 0.8B (4-bit)',size:'0.65 GB',description:'快速轻量，适合日常简短对话。'},
        {name:'Qwen3.5 4B (4-bit)',size:'3.06 GB',description:'推荐用于更高质量的写作、推理和工具调用。'}
    ];
    let mirror='ModelScope', download=null;
    const host = {host:{address:'', token:'', savedAddress:''}};
    const scene = {id:'host-pair'};
    let hostStatus = '', verifying = false;
    const rows = [
        {id:'permission', section:'attention', kind:'approval', title:'等待审批 · 写入 deploy.yaml', summary:'来自「发布脚本重构」· 刚刚', time:'刚刚', route:'permission'},
        {id:'bday', section:'personal', kind:'birthday', title:'林悦 · 联系人生日', summary:'今天 · 通讯录生日提醒', time:'今天', route:'result'},
        {id:'cal', section:'personal', kind:'calendar', title:'产品版本评审会', summary:'今天 14:00 - 15:00 · 会议室 A', time:'14:00', route:'result'},
        {id:'rem', section:'personal', kind:'reminder', title:'提交季度报销单', summary:'明天截止 · 注意事项', time:'明天', route:'result'},
        {id:'failed', section:'attention', kind:'automation', title:'每日竞品简报执行失败', summary:'网络请求超时 · 12 分钟前', time:'12 分钟前', route:'failed', failed:true},
        {id:'running', section:'running', kind:'agent', title:'代码审查子代理运行中', summary:'正在检查鉴权模块 (4/6) · 42 秒', time:'42 秒', route:'running', progress:67},
        {id:'result', section:'outcome', kind:'automation', title:'早间科技与 AI 简报', summary:'已整理 8 条核心动态：Rust 1.100.1 发布要点与安全修复汇总…', time:'08:30', route:'result'}
    ];
    function segments(items, selected, action) {
        return '<div class="ios-segments" role="group">'+Object.entries(items).map(([id,title]) =>
            `<button data-action="im:${action}:${id}" aria-pressed="${id===selected}">${esc(title)}</button>`).join('')+'</div>';
    }
    function activityRows() {
        const q = activityQuery.trim().toLowerCase();
        const visible = rows.filter(r => {
            const tabOk = activitySource==='全部'
                || (activitySource==='待处理' && r.section==='attention')
                || (activitySource==='后台与定时' && (r.section==='running' || r.kind==='automation' || r.kind==='agent'));
            return tabOk && (!q || (r.title + ' ' + r.summary).toLowerCase().includes(q));
        });
        if (!visible.length) return '<p class="im-footnote">一切就绪，暂无匹配的活动</p>';
        const sections = [
            ['attention', '待我处理', 'is-warn'],
            ['personal', '近期关注 · 日程与生日', 'is-danger'],
            ['running', '正在进行', 'is-info'],
            ['outcome', '今天 · 最近产出', 'is-success']
        ];
        return sections.map(([sec, label, dot]) => {
            const items = visible.filter(r => r.section === sec);
            if (!items.length) return '';
            const cards = items.map(r => {
                const dotCls = r.failed ? 'is-danger' : dot;
                if (r.section === 'attention' && r.kind === 'approval') {
                    return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${esc(r.route)}"><span class="im-act-title"><span class="act-dot ${dotCls}"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><div class="im-act-actions"><button class="im-act-btn is-primary" data-action="im:ios-approve:${esc(r.id)}">批准</button><button class="im-act-btn" data-action="im:activity:${esc(r.route)}">查看详情</button></div></article>`;
                }
                if (r.failed) {
                    return `<article class="im-act-card"><div class="im-act-card-row"><button class="im-act-body" data-action="im:activity:${esc(r.route)}"><span class="im-act-title"><span class="act-dot is-danger"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><button class="im-act-btn is-compact" data-action="im:ios-retry:${esc(r.id)}">重试</button></div></article>`;
                }
                if (r.section === 'running') {
                    return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${esc(r.route)}"><span class="im-act-title"><span class="act-dot is-info"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><div class="im-act-bar"><i style="width:${r.progress||50}%"></i></div></article>`;
                }
                return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${esc(r.route)}"><span class="im-act-title"><span class="act-dot is-success"></span>${esc(r.title)}<span class="im-act-time">${esc(r.time)}</span></span><span class="im-act-summary">${esc(r.summary)}</span></button></article>`;
            }).join('');
            return `<h2 class="im-act-head"><span class="act-dot ${dot}"></span>${label}</h2>${cards}`;
        }).join('');
    }
    function activity({header,icon}) {
        const pendingCnt = rows.filter(r => r.section === 'attention').length;
        const tabs = [
            ['全部', '全部'],
            ['待处理', pendingCnt ? `待处理 ${pendingCnt}` : '待处理'],
            ['后台与定时', '后台与定时']
        ];
        return `<section class="im-screen im-grouped">${header('活动','',icon('retry','刷新活动','ios-refresh')+icon('calendar','计划与定时','nav:plans'))}
          <div class="im-act-tabs" role="group" aria-label="活动筛选">${tabs.map(([id,label])=>`<button data-action="im:ios-activity:${id}" aria-pressed="${id===activitySource}">${esc(label)}</button>`).join('')}</div>
          <div class="ios-search-row"><label class="im-search">${svg('search')}<input type="search" id="ios-activity-search" placeholder="搜索待处理、后台任务或产出" value="${esc(activityQuery)}"></label></div>
          <div id="ios-activity-rows" class="im-act-wrap">${activityRows()}</div></section>`;
    }
    function library({header,row}) {
        return `<section class="im-screen im-grouped">${header('资料')}<div class="im-group">
          ${row('file','知识点','整理要点，保留来源对话','nav:knowledge')}${row('person','长期记忆','分类、依据与置信度','nav:memory')}${row('folder','资料','文档、连接与访问策略','nav:data')}
          </div><h2 class="im-section-label">最近对话</h2><div class="im-group">
          ${conversations.slice(0,3).map(c=>row('chat',c.title,'','chat:'+c.id,c.time)).join('')}</div></section>`;
    }
    function data({header,row,parent}) {
        return `<section class="im-screen im-grouped">${header('资料',parent('data'))}<h2 class="im-section-label">此设备上的数据</h2><div class="im-group">
        ${['通讯录','日历','提醒事项','健康'].map(t=>row('folder',t,'设备访问与使用范围','ios-source:'+t)).join('')}</div>
        <h2 class="im-section-label">可读取的数据源</h2><div class="im-group">${documents.map((d,i)=>row('file',d.name,d.type,'source:'+i)).join('')}${row('plus','添加数据源','','source-new')}</div></section>`;
    }
    function settings({header,row},preview) {
        const section=(name,content)=>`<h2 class="im-section-label">${name}</h2><div class="im-group">${content}</div>`;
        return `<section class="im-screen im-grouped">${header('设置')}${section('偏好',row('settings','通用','','nav:im-general'))}
          ${section('连接与能力',row('models','提供方','','nav:models')+row('person','管理专家','','agents')+row('execution','能力库','','nav:capabilities'))}
          ${section('安全',row('review','隐私与数据','','privacy'))}
          ${section('关于与诊断','<div class="ios-value"><span>应用版本</span><small>2.0.0 (4)</small></div>'+row('file','诊断日志','','ios-diagnostics'))}${preview}</section>`;
    }
    const workItems=[
        ['progress','process','进度'],['goal','goals','目标'],['folder','resources','资料'],
        ['overview','context','上下文'],['person','experts','专家'],['execution','execution','执行与权限']
    ];
    function details({header,row,button}) {
        const c=current();
        return `<section class="im-screen im-grouped">${header('当前工作','',button('关闭','back:chat','im-quiet'))}<div class="im-group"><button class="ios-work-summary" data-action="im:ios-rename" aria-label="重命名会话"><span><strong>${esc(c.title)}</strong><small>${esc(c.model||defaultModel||'未配置模型')}</small></span>${svg('edit')}</button></div>
        <div class="im-group">${workItems.map(([ic,id,title])=>row(ic,title,'','ios-work:'+id)).join('')}</div></section>`;
    }
    function service({row}) {
        const draft=modelSetupDraft;
        return `<div class="ios-form"><strong>服务商预设</strong><div class="ios-presets">${apiProviderPresets.map(p=>`<button data-action="im:ios-preset:${p.id}">${esc(p.label)}</button>`).join('')}</div>
          <form class="model-setup-form" id="model-setup-form"><label>API 地址<input name="endpoint" type="url" value="${esc(draft.endpoint)}" placeholder="https://api.example.com/v1" required></label>
          <label>API 密钥<input name="secret" type="password" placeholder="原型中请勿输入真实密钥" autocomplete="off"></label>
          <label>默认模型 ID<input name="modelId" value="${esc(draft.modelId)}" placeholder="服务提供的模型标识" required></label>
          <button type="button" data-action="model-discovery-preview">发现模型</button><details><summary>高级设置</summary>
          <label>接口协议<select name="protocol">${['chat_completions','responses','anthropic'].map(p=>`<option ${draft.protocol===p?'selected':''}>${p}</option>`).join('')}</select></label>
          <label>连接名称<input name="name" value="${esc(draft.name)}"></label></details><p id="model-setup-error" role="alert" hidden></p><button class="im-primary" type="submit">保存并使用</button></form>
          ${models.length?`<details><summary>已配置模型</summary>${models.map((m,i)=>row('models',m.name,m.provider,'model:'+i)).join('')}</details>`:''}</div>`;
    }
    function local({row}) {
        return `<div class="ios-form"><div class="ios-card"><strong>本地 AI 模型</strong><p>下载后可完全离线使用</p>
        <p role="status">${download?'下载演示 · '+esc(localModels[download.index].name):'未下载'}</p>
        ${download?`<progress value="${download.paused?32:46}" max="100"></progress><button data-action="im:ios-download-pause">${download.paused?'继续下载':'暂停下载'}</button><button data-action="im:ios-download-cancel">取消下载</button>`:''}
        <label>下载来源<select id="ios-model-mirror" ${download?'disabled':''}>${['ModelScope','Hugging Face'].map(m=>`<option ${m===mirror?'selected':''}>${m}</option>`).join('')}</select></label></div>
        <h2 class="im-section-label">可用模型</h2><div class="ios-card">${localModels.map((m,i)=>row('models',m.name,m.description+' · '+m.size,'ios-download:'+i,'下载')).join('')}</div>
        <h2 class="im-section-label">磁盘空间</h2><p>已下载模型 · 0 GB</p></div>`;
    }
    function hostForm() {
        const d=host.host;
        return `<div class="ios-form ios-host"><strong class="im-section-label">连接</strong><div class="ios-card"><div class="ios-value"><span>连接信息</span><button data-action="im:ios-host-paste">粘贴（示例）</button></div>
          <details><summary>连接前</summary><p>在 Mac 设置的「连接」中开启共享并复制连接信息。</p></details>
          <input aria-label="宿主机 URL" data-host-field="address" type="url" value="${esc(d.address)}" placeholder="宿主机 URL">
          <input aria-label="访问令牌" data-host-field="token" type="password" value="${esc(d.token)}" placeholder="访问令牌" autocomplete="off"></div><p class="ios-local-scope">演示连接仅使用示例令牌。</p>
          <p id="field-error" role="alert"></p><p role="status">${esc(hostStatus)}</p>
          <button class="im-primary" data-action="im:ios-host-check" ${verifying?'disabled':''}>${verifying?'正在验证':d.savedAddress?'重新验证':'连接'}</button>
          ${verifying?'<button data-action="im:ios-host-cancel">取消验证</button>':''}
          ${d.savedAddress?'<button data-action="im:ios-host-forget">忘记配对</button>':''}</div>`;
    }
    function modelsPage(helpers) {
        const {header,state}=helpers;
        return `<section class="im-screen im-grouped">${header('模型',state.returnPage)}${segments(groups,tab,'ios-model-tab')}${tab==='service'?service(helpers):tab==='local'?local(helpers):hostForm()}</section>`;
    }
    function handle(action,value,{sheet,button}) {
        if (action==='composer-model') {
            sheet('选择模型',models.map((m,i)=>`<button class="im-sheet-action" data-action="chat-model:${i}">${esc(m.name)}</button>`).join('')+button('配置模型','nav:models','im-sheet-action'));
            return true;
        }
        if (!action.startsWith('ios-')) return false;
        if (action==='ios-rename') window.handle('rename');
        if (action==='ios-work') {
            const c=current(), title=workItems.find(item=>item[1]===value)?.[2];
            const content={process:c.pending?'等待授权':'当前没有正在执行的任务',goals:'当前对话暂无目标',resources:'当前对话暂无附件或产物'};
            if(value==='experts') window.handle('er:picker');
            else if(value==='context'||value==='execution') sheet(title,button('访问权限','access','im-sheet-action'));
            else sheet(title,`<p>${esc(content[value]||'')}</p>`);
        }
        if (action==='ios-model-tab') {tab=value;render();}
        if (action==='ios-refresh') {render();toast('已刷新活动');}
        if (action==='ios-activity') {activitySource=value;render();}
        if (action==='ios-approve') {
            const item = rows.find(r=>r.id===value);
            if (item) { item.section='outcome'; item.title='已批准写入 deploy.yaml'; item.summary='已保存 deploy.yaml 到当前工作区，流程继续执行。'; item.time='刚刚'; }
            render(); toast('已批准，操作继续执行');
        }
        if (action==='ios-retry') {
            const item = rows.find(r=>r.id===value);
            if (item) { item.section='outcome'; item.failed=false; item.title='每日竞品简报已生成'; item.summary='重试成功：已整理 6 条竞品更新并保存摘要。'; item.time='刚刚'; }
            render(); toast('重试完成，已生成最新产出');
        }
        if (action==='ios-preset') {
            const p=apiProviderPresets.find(p=>p.id===value);
            if (p) {modelSetupDraft={...modelSetupDraft,endpoint:value==='anthropic'?'https://api.anthropic.com':value==='deepseek'?'https://api.deepseek.com/v1':p.endpoint,protocol:p.protocol,name:value==='custom'?'':p.label};render();}
        }
        if (action==='ios-host-paste') {hostConnectionPreview.prepare(scene,'0',{to:'draft',label:'粘贴连接信息'},host);hostStatus='';render();}
        if (action==='ios-host-check' && hostConnectionPreview.prepare(scene,'manual',{to:'checking'},host)) {
            verifying=true;hostStatus='正在验证示例宿主机';render();
            hostConnectionPreview.schedule(scene,'checking',host,'ok',outcome=>{
                verifying=false;
                if (outcome==='2') hostConnectionPreview.prepare(scene,'checking',{to:'2'},host);
                hostStatus=outcome==='2'?'已验证示例宿主机':outcome==='offline'?'示例宿主机不可达':'令牌已被拒绝';
                render();
            });
        }
        if (action==='ios-host-cancel') {hostConnectionPreview.cancel();verifying=false;hostStatus='已取消';render();}
        if (action==='ios-host-forget') sheet('忘记配对',button('确认忘记','ios-host-confirm')+button('取消','ios-close','im-quiet'));
        if (action==='ios-host-confirm') {hostConnectionPreview.prepare(scene,'2',{to:'0'},host);hostStatus='';closeDialog();render();}
        if (action==='ios-close') closeDialog();
        if (action==='ios-source') sheet(value,'<p>在系统设置中授权后，可在会话的访问权限页选择是否使用这项资料。</p>');
        if (action==='ios-download') sheet(localModels[value].name,`<p>${esc(mirror)} · ${esc(localModels[value].size)}</p>${button('开始下载演示','ios-download-start:'+value)}`);
        if (action==='ios-download-start') {download={index:Number(value),paused:false};closeDialog();render();}
        if (action==='ios-download-pause') {download.paused=!download.paused;render();}
        if (action==='ios-download-cancel') {download=null;render();}
        if (action==='ios-diagnostics') sheet('诊断日志','<p>当前示例没有诊断记录。</p>');
        return true;
    }
    function bind(stage) {
        const mirrorPicker=stage.querySelector('#ios-model-mirror');
        if(mirrorPicker) mirrorPicker.onchange=()=>{mirror=mirrorPicker.value;};
        const search=stage.querySelector('#ios-activity-search');
        if(search) search.oninput=()=>{activityQuery=search.value;const list=stage.querySelector('#ios-activity-rows');list.innerHTML=activityRows();window.bind(list);};
        const control=stage.querySelector('#ios-attention');
        if(control) control.onchange=()=>{attention=control.checked;render();};
        for(const input of stage.querySelectorAll('[data-host-field]')) input.oninput=()=>{
            hostConnectionPreview.edit(input.dataset.hostField,input.value,host);hostStatus='';
            stage.querySelector('[role="status"]').textContent='';
        };
        const form=stage.querySelector('#model-setup-form');
        if(form) {
            const prior=form.oninput;
            const update=()=>{form.querySelector('[type="submit"]').disabled=!form.elements.endpoint.value.trim()||!form.elements.modelId.value.trim();};
            form.oninput=e=>{prior?.call(form,e);update();};update();
        }
    }
    return {openModels:()=>{tab='service';},settings,library,activity,data,details,modelsPage,handle,bind};
})();
