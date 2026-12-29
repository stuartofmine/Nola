import { getContext, setContext, type Snippet } from 'svelte';

/** `compact` is true while the sidebar shows only its icons. */
export type SidebarNotice = Snippet<[compact: boolean]>;

const key = Symbol('sidebar-notices');
/** The app offers its messages to the desktop sidebar, where they cover nothing and move no page. */
export const provideSidebarNotices = (notices: () => SidebarNotice[]) => setContext(key, notices);
export const sidebarNotices = () => getContext<(() => SidebarNotice[]) | undefined>(key) ?? (() => []);
