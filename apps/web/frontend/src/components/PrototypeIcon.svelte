<script lang="ts">
    import archive from '../../../../../assets/icons/archive.svg?raw';
    import arrow from '../../../../../assets/icons/arrow.svg?raw';
    import artifacts from '../../../../../assets/icons/artifacts.svg?raw';
    import automation from '../../../../../assets/icons/automation.svg?raw';
    import back from '../../../../../assets/icons/back.svg?raw';
    import bell from '../../../../../assets/icons/bell.svg?raw';
    import bolt from '../../../../../assets/icons/bolt.svg?raw';
    import book from '../../../../../assets/icons/book.svg?raw';
    import bot from '../../../../../assets/icons/bot.svg?raw';
    import brain from '../../../../../assets/icons/brain.svg?raw';
    import calendar from '../../../../../assets/icons/calendar.svg?raw';
    import chart from '../../../../../assets/icons/chart.svg?raw';
    import chat from '../../../../../assets/icons/chat.svg?raw';
    import check from '../../../../../assets/icons/check.svg?raw';
    import checkCircle from '../../../../../assets/icons/check-circle.svg?raw';
    import chevron from '../../../../../assets/icons/chevron.svg?raw';
    import chevronDown from '../../../../../assets/icons/chevron-down.svg?raw';
    import chevronUp from '../../../../../assets/icons/chevron-up.svg?raw';
    import clock from '../../../../../assets/icons/clock.svg?raw';
    import close from '../../../../../assets/icons/close.svg?raw';
    import cloud from '../../../../../assets/icons/cloud.svg?raw';
    import code from '../../../../../assets/icons/code.svg?raw';
    import copy from '../../../../../assets/icons/copy.svg?raw';
    import data from '../../../../../assets/icons/data.svg?raw';
    import edit from '../../../../../assets/icons/edit.svg?raw';
    import error from '../../../../../assets/icons/error.svg?raw';
    import execution from '../../../../../assets/icons/execution.svg?raw';
    import expand from '../../../../../assets/icons/expand.svg?raw';
    import download from '../../../../../assets/icons/download.svg?raw';
    import external from '../../../../../assets/icons/external.svg?raw';
    import eye from '../../../../../assets/icons/eye.svg?raw';
    import eyeOff from '../../../../../assets/icons/eye-off.svg?raw';
    import file from '../../../../../assets/icons/file.svg?raw';
    import folder from '../../../../../assets/icons/folder.svg?raw';
    import globe from '../../../../../assets/icons/globe.svg?raw';
    import goal from '../../../../../assets/icons/goal.svg?raw';
    import heart from '../../../../../assets/icons/heart.svg?raw';
    import host from '../../../../../assets/icons/host.svg?raw';
    import image from '../../../../../assets/icons/image.svg?raw';
    import info from '../../../../../assets/icons/info.svg?raw';
    import link from '../../../../../assets/icons/link.svg?raw';
    import lock from '../../../../../assets/icons/lock.svg?raw';
    import mail from '../../../../../assets/icons/mail.svg?raw';
    import models from '../../../../../assets/icons/models.svg?raw';
    import offline from '../../../../../assets/icons/offline.svg?raw';
    import moon from '../../../../../assets/icons/moon.svg?raw';
    import more from '../../../../../assets/icons/more.svg?raw';
    import overview from '../../../../../assets/icons/overview.svg?raw';
    import person from '../../../../../assets/icons/person.svg?raw';
    import pin from '../../../../../assets/icons/pin.svg?raw';
    import play from '../../../../../assets/icons/play.svg?raw';
    import plus from '../../../../../assets/icons/plus.svg?raw';
    import progress from '../../../../../assets/icons/progress.svg?raw';
    import puzzle from '../../../../../assets/icons/puzzle.svg?raw';
    import question from '../../../../../assets/icons/question.svg?raw';
    import refresh from '../../../../../assets/icons/refresh.svg?raw';
    import review from '../../../../../assets/icons/review.svg?raw';
    import scan from '../../../../../assets/icons/scan.svg?raw';
    import search from '../../../../../assets/icons/search.svg?raw';
    import settings from '../../../../../assets/icons/settings.svg?raw';
    import share from '../../../../../assets/icons/share.svg?raw';
    import shield from '../../../../../assets/icons/shield.svg?raw';
    import sidebar from '../../../../../assets/icons/sidebar.svg?raw';
    import sparkle from '../../../../../assets/icons/sparkle.svg?raw';
    import star from '../../../../../assets/icons/star.svg?raw';
    import stop from '../../../../../assets/icons/stop.svg?raw';
    import sun from '../../../../../assets/icons/sun.svg?raw';
    import trash from '../../../../../assets/icons/trash.svg?raw';
    import tune from '../../../../../assets/icons/tune.svg?raw';
    import warning from '../../../../../assets/icons/warning.svg?raw';
    import wrap from '../../../../../assets/icons/wrap.svg?raw';
    const icons = {
        archive,
        arrow,
        artifacts,
        automation,
        back,
        bell,
        bolt,
        book,
        bot,
        brain,
        calendar,
        chart,
        chat,
        check,
        'check-circle': checkCircle,
        chevron,
        'chevron-down': chevronDown,
        'chevron-up': chevronUp,
        clock,
        close,
        cloud,
        code,
        copy,
        data,
        edit,
        error,
        execution,
        expand,
        download,
        external,
        eye,
        'eye-off': eyeOff,
        file,
        folder,
        globe,
        goal,
        heart,
        host,
        image,
        info,
        link,
        lock,
        mail,
        models, offline,
        moon,
        more,
        overview,
        person,
        pin,
        play,
        plus,
        progress,
        puzzle,
        question,
        refresh,
        review,
        scan,
        search,
        settings,
        share,
        shield,
        sidebar,
        sparkle,
        star,
        stop,
        sun,
        trash,
        tune,
        warning,
        wrap,
    };
    /** Core names an icon too. One that this page does not know stays empty. */
    let {name, size = 20}: {name: keyof typeof icons | (string & {}); size?: number} = $props();
</script>
<!-- Only repository-owned SVG source assets; labels belong to the containing control. -->
<span class="prototype-icon" style:width={`${size}px`} style:height={`${size}px`} aria-hidden="true">{@html icons[name as keyof typeof icons] ?? ''}</span>
<style>
    .prototype-icon { display: inline-flex; flex-shrink: 0; vertical-align: middle; }
    .prototype-icon :global(svg) { width: 100%; height: 100%; }
    /* These point along the line of reading. */
    .prototype-icon:dir(rtl) :global(svg[data-mirrored]) { scale: -1 1; }
</style>
