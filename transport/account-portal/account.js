'use strict';
if (location.hostname === 'api.nola.top') location.replace('https://account.nola.top/');
const zh = navigator.language.startsWith('zh');
const t = (cn, en) => (zh ? cn : en);
document.documentElement.lang = zh ? 'zh-Hans' : 'en';
const box = document.querySelector('article');
const statusLine = document.querySelector('[role=status]');

function add(parent, tag, text = '', cls = '') {
    const x = document.createElement(tag);
    if (text) x.textContent = text;
    if (cls) x.className = cls;
    parent.append(x);
    return x;
}

const returnKey = 'nola.returnUrl.v1';
function sanitizeReturnUrl(raw) {
    if (!raw || raw.length > 512) return '';
    try {
        const u = new URL(raw);
        if (u.protocol === 'http:' && !u.username && !u.password
            && ['127.0.0.1', 'localhost', '[::1]'].includes(u.hostname)) {
            return u.href;
        }
    } catch {}
    return '';
}

function captureReturnUrl() {
    const q = new URLSearchParams(location.search).get('ret');
    const safe = sanitizeReturnUrl(q);
    if (safe) sessionStorage.setItem(returnKey, safe);
    return safe || sanitizeReturnUrl(sessionStorage.getItem(returnKey) || '');
}

function returnToNola(source, nonce, cancelled = false, accountLabel = '') {
    const ret = captureReturnUrl();
    sessionStorage.removeItem(returnKey);
    const labelParam = !cancelled && accountLabel ? '?label=' + encodeURIComponent(accountLabel) : '';
    if (source === 'mac') {
        location.replace('nola-account://' + (cancelled ? 'cancel/' : 'linked/') + nonce + labelParam);
        return;
    }
    const target = ret ? new URL(ret) : null;
    if (target && !cancelled) {
        target.searchParams.set('account_nonce', nonce);
        if (accountLabel) target.searchParams.set('account_label', accountLabel);
    }
    if (source === 'web') {
        try {
            if (window.opener && !window.opener.closed) {
                const message = { type: 'nola:account-linked', ok: !cancelled, nonce };
                if (target && !cancelled) message.accountLabel = accountLabel;
                window.opener.postMessage(message, target?.origin || '*');
                window.opener.focus();
                window.close();
                return;
            }
        } catch {}
    }
    if (target) location.replace(target.href);
    else if (source === 'tab') history.back();
}

function show(err) {
    const phase = ['oauth_timeout', 'oauth_redirect', 'oauth_key', 'oauth_sign', 'oauth_network', 'oauth_response', 'oauth_client', 'oauth_exchange', 'oauth_verify', 'oauth_nonce'];
    if (phase.includes(err.message)) {
        statusLine.textContent = t('快捷登录未完成，可改用下方邮箱验证码登录。错误代码 ', 'Quick sign-in failed. You can use email verification below. Error ') + err.message;
        return;
    }
    statusLine.textContent = ({
        origin: t('登录页面已过期，请重新打开账号页。', 'Open the account page again.'),
        invalid: t('授权返回的信息不完整，请重新登录。', 'Incomplete authorization response. Sign in again.'),
        retry: t('账号服务暂时不可用，请稍后再试。', 'Account service unavailable. Try again later.'),
        oauth_grant: t('授权码已过期或已使用，请重新登录。', 'Authorization expired or already used. Sign in again.'),
        link_expired: t('绑定请求已失效，请回到电脑重新发起。', 'Start a new link request from your computer.'),
        cancelled: t('已取消第三方授权。', 'Authorization cancelled.'),
        oauth: t('登录链接已失效，请重新发起授权。', 'Sign-in expired. Start again.'),
        provider: t('此登录方式尚未开放。', 'This sign-in method is not available yet.'),
        challenge: t('请先完成人机验证。', 'Complete the security check first.'),
        bad_code: t('验证码错误或已过期。', 'Invalid or expired code.'),
        rate_limit: t('操作太频繁，请稍后再试。', 'Too many attempts. Try again later.'),
        delivery: t('发送失败，请确认邮箱后再试。', 'Delivery failed. Check the address and retry.'),
        mail_budget: t('本月发信额度已用完。', 'Monthly email limit reached.'),
        reauth: t('请验证当前账号后继续绑定。', 'Verify your current account to continue.'),
        unknown_identity: t('这个登录方式还没有 Nola 账号，请选择原来使用的方式。', 'No account uses that method yet. Choose your original sign-in method.'),
        wrong_identity: t('请选择当前账号已绑定的登录方式，或切换回原来的账号。', 'Choose the identity already linked to this account.'),
        merge_changed: t('请求已过期或账号内容已变化，请取消后重新绑定。', 'Request expired or account changed. Cancel and start again.'),
        merge_busy: t('流量正在结算，请稍后重试。', 'Usage is being reconciled. Please retry shortly.'),
        linked: t('已绑定其他账号。', 'Already linked to another account.'),
        unavailable: t('请检查绑定状态和设备数量，重新生成命令。', 'Check linked devices and generate a new command.'),
        proof: t('请粘贴完整的签名。', 'Paste the complete signature.'),
        email: t('请检查邮箱地址。', 'Check your email address.')
    })[err.message] || t('操作失败，请刷新后重试。', 'Refresh and try again.');
}

async function run(btn, fn) {
    btn.disabled = true;
    statusLine.textContent = '';
    try { await fn(); } catch (e) { show(e); } finally { btn.disabled = false; }
}

function button(parent, label, fn, cls = '') {
    const b = add(parent, 'button', label, cls);
    b.type = 'button';
    b.onclick = () => run(b, fn);
    return b;
}

function input(parent, label, type = 'text') {
    const wrap = add(parent, 'label', label);
    const el = add(wrap, 'input');
    el.type = type;
    el.required = true;
    return el;
}

async function api(path, data) {
    const r = await fetch('/v1/' + path, data ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data) } : {});
    const result = await r.json();
    if (!r.ok) throw Error(result.error);
    return result;
}

const providerIcons = {
    github: '<svg class="oauth-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 2a10 10 0 0 0-3.16 19.49c.5.09.68-.22.68-.48v-1.7c-2.78.6-3.37-1.19-3.37-1.19-.45-1.16-1.11-1.47-1.11-1.47-.91-.62.07-.61.07-.61 1 .07 1.53 1.04 1.53 1.04.9 1.53 2.35 1.09 2.92.83.09-.65.35-1.09.63-1.34-2.22-.25-4.55-1.11-4.55-4.94 0-1.09.39-1.98 1.03-2.68-.1-.25-.45-1.27.1-2.64 0 0 .84-.27 2.75 1.02a9.5 9.5 0 0 1 5 0c1.91-1.29 2.75-1.02 2.75-1.02.55 1.37.2 2.39.1 2.64.64.7 1.03 1.59 1.03 2.68 0 3.84-2.34 4.68-4.57 4.93.36.31.68.92.68 1.85v2.75c0 .27.18.58.69.48A10 10 0 0 0 12 2z"/></svg>',
    google: '<svg class="oauth-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 12h8.5M12 3a9 9 0 0 1 6.36 2.64"/></svg>',
    apple: '<svg class="oauth-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16.37 12.66c.02 2.15 1.88 2.86 1.9 2.87-.02.05-.3 1.02-.98 2.02-.59.86-1.21 1.72-2.18 1.74-.95.02-1.26-.56-2.35-.56-1.09 0-1.43.54-2.33.58-.94.04-1.65-.94-2.25-1.8-1.22-1.76-2.15-4.98-.9-7.15.62-1.08 1.73-1.76 2.94-1.78.92-.02 1.78.62 2.35.62.56 0 1.62-.77 2.73-.66.46.02 1.77.19 2.61 1.42-.07.04-1.56.91-1.54 2.7zM14.58 6.4c.5-.6.83-1.44.74-2.27-.72.03-1.59.48-2.1 1.08-.46.53-.87 1.38-.76 2.2.8.06 1.62-.41 2.12-1.01z"/></svg>',
};

function login(parent, info, verify = false, mode = '') {
    const form = add(parent, 'form');
    const email = input(form, t('邮箱地址', 'Email address'), 'email');
    email.placeholder = 'name@example.com';
    email.autocomplete = 'email';
    email.maxLength = 254;
    let challenge = '', widget, nonce, code;
    const check = add(form, 'div');
    check.id = 'check';
    if (info.site) {
        const s = add(document.head, 'script');
        s.onload = () => {
            widget = turnstile.render(check, {
                sitekey: info.site, action: 'signin', size: 'flexible',
                callback: v => (challenge = v), 'expired-callback': () => (challenge = ''),
            });
        };
        s.onerror = () => show(Error('challenge'));
        s.src = 'https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit';
    }
    const send = add(form, 'button', t('发送邮箱验证码', 'Send verification code'), 'main');
    form.onsubmit = e => {
        e.preventDefault();
        if (send.disabled) return;
        run(send, async () => {
            if (nonce) {
                await api('login', { email: email.value, nonce, code: code.value, verify, mode, link: !!info.profile });
                location.replace(verify ? '/?verified=1' : '/');
                return;
            }
            if (info.site && !challenge) throw Error('challenge');
            try {
                nonce = (await api('code', { email: email.value, challenge, verify, mode, link: !!info.profile, language: zh ? 'zh' : 'en' })).nonce;
            } catch (e) {
                if (widget != null) { challenge = ''; turnstile.reset(widget); }
                throw e;
            }
            check.remove();
            email.readOnly = true;
            send.remove();
            add(form, 'p', t('请查看收件箱和垃圾邮件，验证码 5 分钟内有效。', 'Check your inbox and spam folder. The code expires in 5 minutes.'));
            code = input(form, t('六位验证码', '6-digit code'));
            code.inputMode = 'numeric';
            code.pattern = '[0-9]{6}';
            code.maxLength = 6;
            code.autocomplete = 'one-time-code';
            form.append(send);
            send.textContent = t('确认登录', 'Verify & sign in');
            code.focus();
            button(form, t('更换邮箱或重新发送', 'Change email or request another code'), () => location.reload(), 'ghost');
        });
    };
}

const names = { github: 'GitHub', apple: 'Apple', google: 'Google', email: t('邮箱', 'Email') };
function oauthForm(parent, provider, mode, caption) {
    const form = add(parent, 'form');
    form.method = 'post';
    form.action = '/oauth/' + provider + '/start' + (mode ? '?' + mode + '=1' : '');
    const btn = add(form, 'button', '', 'oauth-btn');
    if (providerIcons[provider]) btn.insertAdjacentHTML('afterbegin', providerIcons[provider]);
    add(btn, 'span', caption);
    return form;
}

// Render two clearly separated login tiers:
// 1. Top card: 1-click Quick Sign-In (GitHub / Google / Apple)
// 2. Clear "── 或使用邮箱验证码 ──" divider
// 3. Bottom card: Email OTP verification
function renderLayeredSignIn(info, verify = false, mode = '', excludeProvider = '') {
    const providers = (info.providers || []).filter(p => p !== excludeProvider);
    if (providers.length) {
        const quickCard = add(box, 'section', '', 'auth-section');
        add(quickCard, 'span', t('方式一 · 一键快捷登录（推荐）', 'Option 1 · One-click sign-in'), 'auth-section-title');
        const stack = add(quickCard, 'div', '', 'oauth-stack');
        for (const p of providers) {
            oauthForm(stack, p, mode, t('通过 ' + names[p] + ' 继续', 'Continue with ' + names[p]));
        }
    }
    if (info.mail && excludeProvider !== 'email') {
        if (providers.length) {
            add(box, 'div', t('或使用邮箱验证码登录', 'Or sign in with email code'), 'auth-divider');
        }
        const mailCard = add(box, 'section', '', 'auth-section');
        add(mailCard, 'span', t('方式二 · 邮箱验证码登录', 'Option 2 · Email verification code'), 'auth-section-title');
        login(mailCard, info, verify, mode);
    }
}

const pendingKey = 'nola.pendingHost.v2';
const hostRequest = /^(mac|web|tab)[:=]([a-z2-7]{52}\.(\d{10})\.([\w-]{43})\.[\w-]{86})$/;

function pendingHost() {
    const url = new URL(location.href);
    const incoming = !!url.hash || url.searchParams.has('open');
    if (incoming) {
        // A new request owns its return address. Never resume an older tab's
        // enrollment when a new fragment is malformed or absent.
        sessionStorage.removeItem(pendingKey);
        sessionStorage.removeItem(returnKey);
        const match = hostRequest.exec(url.hash.slice(1).split('&')[0]);
        if (match) sessionStorage.setItem(pendingKey, match[1] + ':' + match[2]);
        captureReturnUrl();
        url.searchParams.delete('open');
        url.searchParams.delete('ret');
        history.replaceState(null, '', url.pathname + url.search);
        if (!match) throw Error('invalid');
    }
    const saved = sessionStorage.getItem(pendingKey);
    if (!saved) return null;
    const match = hostRequest.exec(saved);
    if (!match || Number(match[3]) <= Date.now() / 1000) {
        sessionStorage.removeItem(pendingKey);
        sessionStorage.removeItem(returnKey);
        if (incoming) throw Error('link_expired');
        return null;
    }
    const [, source, proof, expires, nonce] = match;
    return { source, proof, room: proof.split('.')[0], expires: Number(expires), nonce };
}

// Older clients may reuse the same tab and change only the URL fragment.
window.addEventListener('hashchange', () => {
    if (/^#(mac|web|tab)=/.test(location.hash)) location.reload();
});

function confirmLink(profile, link) {
    const { source, proof, room, nonce, expires } = link;
    add(box, 'h1', t('允许绑定这台电脑吗？', 'Link this computer?'));
    add(box, 'p', profile.identities.map(i => i.label).join(' · '));
    const cancel = () => {
        sessionStorage.removeItem(pendingKey);
        returnToNola(source, nonce, true);
    };
    if (expires <= Date.now() / 1000) {
        sessionStorage.removeItem(pendingKey);
        add(box, 'p', t('请求已过期，请从电脑的连接页重新发起。', 'Request expired. Start again from Connections on your computer.'));
        button(box, t('返回 Nola', 'Return to Nola'), cancel, 'main');
        return;
    }
    add(box, 'p', t('请核对 Nola「连接」页的设备标识。绑定后，这台电脑将共享你的官方中继额度。', 'Match this ID with Connections in Nola. This computer will share your relay allowance.'));
    add(box, 'pre', room.slice(0, 8));
    const existing = profile.rooms.find(h => h.id === room);
    const label = input(box, t('电脑名称（可选）', 'Computer name (optional)'));
    label.required = false;
    label.maxLength = 50;
    label.value = existing?.label || (source === 'mac' ? 'Mac' : '');
    button(box, t('允许绑定并返回 Nola', 'Allow & return to Nola'), async () => {
        back.disabled = true;
        try {
            if (expires <= Date.now() / 1000) throw Error('link_expired');
            await api('bind', { proof, label: label.value });
        } catch (e) {
            back.disabled = false;
            if (e.message === 'link_expired') sessionStorage.removeItem(pendingKey);
            throw e;
        }
        sessionStorage.removeItem(pendingKey);
        box.replaceChildren();
        add(box, 'h1', t('电脑已绑定', 'Computer linked'));
        add(box, 'p', t('正在自动返回 Nola…', 'Returning to Nola automatically…'));
        const primaryIdentity = (profile.identities || []).map(i => i.label).filter(Boolean)[0] || '';
        const finish = () => returnToNola(source, nonce, false, primaryIdentity);
        button(box, t('返回 Nola', 'Return to Nola'), finish, 'main');
        finish();
    }, 'main');
    const back = button(box, t('取消', 'Cancel'), cancel, 'ghost');
}

async function dashboard(profile) {
    button(document.querySelector('header'), t('退出', 'Sign out'), async () => { await api('logout', {}); location.replace('/'); });
    const ret = captureReturnUrl();
    if (ret) {
        button(box, t('返回 Nola', 'Return to Nola'), () => {
            sessionStorage.removeItem(returnKey);
            location.replace(ret);
        }, 'main');
    }
    const q = profile.quota;
    add(box, 'h1', t('今日剩余 ', 'Today · ') + (q.remaining / 1e6).toFixed(2) + ' MB');
    const bar = add(box, 'progress', '', q.allocated >= q.limit * 0.8 ? 'warn' : '');
    bar.max = q.limit;
    bar.value = q.allocated;
    add(box, 'p', t('中继限额接入中。启用后每个账号、每台电脑每天各限 100 MB，换账号不重置电脑额度。北京时间零点重置。', 'Rollout pending. Each account and host has a 100 MB daily limit. Switching accounts does not reset a host. Resets at midnight UTC+8.'));
    add(box, 'h2', t('已绑定的宿主机', 'Linked hosts'));
    for (const host of profile.rooms) {
        const row = add(box, 'div', '', 'row');
        add(row, 'span', (host.label || 'Nola') + ' · ' + host.id.slice(0, 8) + ' · ' + t('可用 ', 'Available ') + (host.remaining / 1e6).toFixed(2) + ' MB');
        button(row, t('解绑', 'Unlink'), async () => {
            if (confirm(t('确认取消这台电脑的中继授权？', 'Revoke relay access for this host?'))) {
                await api('unbind', { room: host.id });
                location.reload();
            }
        });
    }
    if (!profile.rooms.length) add(box, 'p', t('还没有绑定电脑。请在电脑上打开 Nola，进入「连接」，选择「绑定这台电脑」。', 'No computers linked. Open Connections in Nola on your computer and choose “Link this computer”.'));
    add(box, 'h2', t('登录方式', 'Sign-in methods'));
    for (const item of profile.identities) add(box, 'p', item.label || item.provider);
}

const resumeKey = 'nola.resumeLink', intentKey = 'nola.linkIntent';
function cancelFlow() {
    sessionStorage.removeItem(resumeKey);
    sessionStorage.removeItem(intentKey);
    location.replace('/');
}

function verifyCurrent(info, target) {
    const profile = info.profile;
    sessionStorage.setItem(resumeKey, target);
    box.replaceChildren();
    add(box, 'h1', t('验证当前账号', 'Verify your account'));
    if (sessionStorage.getItem(intentKey) === 'merge') add(box, 'p', t('先用当前账号的登录方式验证身份，再验证另一个账号。确认前不会合并。', 'Verify this account first, then verify the other one. You’ll review both before merging.'));
    else add(box, 'p', t('选择已绑定的登录方式。验证后将继续绑定 ', 'Choose an existing sign-in method. Then continue linking ') + names[target] + t('，无需退出。', '. No sign-out needed.'));
    const linkedProviders = profile.identities.map(i => i.provider);
    renderLayeredSignIn({
        ...info,
        mail: info.mail && linkedProviders.includes('email'),
        providers: (info.providers || []).filter(p => linkedProviders.includes(p)),
    }, true, 'verify');
    button(box, t('取消', 'Cancel'), cancelFlow, 'ghost');
}

function review(profile) {
    const pending = profile.pending;
    let apply;
    const showAccount = (title, methods, rooms) => {
        add(box, 'h2', title);
        add(box, 'p', methods.map(i => i.label || names[i.provider]).join(' · '));
        add(box, 'p', rooms.length ? t('电脑 · ', 'Hosts · ') + rooms.join(', ') : t('没有绑定电脑', 'No linked computers'));
    };
    add(box, 'h1', t('合并两个账号？', 'Merge accounts?'));
    add(box, 'p', t('这个登录方式已属于另一个 Nola 账号。合并后，以下登录方式都能访问同一组设备。', 'This sign-in method belongs to another Nola account. After merging, each method below can access all listed devices.'));
    showAccount(t('保留当前账号', 'Keep this account'), profile.identities, profile.rooms.map(h => h.label || h.id.slice(0, 8)));
    showAccount(t('从另一个账号转入', 'Transfer from the other account'), pending.methods, pending.rooms);
    if (pending.blocked) {
        add(box, 'p', pending.blocked === 'devices'
            ? t('合计超过 10 台电脑。请先解绑不用的设备。', 'More than 10 hosts. Unlink unused devices first.')
            : t('两个账号有同类型的登录方式，无法安全合并。原账号保持不变。', 'Both accounts use the same provider. No changes were made.'));
    } else {
        const left = Math.max(0, profile.quota.limit - profile.quota.allocated - pending.allocated);
        add(box, 'h2', t('今日预计剩余 ', 'Estimated balance today · ') + (left / 1e6).toFixed(2) + ' MB');
        add(box, 'p', t('每天共享 100 MB。今天两边已用和预留的流量都会计入。合并后其他会话将退出，无法自行拆分。', 'Both accounts’ usage and reservations count toward one 100 MB daily limit. Other sessions will sign out. You cannot split the accounts afterward.'));
        apply = button(box, t('确认合并账号', 'Confirm merge'), async () => {
            if (pending.expires * 1000 <= Date.now()) throw Error('merge_changed');
            back.disabled = true;
            try {
                await api('merge', { ticket: pending.ticket });
                sessionStorage.setItem('nola.merged', '1');
                cancelFlow();
            } catch (e) {
                back.disabled = false;
                throw e;
            }
        }, 'main');
        setTimeout(() => {
            apply.disabled = true;
            show(Error('merge_changed'));
        }, Math.max(1, pending.expires * 1000 - Date.now()));
    }
    const back = button(box, t('取消，保留两个账号', 'Cancel and keep both accounts'), async () => {
        if (apply) apply.disabled = true;
        try {
            await api('merge/cancel', { ticket: pending.ticket });
            cancelFlow();
        } catch (e) {
            if (apply && pending.expires * 1000 > Date.now()) apply.disabled = false;
            throw e;
        }
    }, 'ghost');
}

async function start() {
    const link = pendingHost();
    const params = new URLSearchParams(location.search);
    const error = params.get('error');
    const resume = sessionStorage.getItem(resumeKey);
    const info = await api('me');
    const profile = info.profile;
    const available = [...(info.providers || []), ...(info.mail ? ['email'] : [])];
    if (profile?.pending) {
        sessionStorage.removeItem(resumeKey);
        return review(profile);
    }
    if (info.signup) {
        if (error) show(Error(error));
        const pending = info.signup;
        const finish = async action => {
            await api('signup', { ticket: pending.ticket, action });
            sessionStorage.removeItem('nola.existing');
            location.replace('/');
        };
        if (profile) {
            add(box, 'h1', t('确认关联登录方式', 'Confirm sign-in method'));
            add(box, 'p', t('将 ', 'Add ') + pending.label + t(' 关联到当前账号：', ' to ') + profile.identities.map(i => i.label).join(' · '));
            add(box, 'p', t('以后使用任一方式登录，电脑和流量都保持一致。', 'Both methods will open the same account with the same computers and usage.'));
            button(box, t('确认关联', 'Link accounts'), () => finish('link'), 'main');
        } else {
            const choose = () => {
                sessionStorage.setItem('nola.existing', pending.ticket);
                box.replaceChildren();
                add(box, 'h1', t('登录原来的账号', 'Sign in as before'));
                add(box, 'p', t('验证后再确认关联 ', 'Then confirm linking ') + pending.label);
                renderLayeredSignIn(info, false, 'existing', pending.provider);
                button(box, t('返回', 'Back'), () => { sessionStorage.removeItem('nola.existing'); location.replace('/'); }, 'ghost');
            };
            if (sessionStorage.getItem('nola.existing') === pending.ticket) return choose();
            add(box, 'h1', t('你用过 Nola 吗？', 'Have you used Nola before?'));
            add(box, 'p', pending.label + t(' 还没有关联账号。关联原来的账号，就能继续使用已有的电脑和流量。', ' is not linked yet. Keep your computers and usage by connecting your existing account.'));
            button(box, t('关联已有账号', 'Link an existing account'), choose, 'main');
            button(box, t('首次使用，创建新账号', 'New here? Create an account'), () => finish('create'));
        }
        button(box, t('取消', 'Cancel'), () => finish('cancel'), 'ghost');
        return;
    }
    if (profile && link) return confirmLink(profile, link);
    if (error) show(Error(error));
    if (!profile) {
        sessionStorage.removeItem(resumeKey);
        add(box, 'h1', t('登录 Nola 账号', 'Sign in to Nola'));
        add(box, 'p', t('任选一种方式即可完成登录；已有账号请使用原来绑定的方式。', 'Choose either quick sign-in or email code below. Existing users should use their previously linked method.'));
        renderLayeredSignIn(info);
        return;
    }
    const intent = sessionStorage.getItem(intentKey) === 'merge' ? 'merge' : 'link';
    const methods = available.filter(p => !profile.identities.some(i => i.provider === p));
    const validUntil = Date.now() + 1000 * profile.freshFor;
    const fresh = () => Date.now() + 5000 < validUntil;
    if (methods.includes(resume) && (!fresh() || error === 'wrong_identity' || error === 'cancelled' || error === 'reauth')) {
        verifyCurrent(info, resume);
        return;
    }
    sessionStorage.removeItem(resumeKey);
    if (params.has('verified') && methods.includes(resume) && fresh() && resume !== 'email') {
        history.replaceState(null, '', '/');
        add(box, 'p', t('验证成功，正在前往 ', 'Verified. Continuing with ') + names[resume]);
        oauthForm(box, resume, intent, t('继续', 'Continue')).submit();
        return;
    }
    if (sessionStorage.getItem('nola.merged')) {
        sessionStorage.removeItem('nola.merged');
        add(box, 'p', t('账号已合并，登录方式与设备已统一。', 'Accounts merged. Sign-in methods and devices are now shared.'));
    }
    await dashboard(profile);
    const linkMethod = (p, mode = 'link') => {
        sessionStorage.setItem(intentKey, mode);
        if (!fresh()) return verifyCurrent(info, p);
        sessionStorage.setItem(resumeKey, p);
        if (p === 'email') {
            box.replaceChildren();
            add(box, 'h1', mode === 'merge' ? t('验证另一个账号', 'Verify the other account') : t('绑定邮箱', 'Link email'));
            login(box, info, false, mode);
            button(box, t('取消', 'Cancel'), cancelFlow, 'ghost');
        } else {
            const f = oauthForm(box, p, mode, names[p]);
            f.hidden = true;
            f.submit();
        }
    };
    if (resume === 'email' && params.has('verified') && methods.includes(resume)) return linkMethod('email', intent);
    if (methods.length) button(box, t('合并已有账号', 'Merge another account'), () => {
        box.replaceChildren();
        add(box, 'h1', t('验证另一个账号', 'Verify the other account'));
        add(box, 'p', t('选择另一个账号的登录方式。验证后先核对设备和额度，确认前不会合并。', 'Choose the other account’s login. Review devices and usage before confirming.'));
        for (const p of methods) button(box, t('使用 ', 'Continue with ') + names[p] + t(' 验证', ''), () => linkMethod(p, 'merge'));
        button(box, t('取消', 'Cancel'), cancelFlow, 'ghost');
    }, 'main');
    for (const p of methods) button(box, t('绑定 ', 'Link ') + names[p], () => linkMethod(p));
}
start().catch(show);
