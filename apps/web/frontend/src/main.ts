import { bootstrapRelayFromLocationHash } from './lib/relayTransport';
bootstrapRelayFromLocationHash();

import { mount } from 'svelte';
import App from './App.svelte';
import './theme.css';
import { initializeLocaleAsync, observeLocaleChanges } from './lib/i18n';
import { pageLoader } from './lib/pageRoutes';

import { installFormImeGuard } from './lib/ime';
import { installSelectLabelPickers } from './lib/selectLabelPicker';
const stopFormImeGuard = installFormImeGuard(document);
import.meta.hot?.dispose(stopFormImeGuard);

const stopSelectLabelPickers = installSelectLabelPickers(document);
import.meta.hot?.dispose(stopSelectLabelPickers);

const stopObservingLocale = observeLocaleChanges();
import.meta.hot?.dispose(stopObservingLocale);

// Kick off the active route chunk download in parallel with locale bundle loading
// to eliminate the sequential locale -> mount -> route-chunk boot waterfall.
const initialRouteLoader = pageLoader(window.location.pathname || '/chat');
if (initialRouteLoader) {
    void initialRouteLoader().catch(() => {});
}

void initializeLocaleAsync().finally(() => {
    mount(App, { target: document.getElementById('app')! });
});
