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
        {title:'设计草案等待保存', source:'对话', detail:'等待授权', route:'permission', waiting:true},
        {title:'整理阅读摘记', source:'智能体', detail:'等待补充范围', route:'input', waiting:true},
        {title:'本地模型比较', source:'对话', detail:'已完成', route:'result'},
        {title:'模型请求失败', source:'计划', detail:'连接被拒绝', route:'failed'}
    ];
    function segments(items, selected, action) {
        return '<div class="ios-segments" role="group">'+Object.entries(items).map(([id,title]) =>
            `<button data-action="im:${action}:${id}" aria-pressed="${id===selected}">${esc(title)}</button>`).join('')+'</div>';
    }
    function activityRows() {
        const visible = rows.filter(r => (activitySource==='全部'||r.source===activitySource)
            && (!attention||r.waiting) && (r.title+r.source+r.detail).includes(activityQuery));
        return visible.length?visible.map(r=>`<button class="ios-activity-row" data-action="im:activity:${esc(r.route)}"><strong>${esc(r.title)}</strong><span><small>${esc(r.detail)}</small> <small>${esc(r.source)}</small></span></button>`).join('')
            : '<p class="im-footnote">没有匹配的活动</p>';
    }
    function activity({header,icon,row}) {
        return `<section class="im-screen im-grouped">${header('活动','',icon('bell','通知中心','notifications'))}
          <div class="im-group">${row('calendar','计划',plans[0]?.name||'暂无即将执行的计划','nav:plans')}</div>
          ${segments(Object.fromEntries(['全部','对话','智能体','计划'].map(t=>[t,t])),activitySource,'ios-activity')}
          <label class="ios-attention"><span>${rows.length} 条近期记录</span><span>等待你回应</span><input type="checkbox" role="switch" id="ios-attention" aria-label="等待你回应" ${attention?'checked':''}></label>
          <p class="ios-local-scope">本设备已保存的运行记录，包含已恢复的远端结果。</p><div class="ios-search-row"><label class="im-search">${svg('search')}<input type="search" id="ios-activity-search" placeholder="搜索标题、来源或结果状态" value="${esc(activityQuery)}"></label>${icon('retry','刷新活动','ios-refresh')}</div>
          <div id="ios-activity-rows" class="im-group">${activityRows()}</div></section>`;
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
        if (action==='ios-refresh') {render();toast('已刷新本地示例记录');}
        if (action==='ios-activity') {activitySource=value;render();}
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
