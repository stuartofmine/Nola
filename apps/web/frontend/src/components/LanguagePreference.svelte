<script lang="ts">
    import {locale, localePreference, supportedLocales, setLocale, t, type Locale} from '../lib/i18n';
    import {languageNames} from '../lib/locales/shell';
</script>
<label class="language-preference">{t($locale, 'shell.language')}
    <select value={$localePreference} onchange={event => setLocale(event.currentTarget.value as Locale | 'system')}>
        <option value="system">{t($locale, 'shell.language.system')}</option>
        {#each supportedLocales as language}<option value={language} lang={language}>{languageNames[language]}</option>{/each}
    </select>
</label>
<style>
    .language-preference { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 24px; font-size: .875rem; min-height: 52px; padding-block: 6px; }
    select { width: min(260px, 100%); min-width: min(160px, 100%); min-height: 38px; }
    @media (pointer: coarse) { select { min-height: 44px; } }
</style>
