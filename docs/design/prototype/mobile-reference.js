// SPDX-License-Identifier: Apache-2.0
// Pair the active prototype screen with a captured native screen.
(() => {
    const frame = document.getElementById('phone');
    const checkbox = document.getElementById('compare');
    const reference = document.getElementById('reference');
    const image = reference.querySelector('img');
    const names = {conversations:'对话列表', activity:'活动', information:'资料', settings:'设置',
        chat:'对话', service:'服务地址', local:'本地模型', host:'宿主机', access:'访问权限', details:'会话操作'};
    let observer;
    function update() {
        const doc = frame.contentDocument;
        const stage = doc?.querySelector('.im-stage');
        const modal = doc?.querySelector('dialog[open]');
        const os = stage?.dataset.os;
        let key = stage?.dataset.route;
        if (modal) {
            if (modal.querySelector('.access-preview')) key = 'access';
            else if (modal.querySelector('.android-actions [data-action="im:android:context"]')) key = 'details';
            else key = null;
        } else if (key === 'models') {
            const tab = stage.querySelector('[data-action^="im:ios-model-tab:"][aria-pressed="true"], [data-action^="im:android:tab:"][aria-selected="true"]');
            key = tab?.dataset.action.split(':').pop();
        } else if (key === 'im-details' && os === 'ios') key = 'details';
        const label = names[key];
        image.hidden = !label;
        document.getElementById('missing').hidden = !!label;
        reference.querySelector('figcaption').textContent = os === 'ios' ? 'iOS 模拟器 · 中文 · 深色' : 'Android 模拟器 · 英文 · 深色';
        if (label) {
            const src = 'platform-captures/' + os + '/' + key + '.webp';
            if (image.getAttribute('src') !== src) image.src = src;
            image.alt = label + '的原生截图';
        }
    }
    function watch() {
        observer?.disconnect();
        reference.hidden = !checkbox.checked;
        if (reference.hidden) return;
        update();
        if (!frame.contentDocument?.body) return;
        observer = new MutationObserver(update);
        observer.observe(frame.contentDocument.body, {subtree:true,childList:true,attributes:true,attributeFilter:['open']});
    }
    checkbox.checked = new URLSearchParams(location.search).get('compare') === '1';
    checkbox.addEventListener('change', () => {
        const url = new URL(location.href);
        if (checkbox.checked) url.searchParams.set('compare', '1');
        else url.searchParams.delete('compare');
        history.replaceState(null, '', url);
        watch();
    });
    frame.addEventListener('load', watch);
    watch();
})();
