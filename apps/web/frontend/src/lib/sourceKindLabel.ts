import { t, type Locale } from './i18n';

export function sourceKindLabel(kind: string, language: Locale) {
    if (kind === 'http') return 'HTTP / HTTPS';
    if (kind === 'rss') return t(language, 'data_sources.kind.rss');
    if (kind === 'sqlite') return t(language, 'data_sources.kind.sqlite');
    if (kind === 'git') return t(language, 'data_sources.kind.git');
    if (kind === 'imap') return t(language, 'data_sources.kind.imap');
    if (kind === 'localFile') return t(language, 'data_sources.kind.local');
    if (kind === 'localFolder' || kind === 'directory') return t(language, 'data_sources.kind.folder');
    return kind;
}
