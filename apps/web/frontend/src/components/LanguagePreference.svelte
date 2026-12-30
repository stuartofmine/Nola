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
