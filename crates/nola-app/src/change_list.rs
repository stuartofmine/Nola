// SPDX-License-Identifier: AGPL-3.0-only
//! Changed files, ready to show. Git's status and patches are read here once, and
//! every client draws the same rows with the same marks and words.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::tui::i18n::TuiLocale;

/// One file of a patch.
struct Patch {
    path: String,
    /// The former path of a renamed or copied file.
    from: Option<String>,
    mark: char,
    added: usize,
    removed: usize,
    binary: bool,
    /// The file's part of the patch, from its `diff --git` line on.
    text: String,
}

/// Git writes a path with a quote, a tab or other control characters as a C string.
fn unquote(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return raw.to_owned() };
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        out.push(match bytes.next() {
            Some(b'a') => 7,
            Some(b'b') => 8,
            Some(b't') => b'\t',
            Some(b'n') => b'\n',
            Some(b'v') => 11,
            Some(b'f') => 12,
            Some(b'r') => b'\r',
            Some(first @ b'0'..=b'3') => [bytes.next(), bytes.next()].into_iter().flatten()
                .fold(first - b'0', |value, digit| (value << 3) | (digit.wrapping_sub(b'0') & 7)),
            Some(other) => other,
            None => b'\\',
        });
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The path of a `---` or `+++` line. A tab ends a path that contains a space.
fn side(raw: &str) -> Option<String> {
    let path = unquote(raw.split('\t').next().unwrap_or_default());
    (path != "/dev/null").then(|| path.strip_prefix("a/").or_else(|| path.strip_prefix("b/")).unwrap_or(&path).to_owned())
}

/// Files without text have only the first line to name them: `a/PATH b/PATH`, twice the same path.
fn named_twice(header: &str) -> Option<String> {
    let middle = header.len() / 2;
    let (old, new) = (header.get(..middle)?, header.get(middle..)?.strip_prefix(' ')?);
    side(old).filter(|path| side(new).as_ref() == Some(path))
}

/// Git shows an unfinished merge against both sides. Keep what changed against the first one.
fn against_first_side(line: &str) -> Option<String> {
    if let Some(ranges) = line.strip_prefix("@@@ ").and_then(|rest| rest.split(" @@@").next()) {
        let mut ranges = ranges.split(' ');
        return Some(format!("@@ {} {} @@\n", ranges.next()?, ranges.last()?));
    }
    let mut marks = line.chars();
    match (marks.next()?, marks.next()) {
        (' ', Some('-')) => None,
        ('\\', _) => Some(line.to_owned()),
        (mark, Some(_)) => Some(format!("{mark}{}", marks.as_str())),
        _ => Some(line.to_owned()),
    }
}

fn read(patch: &str) -> Vec<Patch> {
    let mut files: Vec<Patch> = Vec::new();
    let (mut merging, mut in_text) = (false, false);
    for line in patch.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        let merged = bare.strip_prefix("diff --cc ").or_else(|| bare.strip_prefix("diff --combined "));
        if merged.is_some() || bare.starts_with("diff --git ") {
            (merging, in_text) = (merged.is_some(), false);
            let path = merged.map(unquote).or_else(|| named_twice(&bare["diff --git ".len()..])).unwrap_or_default();
            files.push(Patch { path, from: None, mark: if merging { '!' } else { 'M' }, added: 0, removed: 0, binary: false, text: line.to_owned() });
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if !in_text && !bare.starts_with("@@") {
            file.text.push_str(line);
            if bare.starts_with("new file mode ") { file.mark = 'A' }
            else if bare.starts_with("deleted file mode ") { file.mark = 'D' }
            else if bare.starts_with("Binary files ") || bare == "GIT binary patch" { file.binary = true }
            else if let Some(from) = bare.strip_prefix("rename from ") { (file.mark, file.from) = ('R', Some(unquote(from))) }
            else if let Some(from) = bare.strip_prefix("copy from ") { (file.mark, file.from) = ('C', Some(unquote(from))) }
            else if let Some(to) = bare.strip_prefix("rename to ").or_else(|| bare.strip_prefix("copy to ")) { file.path = unquote(to) }
            else if let Some(path) = bare.strip_prefix("--- ").or_else(|| bare.strip_prefix("+++ ")).and_then(side) { file.path = path }
            continue;
        }
        // Git also lists unmerged paths between the files.
        if !bare.starts_with(['@', ' ', '+', '-', '\\']) { continue }
        in_text = true;
        let line = if merging { against_first_side(line) } else { Some(line.to_owned()) };
        let Some(line) = line else { continue };
        file.added += usize::from(line.starts_with('+'));
        file.removed += usize::from(line.starts_with('-'));
        file.text.push_str(&line);
    }
    files.retain(|file| !file.path.is_empty());
    files
}

fn state(mark: char, locale: TuiLocale) -> (&'static str, &'static str) {
    let (tone, words) = match mark {
        'A' => ("added", ["Added", "已新增", "已新增", "追加", "추가됨", "Hinzugefügt", "Añadido", "Ajouté", "Добавлен", "Adicionado", "تمت الإضافة", "Aggiunto", "जोड़ा गया", "Ditambahkan"]),
        'D' => ("deleted", ["Deleted", "已删除", "已刪除", "削除", "삭제됨", "Gelöscht", "Eliminado", "Supprimé", "Удалён", "Excluído", "تم الحذف", "Eliminato", "हटाया गया", "Dihapus"]),
        'R' => ("renamed", ["Renamed", "已重命名", "已重新命名", "名前変更", "이름 변경됨", "Umbenannt", "Renombrado", "Renommé", "Переименован", "Renomeado", "تمت إعادة التسمية", "Rinominato", "नाम बदला गया", "Nama diubah"]),
        'C' => ("renamed", ["Copied", "已复制", "已複製", "コピー", "복사됨", "Kopiert", "Copiado", "Copié", "Скопирован", "Copiado", "تم النسخ", "Copiato", "कॉपी किया गया", "Disalin"]),
        'U' => ("added", ["Untracked", "未跟踪", "未追蹤", "未追跡", "추적 안 됨", "Unverfolgt", "Sin seguimiento", "Non suivi", "Неотслеживаемый", "Não rastreado", "غير متتبّع", "Non tracciato", "अनट्रैक्ड", "Tidak dilacak"]),
        '!' => ("conflicted", ["Conflict", "冲突", "衝突", "競合", "충돌", "Konflikt", "En conflicto", "En conflit", "Конфликт", "Conflito", "تعارض", "Conflitto", "विरोध", "Konflik"]),
        _ => ("modified", ["Modified", "已修改", "已修改", "変更", "수정됨", "Geändert", "Modificado", "Modifié", "Изменён", "Modificado", "معدّل", "Modificato", "संशोधित", "Diubah"]),
    };
    (tone, locale.pick(words))
}

fn row(group: &str, path: &str, mark: char, patch: Option<&Patch>, locale: TuiLocale) -> Value {
    let (tone, state) = state(mark, locale);
    let (folder, name) = path.trim_end_matches('/').rsplit_once('/').unwrap_or(("", path.trim_end_matches('/')));
    let has_text = patch.is_some_and(|patch| patch.added + patch.removed > 0);
    let note = (!has_text).then(|| locale.pick(match patch {
        Some(patch) if patch.binary => [
            "This is a binary file. There is no text to show.", "这是二进制文件，没有可显示的文字。", "這是二進位檔案，沒有可顯示的文字。",
            "バイナリファイルのため、表示できるテキストはありません。", "바이너리 파일이라 표시할 텍스트가 없습니다.",
            "Dies ist eine Binärdatei. Es gibt keinen Text zum Anzeigen.", "Es un archivo binario. No hay texto que mostrar.",
            "Ce fichier est binaire. Il n’y a pas de texte à afficher.", "Это двоичный файл, текста для показа нет.", "Este é um arquivo binário. Não há texto para exibir.", "هذا ملف ثنائي. لا يوجد نص لعرضه.", "Questo è un file binario. Non c'è testo da mostrare.", "यह एक बाइनरी फ़ाइल है। दिखाने के लिए कोई टेक्स्ट नहीं है।", "Ini adalah file biner. Tidak ada teks yang dapat ditampilkan."],
        Some(patch) if patch.from.is_some() => [
            "Only the name or the place changed.", "只改了名称或位置。", "只改了名稱或位置。", "名前または場所だけが変わりました。", "이름이나 위치만 바뀌었습니다.",
            "Nur der Name oder der Ort hat sich geändert.", "Solo cambió el nombre o la ubicación.", "Seul le nom ou l’emplacement a changé.", "Изменилось только имя или расположение.", "Apenas o nome ou o local foi alterado.", "تغيّر الاسم أو المكان فقط.", "È cambiato solo il nome o il luogo.", "केवल नाम या स्थान बदला है।", "Hanya nama atau tempat yang berubah."],
        Some(patch) if patch.mark == 'A' => [
            "The new file is empty.", "新文件是空的。", "新檔案是空的。", "新しいファイルは空です。", "새 파일이 비어 있습니다.",
            "Die neue Datei ist leer.", "El archivo nuevo está vacío.", "Le nouveau fichier est vide.", "Новый файл пуст.", "O novo arquivo está vazio.", "الملف الجديد فارغ.", "Il nuovo file è vuoto.", "नई फ़ाइल खाली है।", "File baru kosong."],
        Some(_) => [
            "The text did not change.", "文字内容没有变化。", "文字內容沒有變化。", "テキストの変更はありません。", "텍스트는 바뀌지 않았습니다.",
            "Der Text hat sich nicht geändert.", "El texto no cambió.", "Le texte n’a pas changé.", "Текст не изменился.", "O texto não foi alterado.", "لم يتغير النص.", "Il testo non è cambiato.", "टेक्स्ट में कोई बदलाव नहीं हुआ।", "Teks tidak berubah."],
        // Git lists each new file. Only a folder with a repository of its own stays a folder.
        None if path.ends_with('/') => [
            "This folder is a Git repository of its own.", "这个文件夹是一个独立的 Git 仓库。", "這個資料夾是一個獨立的 Git 儲存庫。", "このフォルダーは独立した Git リポジトリです。",
            "이 폴더는 별도의 Git 저장소입니다.", "Dieser Ordner ist ein eigenes Git-Repository.", "Esta carpeta es un repositorio Git independiente.",
            "Ce dossier est un dépôt Git à part entière.", "Эта папка — отдельный репозиторий Git.", "Esta pasta é um repositório Git próprio.", "هذا المجلد مستودع Git مستقل بذاته.", "Questa cartella è un repository Git indipendente.", "यह फ़ोल्डर अपने आप में एक अलग Git रिपॉज़िटरी है।", "Folder ini adalah repositori Git tersendiri."],
        None => [
            "Too much to show here.", "内容太多，这里没有显示。", "內容太多，這裡沒有顯示。", "量が多いため、ここには表示していません。", "내용이 많아 여기에 표시하지 않았습니다.",
            "Zu umfangreich, um es hier anzuzeigen.", "Es demasiado para mostrarlo aquí.", "Trop volumineux pour être affiché ici.", "Слишком много, чтобы показать здесь.", "Conteúdo grande demais para exibir aqui.", "المحتوى أكبر من أن يُعرض هنا.", "Troppo contenuto da mostrare qui.", "यहाँ दिखाने के लिए बहुत अधिक है।", "Terlalu banyak untuk ditampilkan di sini."],
    }));
    json!({
        "id": format!("{group}:{path}"), "path": path, "name": name, "folder": folder, "from": patch.and_then(|patch| patch.from.as_deref()),
        "mark": mark.to_string(), "tone": tone, "state": state, "note": note,
        "added": patch.map_or(0, |patch| patch.added), "removed": patch.map_or(0, |patch| patch.removed),
        "patch": patch.map_or("", |patch| &patch.text),
    })
}

/// The files of one patch, in Git's order. `status` names every changed file, one per line, also
/// those that a long patch leaves out and those of a copy that Git does not know.
pub(crate) fn files_with_status(patch: &str, status: &str, locale: TuiLocale) -> Vec<Value> {
    let parsed = read(patch);
    let mut seen: std::collections::HashSet<String> = parsed.iter().map(|file| file.path.clone()).collect();
    let mut out: Vec<Value> = parsed.iter().map(|file| row("file", &file.path, file.mark, Some(file), locale)).collect();
    for (state, names) in status.lines().filter_map(|line| line.trim().split_once(char::is_whitespace)) {
        let path = unquote(names.rsplit('\t').next().unwrap_or(names).trim());
        if path.is_empty() || !seen.insert(path.clone()) { continue; }
        out.push(row("file", &path, state.chars().next().unwrap_or('M'), None, locale));
    }
    out
}

/// A workspace's open changes in groups, conflicts first. `status` is Git's inventory: a path
/// with its state in the index and in the folder.
pub(crate) fn workspace(status: &[Value], staged: &str, unstaged: &str, locale: TuiLocale) -> Value {
    let (staged, unstaged) = (read(staged), read(unstaged));
    let by_path = |files: &'_ [Patch]| files.iter().enumerate().map(|(at, file)| (file.path.clone(), at)).collect::<HashMap<_, _>>();
    let (staged_at, unstaged_at) = (by_path(&staged), by_path(&unstaged));
    let mut seen = std::collections::HashSet::new();
    let mut groups: [(&str, [&str; 14], Vec<Value>); 4] = [
        ("conflicted", ["Conflicts", "冲突", "衝突", "競合", "충돌", "Konflikte", "En conflicto", "En conflit", "Конфликты", "Conflitos", "التعارضات", "Conflitti", "टकराव", "Konflik"], vec![]),
        ("staged", ["Staged", "已暂存", "已暫存", "ステージ済み", "스테이징됨", "Vorgemerkt", "Preparados", "Indexés", "Подготовленные", "Preparado", "مجهّز", "Preparato", "स्टेज किया गया", "Di-stage"], vec![]),
        ("unstaged", ["Unstaged", "未暂存", "未暫存", "未ステージ", "스테이징 안 됨", "Nicht vorgemerkt", "Sin preparar", "Non indexés", "Неподготовленные", "Não preparado", "غير مُعدّ", "Non in stage", "अनस्टेज्ड", "Belum di-stage"], vec![]),
        ("untracked", ["Untracked", "未跟踪", "未追蹤", "未追跡", "추적 안 됨", "Unverfolgt", "Sin seguimiento", "Non suivis", "Неотслеживаемые", "Não rastreado", "غير متتبّع", "Non tracciato", "अनट्रैक्ड", "Tidak dilacak"], vec![]),
    ];
    let mut put = |group: usize, path: &str, mark: char, patch: Option<&Patch>| {
        let name = groups[group].0;
        if seen.insert((group, path.to_owned())) { groups[group].2.push(row(name, path, mark, patch, locale)); }
    };
    let mut covered = std::collections::HashSet::new();
    for entry in status {
        let mark = |key: &str| entry[key].as_str().and_then(|s| s.chars().next()).filter(|mark| !matches!(mark, ' ' | '.'));
        let (Some(path), index, folder) = (entry["path"].as_str(), mark("index_status"), mark("worktree_status")) else { continue };
        let (in_index, in_folder) = (staged_at.get(path).map(|at| &staged[*at]), unstaged_at.get(path).map(|at| &unstaged[*at]));
        covered.insert(path);
        if index == Some('?') {
            put(3, path, 'U', in_folder);
        } else if index == Some('U') || folder == Some('U') || matches!((index, folder), (Some('A'), Some('A')) | (Some('D'), Some('D'))) {
            put(0, path, '!', in_folder);
        } else {
            if let Some(mark) = index { put(1, path, mark, in_index); }
            if let Some(mark) = folder.or(index.is_none().then_some('M')) { put(2, path, mark, in_folder); }
        }
    }
    // A cut inventory can miss a file that the patches still name.
    for (group, patches) in [(1, &staged), (2, &unstaged)] {
        for patch in patches.iter().filter(|patch| !covered.contains(patch.path.as_str())) { put(group, &patch.path, patch.mark, Some(patch)); }
    }
    let rows = || groups.iter().flat_map(|group| &group.2);
    let count = rows().filter_map(|row| row["path"].as_str()).collect::<std::collections::HashSet<_>>().len();
    let sum = |key: &str| rows().filter_map(|row| row[key].as_u64()).sum::<u64>();
    json!({
        "count": count, "added": sum("added"), "removed": sum("removed"),
        "summary": locale.pick(["Files changed: {}", "{} 个变更文件", "{} 個變更檔案", "{} 件の変更ファイル", "변경된 파일 {}개",
            "Geänderte Dateien: {}", "Archivos modificados: {}", "Fichiers modifiés : {}", "Изменено файлов: {}", "Arquivos alterados: {}", "الملفات المعدّلة: {}", "File modificati: {}", "बदली गई फ़ाइलें: {}", "File yang diubah: {}"]).replace("{}", &count.to_string()),
        "groups": groups.iter().filter(|group| !group.2.is_empty())
            .map(|(id, label, files)| json!({"id": id, "label": locale.pick(*label), "files": files})).collect::<Vec<_>>(),
    })
}
