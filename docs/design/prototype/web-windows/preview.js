// SPDX-License-Identifier: Apache-2.0
(() => {
    const screens = window.NolaDesktopScreens;
    const select = document.getElementById('screen');
    const shot = document.getElementById('shot');
    const links = document.getElementById('links');
    const caption = document.getElementById('caption');
    for (const [id, screen] of Object.entries(screens)) select.add(new Option(screen.title, id));
    function render() {
        const target = location.hash.slice(1);
        const id = Object.hasOwn(screens, target) ? target : 'chat';
        const screen = screens[id];
        select.value = id;
        shot.src = 'web-windows/' + id + '.webp';
        shot.alt = screen.title + '，实际界面截图';
        document.title = screen.title + ' · Nola 桌面原型';
        caption.textContent = id === 'starting' || id === 'recovery'
            ? screen.title + ' · Windows Tauri 启动模板，使用演示状态在浏览器中渲染。'
            : screen.title + ' · 共享 Web 工作区截图。点击导航可查看页面；标签页的连续操作可在交互预览中体验。';
        links.replaceChildren();
        for (const [destination,x,y,width,height] of screen.links) {
            if (destination === id) continue;
            const a = document.createElement('a');
            a.href = '#' + destination;
            a.className = 'hit';
            a.title = screens[destination].title;
            a.setAttribute('aria-label','查看' + screens[destination].title);
            Object.assign(a.style, {left:x/13.6+'%',top:y/8.5+'%',width:width/13.6+'%',height:height/8.5+'%'});
            links.append(a);
        }
    }
    select.addEventListener('change', () => { location.hash = select.value; });
    window.addEventListener('hashchange', render);
    render();
})();
