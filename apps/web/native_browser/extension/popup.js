// SPDX-License-Identifier: AGPL-3.0-only
const text = key => chrome.i18n.getMessage(key);
const statusPanel = document.querySelector("main");
const heading = document.getElementById("status");
const guidance = document.getElementById("guidance");
const retry = document.getElementById("retry");
document.documentElement.lang = chrome.i18n.getUILanguage();
document.title = document.getElementById("title").textContent = text("popupTitle");
retry.textContent = text("retry");

let subscription;

function present(state) {
    if (state === statusPanel.dataset.state && heading.textContent) return;
    statusPanel.dataset.state = state;
    heading.textContent = text(state);
    guidance.textContent = text(state + "Hint");
    retry.hidden = state === "connected" || state === "connecting";
}

function watchConnection() {
    if (subscription) return;
    const port = chrome.runtime.connect({ name: "native_status" });
    subscription = port;
    port.onMessage.addListener(({ state }) => {
        if (port !== subscription) return;
        if (state === "connected") present("connected");
        else if (state === "unavailable") present("unavailable");
        else if (state === "connecting" || state === "idle") {
            // A background retry must not repeatedly move the retry button.
            if (statusPanel.dataset.state !== "disconnected") present("connecting");
        } else present("disconnected");
    });
    port.onDisconnect.addListener(() => {
        if (chrome.runtime.lastError) console.warn(chrome.runtime.lastError.message);
        if (port !== subscription) return;
        subscription = undefined;
        present("disconnected");
    });
}

retry.addEventListener("click", () => {
    present("connecting");
    watchConnection();
    chrome.runtime.sendMessage({ type: "popup_ping" }, response => {
        if (chrome.runtime.lastError || !response?.ok) present("disconnected");
    });
});

present("connecting");
watchConnection();
