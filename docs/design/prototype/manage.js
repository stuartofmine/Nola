/* Evidence-mapped local demonstrations. No network, credentials or remote actions. */
(() => {
    let capTab = '技能', sourceFilter = '全部', activityFilter = '全部', activityQuery = '';
    const capabilities = [
        {id: 'reading', type: '技能', host: '这台 Mac', name: '阅读与整理', description: '从资料中提取要点，并保留依据。', on: true, scope: '所选资料', status: '可用（演示）'},
        {id: 'writing', type: '技能', host: '这台 Mac', name: '写作协作', description: '围绕原意，整理结构与表达。', on: true, scope: '当前对话', status: '可用（演示）'},
        {id: 'review-skill', type: '技能', host: '已连接主机', name: '代码审查工作流', description: '检查改动范围、回归风险与可验证结果。', on: false, scope: '当前工作区', status: '远端主机示例（演示）'},
        {id: 'mcp', type: 'MCP', host: '这台 Mac', name: '参考资料服务', description: '为当前对话提供可检索的参考资料。', on: false, scope: '每次询问', endpoint: 'https://example.invalid/mcp', status: '未测试'},
        {id: 'plugin-browser', type: '插件', host: '这台 Mac', name: '网页阅读插件', description: '按需提取网页正文与结构化摘要。', on: true, scope: '当前对话', status: '已安装（演示）'},
        {id: 'plugin-git', type: '插件', host: '这台 Mac', name: 'Git 变更审阅', description: '在工作区提供差异查看与提交前核对。', on: false, scope: '当前工作区', status: '未启用'},
        {id: 'files', type: '系统访问', host: '这台 Mac', name: '文件与文件夹', description: '只访问你明确选定的范围。', on: false, scope: '每次询问', status: '未授权'},
        {id: 'notifications', type: '系统访问', host: '这台 Mac', name: '通知', description: '完成结果与需要你确认的事项。', on: true, scope: '仅重要事项', status: '本地演示'},
        {id: 'extensions', type: '扩展与诊断', host: '这台 Mac', name: '桌面扩展', description: '连接桌面能力，并查看运行状态。', on: false, scope: '当前设备', status: '未启用'},
        {id: 'diagnostics', type: '扩展与诊断', host: '这台 Mac', name: '连接诊断', description: '检查模型、资料和扩展的模拟状态。', on: true, scope: '仅演示检查', status: '尚未检查'}
    ];
    const activities = [
        {id: 'attention', section: 'attention', kind: 'approval', title: '允许写入项目配置文件', status: '待审批', time: '刚刚', source: '发布脚本重构', chat: 'design', summary: '正在编辑 deploy.yaml，来自「发布脚本重构」。', detail: '将更新后的部署配置写入工作区 deploy.yaml，不对外发送。', result: '已批准并保存 deploy.yaml 到当前工作区。'},
        {id: 'bday-1', section: 'personal', kind: 'birthday', title: '林悦 · 联系人生日', status: '今天', time: '今天', source: '通讯录', summary: '今天是林悦的生日 · 可直接让 Nola 帮忙起草祝福或挑选礼物。', detail: '来自本机通讯录生日提醒，未上传云端。', result: ''},
        {id: 'cal-1', section: 'personal', kind: 'calendar', title: '产品版本评审会', status: '今天 14:00', time: '14:00', source: '日历日程', summary: '今天 14:00 - 15:00 · 会议室 A · 需提前核对发布清单。', detail: '来自系统日历日程。', result: ''},
        {id: 'rem-1', section: 'personal', kind: 'reminder', title: '提交季度报销单', status: '明天截止', time: '明天', source: '注意事项', summary: '提醒事项 · 附上差旅发票 PDF 并发送给财务。', detail: '来自系统提醒事项。', result: ''},
        {id: 'failure', section: 'attention', kind: 'automation', title: '每日 GitHub 竞品动态汇总失败', status: '失败', time: '12 分钟前', source: '定时自动化', summary: '网络请求超时，未生成今日报告。已有历史简报保持不变，可一键重试。', detail: '拉取上游 Release API 超时（30s）。已有历史简报保持不变，可立即重试。', result: '重试成功，已生成今日竞品动态简报（共 6 条更新）。'},
        {id: 'running-agent', section: 'running', kind: 'agent', title: '代码审查子代理 · 正在检查鉴权模块', status: '运行中', time: '运行中 42s', source: '后台子代理', chat: 'compare', progress: 67, summary: '已完成 4/6 个文件 · 正在检查 token 校验与会话隔离边界。', detail: '后台子代理正在并行审查 crates/nola-engine 与鉴权中间件，完成后将自动生成摘要。', result: '代码审查完成：未发现高危鉴权漏洞，提出 2 条边界防御建议。'},
        {id: 'morning-brief', section: 'outcome', kind: 'automation', title: '早间科技与 AI 简报', status: '已完成', time: '今天 08:30', source: '定时自动化', chat: 'compare', summary: '已整理 8 条核心动态：Rust 1.100.1 正式发布、macOS 沙箱更新要点与安全修复汇总…', detail: '每日 08:30 自动抓取并提炼你关注的 12 个技术源，去除重复转载并保留原文链接。', result: '共整理 8 条高相关动态，其中 3 条涉及 Rust 工具链与本地模型推理优化。'},
        {id: 'weekly-report', section: 'outcome', kind: 'goal', title: '季度周报草稿已生成', status: '已完成', time: '昨天 19:20', source: '长期目标', chat: 'design', summary: '已汇总本周 14 项提交与里程碑，导出至 workspace/q4-report.md。', detail: '自动汇总本周已完成任务、关键代码变更与待跟进风险，已保存为草稿文件。', result: '草稿已写入 workspace/q4-report.md，可直接打开审阅或继续润色。'}
    ];
    const note = '<div class="demo-banner">虚构演示数据 · 操作仅更新本页状态，不连接服务、不授予系统权限、不提交或推送代码。</div>';
    const action = (text, a, cls = 'text-action') => `<button class="${cls}" data-action="mg-${a}">${text}</button>`;
    const row = c => `<div class="object-row object-row-with-switch"><button type="button" class="object-copy" style="text-align:left;padding:0" data-action="mg-cap:${c.id}"><h3>${esc(c.name)}</h3><p>${esc(c.description)}</p><p class="meta">${esc(c.host || '这台 Mac')} · ${esc(c.scope)}</p></button><button type="button" class="toggle" role="switch" aria-label="${esc(c.name)}" aria-checked="${c.on}" data-action="mg-quick-toggle:${c.id}"></button></div>`;
    let catalogFailed = false;

    function installPreviewLink(platform = 'mac', paired = false) {
        const scene = paired ? 'github-skill-host' : 'github-skill';
        const label = paired ? '在配对 Host 安装' : '从对话安装 GitHub Skill';
        return `<a class="text-action" href="scenarios.html?scene=${scene}&amp;platform=${platform}&amp;theme=${theme}">${label}</a>`;
    }

    function harnessLink(platform = 'mac') {
        return `<a class="text-action" href="scenarios.html?scene=harness-plugins&amp;platform=${platform}&amp;theme=${theme}">插件</a>`;
    }

    function capabilitiesForKind(kind) {
        const targetType = kind === 'mcp' ? 'MCP' : kind === 'plugins' ? '插件' : '技能';
        const filtered = capabilities.filter(c => c.type === targetType && (sourceFilter === '全部' || c.host === sourceFilter));
        const headerActions = targetType === '技能'
            ? `${installPreviewLink()}${action('新建技能…', 'new-skill-preview')}`
            : targetType === '插件'
                ? harnessLink()
                : action('添加服务器…', 'new-mcp-preview');
        return `<div class="cap-toolbar"><div class="segment" role="group" aria-label="来源筛选">${['全部', '这台 Mac', '已连接主机'].map(src => `<button type="button" class="${sourceFilter === src ? 'selected' : ''}" data-action="mg-source-filter:${src}">${src}</button>`).join('')}</div><div class="action-wrap" style="margin:0">${headerActions}</div></div>${catalogFailed ? `<section class="catalog-recovery" role="alert"><h2>无法读取能力清单</h2><p>原有配置保留；重新读取前不能编辑。不会把不完整响应显示为空清单。</p>${action('重新读取', 'catalog-reload', 'primary')}</section>` : `<div class="objects">${filtered.length ? filtered.map(row).join('') : '<div class="empty-state"><h2>此筛选下暂无项目</h2><p>切换到「全部」查看本机与已连接主机项目。</p></div>'}</div>`}<details class="prototype-state-controls"><summary>原型状态预览</summary><p>仅模拟清单读取失败，不连接服务。</p>${action('演示清单读取失败', 'catalog-fail')}</details>${note}`;
    }

    function capabilitiesContent(platform = 'mac') {
        const filtered = capabilities.filter(c => c.type === capTab);
        return `<details class="prototype-state-controls"><summary>原型状态预览</summary><p>仅模拟清单读取失败，不连接服务。</p>${action('演示清单读取失败', 'catalog-fail')}</details>${catalogFailed ? `<section class="catalog-recovery" role="alert"><h2>无法读取能力清单</h2><p>原有配置保留；重新读取前不能编辑。不会把不完整响应显示为空清单。</p>${action('重新读取', 'catalog-reload', 'primary')}</section>` : `<div class="tabs" aria-label="能力类型">${['技能', 'MCP', '系统访问', '扩展与诊断'].map(t => action(t, 'cap-tab:' + t, t === capTab ? 'selected' : '')).join('')}</div>${capTab === '技能' ? `<div class="cap-toolbar">${harnessLink(platform)}${installPreviewLink(platform)}${['ios','android'].includes(platform) ? installPreviewLink(platform, true) : ''}</div>` : ''}<div class="objects">${filtered.map(row).join('')}</div>`}${note}`;
    }

    function capabilitiesView() {
        return `<section class="page">${crumbs('能力与访问')}${pageHead('能力与访问', '需要时启用，始终知道访问的范围。')}${capabilitiesContent()}</section>`;
    }

    function capDetail(id) {
        const c = capabilities.find(item => item.id === id);
        if (!c) return;
        openDialog(c.name, `<p class="muted">${esc(c.description)}</p><dl><div><dt>来源</dt><dd>${esc(c.host || '这台 Mac')}</dd></div><div><dt>访问范围</dt><dd>${esc(c.scope)}</dd></div><div><dt>状态</dt><dd>${esc(c.status)}</dd></div>${c.endpoint ? `<div><dt>演示地址</dt><dd>${esc(c.endpoint)}</dd></div>` : ''}</dl><div class="dialog-actions" style="flex-wrap:wrap">${c.type === 'MCP' ? action('配置', 'configure:' + id) : ''}${c.type === 'MCP' || c.type === '扩展与诊断' ? action('模拟检查', 'test:' + id) : ''}${action(c.on ? '停用' : '启用', 'toggle-cap:' + id, 'primary')}</div><p class="dialog-note">仅本地模拟，不调用服务、不申请操作系统权限。</p>`);
    }

    function syncActivities() {
        const m = conversations.find(c => c.id === 'design')?.messages.find(item => item.permission);
        const a = activities.find(item => item.id === 'attention');
        if (m && a) {
            if (m.permission === 'approved') { a.status = '已完成'; a.section = 'outcome'; }
            else if (m.permission === 'denied') { a.status = '已拒绝'; a.section = 'outcome'; }
            else if (m.permission === 'pending') { a.status = '待审批'; a.section = 'attention'; }
        }
    }

    function filteredActivities() {
        syncActivities();
        const q = activityQuery.trim().toLowerCase();
        return activities.filter(a => {
            const tabOk = activityFilter === '全部'
                || (activityFilter === '待处理' && a.section === 'attention')
                || (activityFilter === '后台与定时' && (a.section === 'running' || a.kind === 'automation' || a.kind === 'agent' || a.kind === 'goal'));
            const textOk = !q || (a.title + ' ' + a.source + ' ' + a.summary + ' ' + a.status).toLowerCase().includes(q);
            return tabOk && textOk;
        });
    }

    function activityCard(a) {
        const dotCls = a.status === '失败' ? 'is-danger' : a.section === 'attention' ? 'is-warn' : a.section === 'running' ? 'is-info' : 'is-success';
        const cardCls = a.status === '失败' ? 'act-card is-failed' : a.section === 'attention' ? 'act-card is-attention' : 'act-card';
        const inlineActions = a.section === 'attention' && a.kind === 'approval'
            ? `<button type="button" class="act-btn is-primary" data-action="mg-quick-approve:${a.id}">批准</button><button type="button" class="act-btn" data-action="mg-activity:${a.id}">查看</button>`
            : a.status === '失败'
                ? `<button type="button" class="act-btn" data-action="mg-quick-retry:${a.id}">重试</button>`
                : a.section === 'running'
                    ? `<button type="button" class="act-btn" data-action="mg-activity:${a.id}">查看进度</button>`
                    : `<button type="button" class="act-btn" data-action="${a.chat ? 'mg-source:' + a.chat : 'mg-activity:' + a.id}">打开</button>`;
        return `<article class="${cardCls}"><button type="button" class="act-card-main" data-action="mg-activity:${a.id}"><div class="act-card-title-row"><span class="act-dot ${dotCls}"></span><span class="act-card-title">${esc(a.title)}</span><span class="act-card-time">${esc(a.time)}</span></div><p class="act-card-summary">${esc(a.summary)}</p>${typeof a.progress === 'number' && a.section === 'running' ? `<div class="act-progress"><div class="act-progress-fill" style="width:${a.progress}%"></div></div>` : ''}</button><div class="act-card-actions">${inlineActions}</div></article>`;
    }

    function activityRows() {
        const found = filteredActivities();
        if (!found.length) {
            return `<div class="empty-state"><h2>一切就绪</h2><p>当前筛选下没有需要处理或正在运行的事项。</p>${action('查看全部', 'clear-activity')}</div>`;
        }
        const groups = [
            ['attention', '待我处理', 'is-warn'],
            ['personal', '近期关注 · 日程与生日', 'is-danger'],
            ['running', '正在进行', 'is-info'],
            ['outcome', '最近产出', 'is-success']
        ];
        return groups.map(([sec, label, dot]) => {
            const items = found.filter(a => a.section === sec);
            if (!items.length) return '';
            return `<section class="act-section"><h2 class="act-section-head"><span class="act-dot ${dot}"></span>${label}</h2><div class="act-list">${items.map(activityCard).join('')}</div></section>`;
        }).join('');
    }

    function activityView() {
        syncActivities();
        const attentionCount = activities.filter(a => a.section === 'attention').length;
        const tabs = [
            ['全部', '全部'],
            ['待处理', `待处理${attentionCount ? `<span class="act-count-pill">${attentionCount}</span>` : ''}`],
            ['后台与定时', '后台与定时']
        ];
        return `<section class="page">${crumbs('活动')}${pageHead('活动', '只聚焦需要你处理、正在进行与后台刚为你产出的结果。')}<div class="act-toolbar"><div class="tabs">${tabs.map(([id, label]) => `<button type="button" class="${id === activityFilter ? 'selected' : ''}" data-action="mg-filter:${id}">${label}</button>`).join('')}</div><label class="search">${svg('search')}<input id="mg-search" aria-label="搜索活动" placeholder="搜索待办、后台任务或产出" value="${esc(activityQuery)}"></label></div><div id="mg-results">${activityRows()}</div>${note}</section>`;
    }

    function activityDetail(id) {
        syncActivities();
        const a = activities.find(x => x.id === id);
        if (!a) return;
        const waiting = a.section === 'attention' && a.kind === 'approval';
        openDialog(a.title, `<div class="context">${esc(a.source)} · ${esc(a.status)} · ${esc(a.time)}</div><div class="detail-section"><p>${esc(a.status === '已完成' ? a.result : a.detail)}</p></div><div class="dialog-actions" style="flex-wrap:wrap">${waiting ? action('拒绝', 'deny:' + a.id) + action('批准', 'approve:' + a.id, 'primary') : ''}${a.status === '失败' ? action('重试', 'retry:' + a.id, 'primary') : ''}${a.chat ? action('打开原对话', 'source:' + a.chat, waiting || a.status === '失败' ? 'text-action' : 'primary') : ''}</div><details class="act-tech-details"><summary>技术详情</summary><dl class="execution-facts"><div><dt>来源类型</dt><dd>${esc(a.kind)}</dd></div><div><dt>记录编号</dt><dd>act-${esc(a.id)}</dd></div><div><dt>执行位置</dt><dd>本机 Mac（原型演示）</dd></div></dl></details>`);
    }

    function handle(a) {
        if (!a.startsWith('mg-')) return false;
        const [key, ...rest] = a.slice(3).split(':'), id = rest.join(':');
        const c = capabilities.find(item => item.id === id), item = activities.find(act => act.id === id);
        if (key === 'catalog-fail') {catalogFailed = true; render();}
        else if (key === 'catalog-reload') {catalogFailed = false; render();}
        else if (key === 'source-filter') {sourceFilter = id; render();}
        else if (key === 'new-skill-preview') {openDialog('新建本地 Skill（演示）', `<p class="dialog-note">本地创建的 Skill 以工作区文件方式管理，启用时显式确认；此原型不写入磁盘。</p><div class="dialog-actions">${action('关闭', 'close-dialog', 'primary')}</div>`);}
        else if (key === 'new-mcp-preview') {openDialog('添加 MCP 服务器（演示）', `<p class="dialog-note">支持 HTTP 与本地 stdio 传输配置；原型不创建子进程或网络连接。</p><div class="dialog-actions">${action('关闭', 'close-dialog', 'primary')}</div>`);}
        else if (key === 'close-dialog') {closeDialog();}
        else if (key === 'reread-config') {
            const form = dialog.querySelector('#mg-config');
            if (form) {
                const saved = capabilities.find(entry => entry.id === form.dataset.capability);
                const notice = form.querySelector('.save-recovery');
                notice.hidden = false;
                notice.textContent = '演示重新读取：当前保存的名称为「' + saved.name + '」。请核对草稿后明确保存，不会自动重发。';
                form.dataset.unconfirmed = 'false';
                form.querySelector('button[type=submit]').disabled = false;
            }
            return true;
        }
        else if (key === 'save-unconfirmed') {
            const form = dialog.querySelector('#mg-config');
            if (form) {
                form.dataset.unconfirmed = 'true';
                form.querySelector('[data-save-preview]').textContent = '下一次保存将演示回执未确认';
            }
            return true;
        }
        else if (key === 'cap-tab') {
            capTab = id;
            if (architectureModule?.getMode?.() === 'desktop' && architectureModule.snapshot().section === 'extensions') {
                architectureModule.syncExtTab?.(id === 'MCP' ? 'mcp' : 'skills');
            }
            render();
        }
        else if (key === 'cap') capDetail(id);
        else if (key === 'configure') {
            openDialog('配置参考资料服务', `<form id="mg-config" data-capability="${esc(id)}"><label for="mg-name">名称</label><input id="mg-name" name="name" required maxlength="60" value="${esc(c.name)}"><label for="mg-endpoint">演示服务地址</label><input id="mg-endpoint" name="endpoint" type="url" required value="${esc(c.endpoint)}"><label for="mg-scope">访问策略</label><select id="mg-scope" name="scope">${['每次询问', '仅所选资料', '只读'].map(s => `<option ${s === c.scope ? 'selected' : ''}>${s}</option>`).join('')}</select><p class="dialog-note">仅保存演示配置。无需也请勿输入密钥；不会访问此地址。</p><details class="prototype-state-controls"><summary>原型保存状态</summary><p data-save-preview>默认演示完整保存回执。</p><button type="button" data-action="mg-save-unconfirmed">演示保存回执未确认</button></details><p class="save-recovery" role="alert" hidden></p><button type="button" data-action="mg-reread-config">重新读取并核对演示配置</button><div class="dialog-actions"><button class="primary" type="submit">保存演示配置</button></div></form>`);
            dialog.querySelector('form').onsubmit = e => {
                e.preventDefault();
                if (e.target.dataset.unconfirmed === 'true') {
                    const notice = e.target.querySelector('.save-recovery');
                    notice.hidden = false;
                    notice.textContent = '保存尚未确认，草稿已保留。请先重新读取配置核对，避免重复提交。';
                    e.target.querySelector('button[type=submit]').disabled = true;
                    return;
                }
                const f = new FormData(e.target);
                c.name = String(f.get('name')).trim();
                c.endpoint = String(f.get('endpoint')).trim();
                c.scope = String(f.get('scope'));
                c.status = '配置已更新，未测试';
                closeDialog();
                render();
                capDetail(c.id);
            };
        }
        else if (key === 'quick-toggle' && c) {
            c.on = !c.on;
            c.status = c.on ? '演示已启用' : '已停用';
            render();
            toast(`${c.name}已${c.on ? '启用' : '停用'}`);
        }
        else if (key === 'toggle-cap') {
            if (c.on) {c.on = false; c.status = '已停用'; closeDialog(); render(); return true;}
            openDialog('确认启用范围', `<p>${esc(c.name)}将使用「${esc(c.scope)}」范围。</p><p class="dialog-note">仅变更原型状态，不会授予真实权限。</p><div class="dialog-actions">${action('不启用', 'cancel-enable:' + id)}${action('允许本次演示', 'enable:' + id, 'primary')}</div>`);
        }
        else if (key === 'cancel-enable') {closeDialog(); toast('未启用，访问范围没有改变');}
        else if (key === 'enable') {c.on = true; c.status = '演示已启用'; closeDialog(); render(); capDetail(id);}
        else if (key === 'test') {c.status = c.id === 'mcp' && !c.on ? '模拟失败：服务未启用' : '模拟检查通过'; closeDialog(); render(); capDetail(id);}
        else if (key === 'filter') {activityFilter = id; render();}
        else if (key === 'clear-activity') {activityFilter = '全部'; activityQuery = ''; render();}
        else if (key === 'activity') activityDetail(id);
        else if (key === 'source') {closeDialog(); navigate('chat', id);}
        else if (key === 'deny') {if (item.id === 'attention') window.handle('deny:1:design'); item.status = '已拒绝'; item.section = 'outcome'; closeDialog(); render(); toast('已拒绝该操作');}
        else if (key === 'request') {if (item.id === 'attention') window.handle('reapprove:1:design'); item.status = '待审批'; item.section = 'attention'; closeDialog(); render(); activityDetail(id);}
        else if (key === 'quick-approve' || key === 'approve') {
            if (item && item.section === 'attention') {
                if (item.id === 'attention') window.handle('approve:1:design');
                item.status = '已完成';
                item.section = 'outcome';
                item.summary = item.result;
                item.time = '刚刚';
            }
            closeDialog();
            render();
            toast('已批准，操作已继续执行');
        }
        else if (key === 'quick-retry' || key === 'retry') {
            if (item) {
                item.status = '已完成';
                item.section = 'outcome';
                item.summary = item.result;
                item.time = '刚刚';
            }
            closeDialog();
            render();
            toast('重试完成，已生成最新产出');
        }
        else if (key === 'input') {
            openDialog('补充整理范围', `<form id="mg-input"><label for="mg-answer">想保留哪些内容？</label><textarea id="mg-answer" name="answer" required maxlength="600" placeholder="例如：保留关键观点和引用来源"></textarea><p class="dialog-note">提交后仅推进本地演示，不启动真实任务。</p><div class="dialog-actions"><button type="submit" class="primary">补充并继续演示</button></div></form>`);
            dialog.querySelector('form').onsubmit = e => {
                e.preventDefault();
                const answer = new FormData(e.target).get('answer').trim();
                if (!answer) return;
                item.answer = answer;
                item.status = '已完成';
                closeDialog();
                render();
                activityDetail(id);
            };
        }
        return true;
    }

    window.manageModule = {
        capabilitiesContent,
        capabilitiesForKind,
        view: p => p === 'capabilities' ? capabilitiesView() : p === 'activity' ? activityView() : null,
        handle,
        bind() {
            const input = document.querySelector('#mg-search');
            if (input) input.oninput = e => {activityQuery = e.target.value; document.querySelector('#mg-results').innerHTML = activityRows(); bind(document.querySelector('#mg-results'));};
        },
        snapshot: () => {
            syncActivities();
            return {capabilities, activities, capTab, sourceFilter};
        }
    };
})();
