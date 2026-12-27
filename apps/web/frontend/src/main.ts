import { bootstrapRelayFromLocationHash, isRelayInvitationFragment } from './lib/relayTransport';
import { mount, unmount } from 'svelte';
import RelayInvitation from './pages/RelayInvitation.svelte';
import App from './App.svelte';
import './theme.css';
import { initializeLocaleAsync, observeLocaleChanges } from './lib/i18n';
import { pageLoader } from './lib/pageRoutes';

import { installFormImeGuard } from './lib/ime';
import { installSelectLabelPickers } from './lib/selectLabelPicker';
let invitation = bootstrapRelayFromLocationHash();
// A second scan in the same browser tab may only change the fragment.
// Re-enter the invite bootstrap, keeping ordinary in-page anchors untouched.
const onHashChange = () => {
    if (isRelayInvitationFragment(location.hash)) window.location.reload();
};
window.addEventListener('hashchange', onHashChange);
import.meta.hot?.dispose(() => window.removeEventListener('hashchange', onHashChange));

const stopFormImeGuard = installFormImeGuard(document);
import.meta.hot?.dispose(stopFormImeGuard);

const stopSelectLabelPickers = installSelectLabelPickers(document);
import.meta.hot?.dispose(stopSelectLabelPickers);

const stopObservingLocale = observeLocaleChanges();
import.meta.hot?.dispose(stopObservingLocale);

// Kick off the active route chunk download in parallel with locale bundle loading
// to eliminate the sequential locale -> mount -> route-chunk boot waterfall.
const initialRouteLoader = !invitation && pageLoader(window.location.pathname || '/chat');
if (initialRouteLoader) {
    void initialRouteLoader().catch(() => {});
}

void initializeLocaleAsync().finally(() => {
    const target = document.getElementById('app')!;
    if (!invitation) {
        mount(App, { target });
        return;
    }
    const review = mount(RelayInvitation, {
        target,
        props: {
            invitation,
            connected: () => {
                void unmount(review).then(() => mount(App, { target }));
            },
        },
    });
    invitation = null;
});
