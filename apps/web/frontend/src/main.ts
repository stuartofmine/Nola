import { mount } from 'svelte';
import App from './App.svelte';
import './theme.css';
import { initializeLocaleAsync, observeLocaleChanges } from './lib/i18n';

import { installSelectLabelPickers } from './lib/selectLabelPicker';
const stopSelectLabelPickers = installSelectLabelPickers(document);
import.meta.hot?.dispose(stopSelectLabelPickers);

const stopObservingLocale = observeLocaleChanges();
import.meta.hot?.dispose(stopObservingLocale);

void initializeLocaleAsync().finally(() => {
    mount(App, { target: document.getElementById('app')! });
});
