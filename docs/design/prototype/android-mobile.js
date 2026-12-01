// SPDX-License-Identifier: Apache-2.0
// Android destinations follow the compact Compose scaffold. All fixtures stay in the preview.
window.androidMobilePreview = (() => {
    const tabs = [['service', '服务地址'], ['local', '本地模型'], ['host', '宿主机连接']];
    let modelTab = 'service';
    let mirror = 'ModelScope';
    const catalog = [['Qwen3.5 4B','2.7 GB · Q4_K_M · 64K'],['Qwen3 0.6B','0.4 GB · Q4_0 · 64K']];
    let endpointDraft = {url:'', name:'', expanded:false};

    let activityFilter = '全部', activityQuery = '', attentionOnly = false;
    const records = [
        ['设计草案等待保存','对话','等待授权','permission',true], ['整理阅读摘记','智能体','等待补充','input',true],
        ['本地模型比较','对话','已完成','result',false], ['模型请求失败','计划','失败','failed',false]
    ];
    function activityRows() {
        const visible = records.filter(([title, type, status, , waiting]) =>
            (activityFilter === '全部' || type === activityFilter) && (!attentionOnly || waiting) &&
            (title + type + status).includes(activityQuery));
        return visible.map(([title,type,status,key]) => `<button class="im-setting-row" data-action="im:activity:${key}"><span class="im-row-copy"><strong>${title}</strong><small>${status} · ${type}</small></span></button>`).join('') || '<p class="im-footnote">没有匹配的活动</p>';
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
            const filters = ['全部','对话','智能体','计划'].map(label =>
                `<button aria-pressed="${activityFilter === label}" data-action="im:android:activity:${label}">${label}</button>`).join('');
            return `<section class="im-screen im-grouped">${header('活动与结果','', icon('retry','刷新活动','android:refresh') + icon('calendar','定时动作','nav:plans'))}
                <label class="im-search">${svg('search')}<input type="search" id="android-activity-search" placeholder="搜索活动" value="${esc(activityQuery)}"></label>
                <div class="im-filters android-activity-filters">${filters}<button aria-pressed="${attentionOnly}" data-action="im:android:attention">待回应</button></div>
                <div class="im-group" id="android-activity-rows">${activityRows()}</div></section>`;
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
            const record = records.find(item => item[3] === value);
            if (!record) return false;
            const source = {permission:'design',input:'reading',result:'compare'}[value];
            openDialog(record[0], `<p class="dialog-note">${record[2]} · ${record[1]}</p>${source ? `<div class="dialog-actions"><button data-action="im:chat:${source}">打开来源对话</button></div>` : '<p class="dialog-note">找不到来源对话。</p>'}`);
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
        } else if (value === 'attention') {
            attentionOnly = !attentionOnly; render();
        } else if (value === 'refresh') {
            render(); toast('已刷新示例活动');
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
