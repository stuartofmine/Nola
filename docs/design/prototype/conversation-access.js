// SPDX-License-Identifier: Apache-2.0
// Synthetic conversation projections for the interactive prototype.
'use strict';
const conversationAccessPreview = (() => {
    const choices = new Map();
    const tools = [
        ['web', '联网搜索与浏览'], ['memory', '个人记忆'], ['files', '文件'],
        ['clipboard', '剪贴板'], ['location', '位置'], ['calendar', '查询与创建日程']
    ];

    const webSources = () => documents.filter(item => item.type === '数据源')
        .map(item => ['source:' + (item.location || item.name), item.name]);
    function choiceValues(owner) {
        if (!choices.has(owner)) choices.set(owner, new Map());
        return choices.get(owner);
    }
    function inspectorSources(owner) {
        const values = choiceValues(owner);
        return webSources().map(([key, title]) => `<label class="inspector-kv"><span>${esc(title)}</span><input type="checkbox" role="switch" data-inspector-source="${esc(key)}" ${values.get(key) ? 'checked' : ''}></label>`).join('');
    }
    function bindInspector(owner) {
        document.querySelectorAll('[data-inspector-source]').forEach(input => {
            input.onchange = () => choiceValues(owner).set(input.dataset.inspectorSource, input.checked);
        });
    }

    function open(owner, platform, expert = null) {
        const conversation = conversations.find(item => item.id === owner);
        if (!conversation) return;
        if (platform === 'android' && conversation.connectedHost && !expert) {
            openDialog('访问权限', '<div class="access-preview"><p>此会话在已连接的宿主机上运行。由宿主机管理可用工具和资料。</p><button data-action="chat-params">会话设置</button></div>');
            return;
        }
        const values = choiceValues(owner);
        const sources = webSources();
        if (platform === 'ios') sources.push(['contacts', '通讯录'], ['calendarData', '日历'], ['reminders', '提醒事项']);
        if (platform === 'ios') sources.push(['health', '健康记录']);

        function row([key, title], defaultValue) {
            const calendarBlocked = ['calendarData', 'reminders'].includes(key) && values.get('calendar') === false;
            const enabled = !calendarBlocked && (values.get(key) ?? defaultValue);
            const reason = calendarBlocked ? '<small>需开启「查询与创建日程」</small>' : '';
            return `<label class="access-choice"><span>${esc(title)}${reason}</span><input type="checkbox" role="switch" data-access-key="${esc(key)}" ${enabled ? 'checked' : ''} ${expert || calendarBlocked ? 'disabled' : ''}></label>`;
        }
        function sections() {
            return `<fieldset><legend>模型可调用的工具</legend>${tools.map(item => row(item, true)).join('')}</fieldset>
                <fieldset><legend>${platform === 'android' && !expert ? '<button type="button" class="access-source-link" data-action="im:android:sources">可加入对话的资料</button>' : '可加入对话的资料'}</legend>${sources.map(item => row(item, false)).join('')}</fieldset>`;
        }
        openDialog('访问权限', `<div class="access-preview"><p class="access-owner">${esc(expert ? expert.displayName + ' · 继承自主会话「' + conversation.title + '」' : conversation.title + ' · 本机')}</p>
            <div class="access-sections">${sections()}</div><p class="dialog-note">${expert ? '可在主会话调整访问范围。' : '更改对后续请求生效。'}</p>${expert ? `<div class="dialog-actions"><button type="button" data-action="eh:open:${esc(encodeURIComponent(owner))}:${esc(encodeURIComponent(expert.contextID))}">返回专家会话</button></div>` : ''}</div>`);
        const list = dialog.querySelector('.access-sections');
        list.onchange = event => {
            const control = event.target;
            if (!control.matches('[data-access-key]') || control.disabled) return;
            values.set(control.dataset.accessKey, control.checked);
            const inspectorSource = document.querySelector(`[data-inspector-source="${CSS.escape(control.dataset.accessKey)}"]`);
            if (inspectorSource) inspectorSource.checked = control.checked;
            if (control.dataset.accessKey === 'calendar') {
                list.innerHTML = sections();
                window.bind(list);
                list.querySelector('[data-access-key="calendar"]').focus({preventScroll:true});
            }
        };
    }
    return {open, inspectorSources, bindInspector};
})();
