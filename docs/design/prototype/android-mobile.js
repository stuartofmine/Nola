// SPDX-License-Identifier: Apache-2.0
// Android destinations follow the compact Compose scaffold. All fixtures stay in the preview.
window.androidMobilePreview = (() => {
    const tabs = [['service', '服务地址'], ['local', '本地模型'], ['host', '宿主机连接']];
    let modelTab = 'service';
    let mirror = 'ModelScope';
    const catalog = [['Qwen3.5 4B','2.7 GB · Q4_K_M · 64K'],['Qwen3 0.6B','0.4 GB · Q4_0 · 64K']];
    let endpointDraft = {url:'', name:'', expanded:false};

    let activityFilter = '全部', activityQuery = '';
    const records = [
        {id:'permission', section:'attention', kind:'approval', title:'等待审批 · 写入 deploy.yaml', summary:'来自「发布脚本重构」· 刚刚', time:'刚刚', key:'permission'},
        {id:'bday', section:'personal', kind:'birthday', title:'林悦 · 联系人生日', summary:'今天 · 通讯录生日提醒', time:'今天', key:'result'},
        {id:'cal', section:'personal', kind:'calendar', title:'产品版本评审会', summary:'今天 14:00 - 15:00 · 会议室 A', time:'14:00', key:'result'},
        {id:'rem', section:'personal', kind:'reminder', title:'提交季度报销单', summary:'明天截止 · 注意事项', time:'明天', key:'result'},
        {id:'failed', section:'attention', kind:'automation', title:'每日竞品简报执行失败', summary:'网络请求超时 · 12 分钟前', time:'12 分钟前', key:'failed', failed:true},
        {id:'running', section:'running', kind:'agent', title:'代码审查子代理运行中', summary:'正在检查鉴权模块 (4/6) · 42 秒', time:'42 秒', key:'running', progress:67},
        {id:'result', section:'outcome', kind:'automation', title:'早间科技与 AI 简报', summary:'已整理 8 条核心动态：Rust 1.100.1 发布要点与安全修复汇总…', time:'08:30', key:'result'}
    ];
    function activityRows() {
        const q = activityQuery.trim().toLowerCase();
        const visible = records.filter(r => {
            const tabOk = activityFilter === '全部'
                || (activityFilter === '待处理' && r.section === 'attention')
                || (activityFilter === '后台与定时' && (r.section === 'running' || r.kind === 'automation' || r.kind === 'agent'));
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
                    return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${r.key}"><span class="im-act-title"><span class="act-dot ${dotCls}"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><div class="im-act-actions"><button class="im-act-btn is-primary" data-action="im:android:approve:${r.id}">批准</button><button class="im-act-btn" data-action="im:activity:${r.key}">查看详情</button></div></article>`;
                }
                if (r.failed) {
                    return `<article class="im-act-card"><div class="im-act-card-row"><button class="im-act-body" data-action="im:activity:${r.key}"><span class="im-act-title"><span class="act-dot is-danger"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><button class="im-act-btn is-compact" data-action="im:android:retry:${r.id}">重试</button></div></article>`;
                }
                if (r.section === 'running') {
                    return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${r.key}"><span class="im-act-title"><span class="act-dot is-info"></span>${esc(r.title)}</span><span class="im-act-summary">${esc(r.summary)}</span></button><div class="im-act-bar"><i style="width:${r.progress || 50}%"></i></div></article>`;
                }
                return `<article class="im-act-card"><button class="im-act-body" data-action="im:activity:${r.key}"><span class="im-act-title"><span class="act-dot is-success"></span>${esc(r.title)}<span class="im-act-time">${esc(r.time)}</span></span><span class="im-act-summary">${esc(r.summary)}</span></button></article>`;
            }).join('');
            return `<h2 class="im-act-head"><span class="act-dot ${dot}"></span>${label}</h2>${cards}`;
        }).join('');
    }

    const host = {host:{address:'',token:'',savedAddress:''}};
    const hostScene = {id:'host-pair'};
    function hostForm(status = '', checking = false) {
        const d = host.host;
        openDialog('宿主机连接', `<div class="android-host-form"><button data-action="im:android:paste">粘贴连接信息（示例）</button>
            <details><summary>连接前</summary><p>在 Mac 设置的「连接」开启共享并复制连接信息。</p></details>
            <label>宿主机地址<input data-host-field="address" type="url" value="${esc(d.address)}"></label>
            <label>访问令牌<input data-host-field="token" type="password" value="${esc(d.token)}" autocomplete="off"></label>
            <details data-host-pin ${/^https:/i.test(d.address) ? '' : 'hidden'}><summary>高级 TLS 设置</summary>
            <label>证书 SHA-256（可选）<input data-host-field="pin" value="${esc(d.pin || '')}"></label></details>
            <p id="field-error" role="alert"></p><p role="status">${esc(status)}</p>
            <button data-action="im:android:check" class="im-primary" ${checking ? 'disabled' : ''}>${checking ? '正在验证示例连接' : '验证并连接'}</button></div>`);
        for (const field of dialog.querySelectorAll('[data-host-field]')) {
            field.disabled = checking;
            field.oninput = () => hostConnectionPreview.edit(field.dataset.hostField, field.value, host);
        }
    }

    function view(route, {header, row, icon, state, parent, previewTools}) {
        const group = (label, contents) => `<h2 class="im-section-label">${label}</h2><div class="im-group">${contents}</div>`;
        const screen = (title, body, back = '') => `<section class="im-screen im-grouped">${header(title, back)}${body}</section>`;
        if (route === 'activity') {
            const pendingCnt = records.filter(r => r.section === 'attention').length;
            const tabs = [
                ['全部', '全部'],
                ['待处理', pendingCnt ? `待处理 ${pendingCnt}` : '待处理'],
                ['后台与定时', '后台与定时']
            ];
            return `<section class="im-screen im-grouped">${header('活动','', icon('retry','刷新活动','android:refresh') + icon('calendar','定时动作','nav:plans'))}
                <div class="im-act-tabs android-activity-filters" role="group" aria-label="活动筛选">${tabs.map(([id, label]) =>
                    `<button aria-pressed="${activityFilter === id}" data-action="im:android:activity:${id}">${label}</button>`).join('')}</div>
                <label class="im-search">${svg('search')}<input type="search" id="android-activity-search" placeholder="搜索待处理、后台任务或产出" value="${esc(activityQuery)}"></label>
                <div class="im-act-wrap" id="android-activity-rows">${activityRows()}</div></section>`;
        }
        if (route === 'information') {
            return screen('资料', '<div class="im-group">' + [
                row('file', '知识点', '', 'nav:knowledge'),
                row('person', '长期记忆', '', 'nav:memory'),
                row('folder', '数据源', '', 'nav:data')
            ].join('') + '</div>');
        }
        if (route === 'settings') {
            return screen('设置', group('偏好', row('settings', '通用', '', 'nav:im-general')) +
                group('连接与能力', row('models', '模型', '', 'nav:models') +
                    row('person', '专家', '', 'agents') + row('execution', '能力库', '', 'nav:capabilities')) +
                group('安全', row('overview', '隐私', '', 'nav:android-privacy')) +
                group('自动化', row('calendar', '定时动作', '', 'nav:plans')) + previewTools());
        }
        if (route === 'android-privacy') {
            return screen('隐私', group('数据管理', row('folder', '导出数据', '', 'android:export')) +
                group('重置', row('overview', '清除所有数据', '', 'android:clear')), 'settings');
        }
        if (route === 'plans' && parent('plans') === 'settings') {
            return screen('定时动作', group('已安排', plans.map(p => row('calendar', p.name, p.time, 'plan', p.on ? '已开启' : '已暂停')).join('')), 'settings');
        }
        if (route !== 'models') return null;
        const selectors = tabs.map(([key, label]) =>
            `<button type="button" role="tab" aria-selected="${modelTab === key}" class="${modelTab === key ? 'selected' : ''}" data-action="im:android:tab:${key}">${label}</button>`).join('');
        let body;
        if (modelTab === 'service') {
            const configured = models.map((m, i) => m.provider === '本地模型' ? '' : row('models', m.name, m.provider, 'model:' + i)).join('');
            body = (configured ? group('已配置端点', configured) : '') +
                `<details class="im-group android-endpoint"${configured && !endpointDraft.expanded ? '' : ' open'}><summary>添加 API 模型</summary><form>
                <label>服务地址<input type="url" name="url" required value="${esc(endpointDraft.url)}" placeholder="https://api.example.com/v1"></label>
                <label>模型 ID<input name="name" required value="${esc(endpointDraft.name)}" placeholder="服务提供的模型标识"></label>
                <p class="im-footnote">仅保存在原型内存中，请使用演示地址。</p><button type="submit" class="im-primary">保存并使用</button></form></details>`;
        } else if (modelTab === 'local') {
            const installed = models.map((m, i) => m.provider === '本地模型' ? row('models', m.name, m.provider, 'model:' + i) : '').join('');
            const mirrors = ['ModelScope','Hugging Face'].map(name => `<button type="button" aria-pressed="${mirror === name}" class="${mirror === name ? 'selected' : ''}" data-action="im:android:mirror:${name}">${name}</button>`).join('');
            body = (installed ? group('本地模型', installed) : '') + group('设备端模型',
                `<div class="segment android-model-tabs" aria-label="下载来源">${mirrors}</div>` +
                catalog.map(([name,detail],i) => row('models',name,detail,'android:download:'+i,'下载')).join(''));
        } else {
            body = group('宿主机连接', row('host', '宿主机连接', host.host.savedAddress || '桌面桥接', 'android:host'));
        }
        return screen('模型', `<div class="segment android-model-tabs" role="tablist" aria-label="模型来源">${selectors}</div><section role="tabpanel" aria-label="${tabs.find(([k]) => k === modelTab)[1]}">${body}</section>`, state.returnPage);
    }

    function handle(action, value) {
        if (action === 'nav' && value === 'models') modelTab = 'service';
        if (action === 'activity') {
            const record = records.find(item => item.key === value);
            if (!record) return false;
            const source = {permission:'design',running:'compare',result:'compare'}[value];
            openDialog(record.title, `<p class="dialog-note">${esc(record.summary)}</p>${source ? `<div class="dialog-actions"><button data-action="im:chat:${source}">打开来源对话</button></div>` : ''}<details class="act-tech-details"><summary>技术详情</summary><p class="dialog-note">类型：${esc(record.kind)} · 编号：act-${esc(record.id)}</p></details>`);
            return true;
        }
        if (action !== 'android') return false;
        if (value === 'host') hostForm();
        else if (value === 'paste') {
            hostConnectionPreview.prepare(hostScene,'0',{to:'draft',label:'粘贴连接信息'},host);
            hostForm();
        } else if (value === 'check') {
            if (hostConnectionPreview.prepare(hostScene,'manual',{to:'checking'},host)) {
                hostForm('正在验证示例连接', true);
                const form = dialog.querySelector('.android-host-form');
                hostConnectionPreview.schedule(hostScene,'checking',host,'ok',outcome => {
                    if (!dialog.open || !form?.isConnected) return;
                    if (outcome === '2') {
                        hostConnectionPreview.prepare(hostScene,'checking',{to:'2'},host);
                        closeDialog(); render(); toast('已验证示例连接');
                    } else hostForm(outcome === 'offline' ? '示例宿主机不可达' : '示例令牌被拒绝');
                });
            }
        } else if (value.startsWith('mirror:')) {
            const next = value.slice(7);
            if (['ModelScope','Hugging Face'].includes(next)) {mirror = next; render();}
        } else if (value.startsWith('download:')) {
            const item = catalog[Number(value.slice(9))];
            if (item) openDialog(item[0], `<p class="dialog-note">${mirror} · ${item[1]}</p><a class="im-setting-row" href="scenarios.html?scene=local-model&amp;platform=android">查看下载与取消演示</a>`);
        } else if (value.startsWith('activity:')) {
            activityFilter = value.slice(9); render();
        } else if (value.startsWith('approve:')) {
            const item = records.find(r => r.id === value.slice(8));
            if (item) { item.section = 'outcome'; item.title = '已批准写入 deploy.yaml'; item.summary = '已保存 deploy.yaml 到当前工作区，流程继续执行。'; item.time = '刚刚'; }
            render(); toast('已批准，操作继续执行');
        } else if (value.startsWith('retry:')) {
            const item = records.find(r => r.id === value.slice(6));
            if (item) { item.section = 'outcome'; item.failed = false; item.title = '每日竞品简报已生成'; item.summary = '重试成功：已整理 6 条竞品更新并保存摘要。'; item.time = '刚刚'; }
            render(); toast('重试完成，已生成最新产出');
        } else if (value === 'refresh') {
            render(); toast('已刷新活动');
        } else if (value === 'actions') {
            const options = [
                ...(current().messages.length ? [['重命名会话', 'rename'], ['分支对话', 'im:android:branch'],
                    ['工作区变更审阅', 'scenario:git-review']] : []), ['专家', 'im:participants'],
                ['管理专家', 'im:agents'], ['上下文与资料', 'im:android:context'],
                ['进度', 'scenario:goal-input'], ['资料', 'scenario:artifact-review'], ['设置', 'chat-params']
            ];
            openDialog(esc(current().title), '<div class="android-actions">' + options.map(([label, target]) =>
                target.startsWith('scenario:') ? `<a href="scenarios.html?scene=${target.slice(9)}&amp;platform=android">${label}</a>` :
                    `<button type="button" data-action="${target}">${label}</button>`).join('') + '</div>');
        } else if (value === 'branch') {
            const branch = structuredClone(current());
            branch.id = 'android-branch-' + crypto.randomUUID();
            branch.title += ' · 分支';
            conversations.unshift(branch);
            navigate('chat', branch.id);
        } else if (value === 'sources') {
            openDialog('可加入对话的资料', '<div class="android-actions"><a href="scenarios.html?scene=health&amp;platform=android">Health Connect</a></div>');
        } else if (value === 'context') {
            openDialog('上下文与资料', '<div class="android-actions"><a href="scenarios.html?scene=data-sources&amp;platform=android">资料来源</a><a href="scenarios.html?scene=health&amp;platform=android">Health Connect</a></div>');
        } else if (value.startsWith('tab:')) {
            const next = value.slice(4);
            if (tabs.some(([key]) => key === next)) {
                modelTab = next;
                render();
                document.querySelector('.android-model-tabs [aria-selected="true"]')?.focus({preventScroll:true});
            }
        } else if (value === 'export' || value === 'clear') {
            openDialog(value === 'export' ? '导出数据' : '清除所有数据？',
                '<p class="dialog-note">此预览使用合成资料，操作仅在 Android 应用中执行。</p>');
        }
        return true;
    }
    function bind(stage) {
        const search = stage.querySelector('#android-activity-search');
        if (search) search.oninput = () => {
            activityQuery = search.value;
            const list = stage.querySelector('#android-activity-rows');
            list.innerHTML = activityRows();
            window.bind(list);
        };
        const details = stage.querySelector('.android-endpoint');
        if (!details) return;
        const form = details.querySelector('form');
        details.ontoggle = () => { endpointDraft.expanded = details.open; };
        form.oninput = () => {
            endpointDraft.url = form.elements.url.value;
            endpointDraft.name = form.elements.name.value;
        };
        form.onsubmit = event => {
            event.preventDefault();
            const name = form.elements.name.value.trim();
            if (!name) return;
            models.push({name, provider:'API 连接', info:'本地预览', state:'演示连接'});
            defaultModel = name;
            endpointDraft = {url:'', name:'', expanded:false};
            render();
        };
    }
    return {view, handle, bind};
})();
