import { getContext, setContext, type Snippet } from 'svelte';

/** `inList` is false while the sidebar is closed. The notice then lies above the page. */
export type SidebarNotice = Snippet<[inList: boolean]>;

const key = Symbol('sidebar-notices');
/** The app offers its messages to the desktop sidebar, where they cover nothing and move no page. */
export const provideSidebarNotices = (notices: () => SidebarNotice[]) => setContext(key, notices);
export const sidebarNotices = () => getContext<(() => SidebarNotice[]) | undefined>(key) ?? (() => []);
