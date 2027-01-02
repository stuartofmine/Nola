// SPDX-License-Identifier: AGPL-3.0-only
//! Prints a result. Programs read JSON from a pipe or ask for it with
//! `--json`. A person at a terminal gets the same facts laid out to be read.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value};

use crate::tui::{i18n::TuiLocale, strip_untrusted_terminal_escapes};

static JSON: AtomicBool = AtomicBool::new(false);

/// The whole command line asked for JSON.
pub(super) fn use_json() { JSON.store(true, Ordering::Relaxed); }

pub(super) fn print_value(value: &impl serde::Serialize) {
    let json = JSON.load(Ordering::Relaxed) || !std::io::stdout().is_terminal() || std::env::args().any(|arg| arg == "--json");
    if json { println!("{}", serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())); }
    else { print!("{}", readable(&serde_json::to_value(value).unwrap_or_default(), TuiLocale::detect(), std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))); }
}

struct Page { locale: TuiLocale, color: bool, now_ms: i64, out: String }

fn readable(value: &Value, locale: TuiLocale, color: bool) -> String {
    let mut page = Page { locale, color, now_ms: nola_types::now_ms(), out: String::new() };
    // `{"records": […]}` only names the list.
    let value = match value.as_object() { Some(map) if map.len() == 1 => map.values().next().filter(|v| v.is_array()).unwrap_or(value), _ => value };
    match value {
        Value::Object(map) => page.fields(map, 0, None),
        Value::Array(items) if items.iter().any(Value::is_object) => page.list(items, 0),
        Value::Array(items) if !items.is_empty() => for item in items { page.out.push_str(&format!("{}\n", plain(item))); },
        Value::Array(_) | Value::Null => page.out.push_str(locale.pick([
            "Nothing here yet.\n", "这里还没有内容。\n", "這裡還沒有內容。\n", "まだ何もありません。\n", "아직 아무것도 없습니다.\n",
            "Hier ist noch nichts.\n", "Aún no hay nada.\n", "Rien pour l’instant.\n", "Пока ничего нет.\n", "Nada aqui ainda.\n", "لا يوجد شيء هنا بعد.\n", "Ancora niente qui.\n", "यहाँ अभी तक कुछ नहीं है।\n", "Belum ada apa pun di sini.\n",
        ])),
        other => page.out.push_str(&format!("{}\n", plain(other))),
    }
    page.out
}

fn plain(value: &Value) -> String { value.as_str().map_or_else(|| value.to_string(), |text| strip_untrusted_terminal_escapes(text).into_owned()) }

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.values().all(is_empty),
        _ => false,
    }
}

/// `updatedAtMs` and `updated_at_ms` both read `updated at ms`.
fn words(key: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in key.chars() {
        if c.is_uppercase() && lower { out.push(' '); }
        lower = c.is_lowercase() || c.is_ascii_digit();
        if c == '_' || c == '-' { out.push(' '); } else { out.extend(c.to_lowercase()); }
    }
    out
}

const TITLES: &[&str] = &["title", "displayName", "display_name", "name", "summary", "label", "id"];

impl Page {
    fn style(&self, code: &str, text: &str) -> String { if self.color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() } }

    fn list(&mut self, items: &[Value], indent: usize) {
        for (i, item) in items.iter().enumerate() {
            let Some(map) = item.as_object() else { self.out.push_str(&format!("{}{}\n", " ".repeat(indent), plain(item))); continue };
            if i > 0 && indent == 0 { self.out.push('\n'); }
            let title = TITLES.iter().find(|key| map.get(**key).is_some_and(|v| v.is_string() && !is_empty(v))).copied();
            if let Some(title) = title {
                let line = self.style("1", &plain(&map[title]).replace('\n', " "));
                self.out.push_str(&format!("{}{} {line}\n", " ".repeat(indent), self.style("36", "●")));
            }
            self.fields(map, indent + 2, title);
        }
    }

    fn fields(&mut self, map: &Map<String, Value>, indent: usize, title: Option<&str>) {
        let mut shown: Vec<_> = map.iter().filter(|(key, value)| Some(key.as_str()) != title && !is_empty(value)).collect();
        // Some results carry a field in both spellings.
        let mut names = std::collections::HashSet::new();
        shown.retain(|(key, _)| names.insert(words(key)));
        let nested = |value: &Value| value.is_object() || value.as_array().is_some_and(|items| items.iter().any(Value::is_object));
        let column = shown.iter().filter(|(_, value)| !nested(value)).map(|(key, _)| words(key).len()).max().unwrap_or(0).min(28);
        let pad = " ".repeat(indent);
        for (key, value) in shown {
            let name = words(key);
            if !nested(value) {
                let text = self.value(key, value).replace('\n', &format!("\n{pad}{}", " ".repeat(column + 2)));
                self.out.push_str(&format!("{pad}{}{}  {text}\n", self.style("2", &name), " ".repeat(column.saturating_sub(name.len()))));
                continue;
            }
            self.out.push_str(&format!("{pad}{}\n", self.style("2", &name)));
            match value {
                Value::Object(map) => self.fields(map, indent + 2, None),
                Value::Array(items) => self.list(items, indent + 2),
                _ => {}
            }
        }
    }

    fn value(&self, key: &str, value: &Value) -> String {
        let time = if key.ends_with("_at") || key.ends_with("At") {
            value.as_str().and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok()).map(|at| at.timestamp_millis())
        } else if key.ends_with("_at_ms") || key.ends_with("AtMs") { value.as_i64().filter(|ms| *ms > 0) } else { None };
        match value {
            _ if time.is_some_and(|at| at <= self.now_ms) => crate::tui::format_relative_time(time.unwrap_or_default(), self.now_ms, self.locale),
            Value::Bool(true) => self.style("32", "✓"),
            Value::Bool(false) => self.style("2", "✗"),
            Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
            _ => plain(value),
        }
    }
}

/// Whether a person reads this output.
fn on_terminal() -> bool { !JSON.load(Ordering::Relaxed) && std::io::stdout().is_terminal() }

/// A pipe has no edge to wrap at.
fn columns() -> usize { if on_terminal() { crossterm::terminal::size().map_or(80, |(columns, _)| usize::from(columns)) } else { usize::MAX } }

/// Whether the result goes to a program, as JSON.
pub(super) fn for_programs() -> bool { !on_terminal() }

/// The result of each check, with a mark that does not depend on color.
pub(super) fn checks(rows: &[(&'static str, &'static str, String)]) {
    let width = rows.iter().map(|(name, ..)| crate::tui::str_display_width(say(name))).max().unwrap_or(0);
    for (name, state, detail) in rows {
        let mark = match *state { "ok" => style("32", "✓"), "warn" => style("33", "!"), _ => style("31", "✗") };
        let name = say(name);
        let gap = " ".repeat(width.saturating_sub(crate::tui::str_display_width(name)));
        let detail = strip_untrusted_terminal_escapes(detail).replace('\n', &format!("\n{}", " ".repeat(width + 4)));
        println!("{mark} {}{gap}  {detail}", style("2", name));
    }
}

/// The name or description of a built-in record in the language of the reader.
pub(super) fn localized(record: &Value, field: &str) -> String {
    let own = record["localized"][field][TuiLocale::detect().code()].as_str().filter(|_| on_terminal());
    own.map_or_else(|| text(&record[field], ""), str::to_owned)
}

fn style(code: &str, text: &str) -> String {
    let color = on_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    if color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
}

/// In the language of the person at the terminal. A pipe keeps the English
/// words that scripts already read.
pub(super) fn say(text: &'static str) -> &'static str { if on_terminal() { translate(text) } else { text } }

pub(super) fn translate(text: &'static str) -> &'static str {
    let row = WORDS.iter().find(|row| row[0] == text);
    debug_assert!(row.is_some(), "no translation of {text:?}");
    row.map_or(text, |row| TuiLocale::detect().pick(*row))
}

pub(super) fn say_with(text: &'static str, values: &[(&str, &str)]) -> String {
    values.iter().fold(say(text).to_owned(), |out, (name, value)| out.replace(name, &strip_untrusted_terminal_escapes(value)))
}

pub(super) fn heading(text: &'static str) { println!("{}", style("1", say(text))); }

/// One fact on each line, with the values in one column.
pub(super) fn facts(rows: &[(&'static str, String)]) {
    let width = rows.iter().map(|(name, _)| crate::tui::str_display_width(say(name))).max().unwrap_or(0);
    for (name, value) in rows.iter().filter(|(_, value)| !value.is_empty()) {
        let name = say(name);
        let gap = " ".repeat(width.saturating_sub(crate::tui::str_display_width(name)));
        let value = strip_untrusted_terminal_escapes(value).replace('\n', &format!("\n{}", " ".repeat(width + 2)));
        println!("{}{gap}  {value}", style("2", name));
    }
}

/// Columns as wide as their content. The first is what other commands ask for.
pub(super) fn table(head: &[&'static str], rows: &[Vec<String>]) {
    let width = crate::tui::str_display_width;
    let head: Vec<&str> = head.iter().map(|name| say(name)).collect();
    let rows: Vec<Vec<String>> = rows.iter().map(|row| row.iter().map(|cell| strip_untrusted_terminal_escapes(cell).replace('\n', " ")).collect()).collect();
    let widths: Vec<usize> = head.iter().enumerate().map(|(i, name)| {
        rows.iter().filter_map(|row| row.get(i)).map(|cell| width(cell)).max().unwrap_or(0).max(width(name))
    }).collect();
    // On a terminal, a long last column goes on below itself.
    let before: usize = widths.iter().rev().skip(1).map(|width| width + 2).sum();
    let room = columns().saturating_sub(before);
    let line = |cells: Vec<(&str, &str)>| {
        let last = cells.len().saturating_sub(1);
        let mut text = String::new();
        for (i, (code, cell)) in cells.iter().enumerate() {
            let parts = if i == last && room >= 24 { crate::tui::wrap_modal_words(cell, room) } else { vec![(*cell).to_owned()] };
            text.push_str(&parts.iter().map(|part| if code.is_empty() { part.clone() } else { style(code, part) })
                .collect::<Vec<_>>().join(&format!("\n{}", " ".repeat(before))));
            if i != last { text.push_str(&" ".repeat(widths[i].saturating_sub(width(cell)) + 2)); }
        }
        println!("{text}");
    };
    line(head.iter().map(|name| ("1", *name)).collect());
    for row in &rows { line(row.iter().enumerate().map(|(i, cell)| (if i == 0 { "36" } else { "" }, cell.as_str())).collect()); }
}

/// A command to run elsewhere, on lines of its own so it can be copied.
pub(super) fn command_for(system: &str, command: &str) { println!("\n{}\n  {command}", style("1", system)); }

pub(super) fn text(value: &Value, missing: &str) -> String { value.as_str().unwrap_or(missing).to_owned() }

const WORDS: &[[&str; 14]] = &[
    ["UPDATED", "更新", "更新", "更新", "수정", "GEÄNDERT", "CAMBIO", "MODIFIÉ", "ИЗМЕНЁН", "ATUALIZADA", "محدّث", "AGGIORNATA", "अपडेट किया गया", "DIPERBARUI"],
    ["MSGS", "消息", "訊息", "件数", "메시지", "NACHR.", "MSJS", "MSGS", "СООБЩ.", "MSGS", "الرسائل", "MSG", "संदेश", "PESAN"],
    ["WORKSPACE", "目录", "目錄", "フォルダー", "폴더", "ORDNER", "CARPETA", "DOSSIER", "ПАПКА", "WORKSPACE", "مساحة العمل", "WORKSPACE", "वर्कस्पेस", "WORKSPACE"],
    ["TITLE", "标题", "標題", "タイトル", "제목", "TITEL", "TÍTULO", "TITRE", "НАЗВАНИЕ", "TÍTULO", "العنوان", "TITOLO", "शीर्षक", "JUDUL"],
    ["CONTEXT", "上下文", "上下文", "コンテキスト", "컨텍스트", "KONTEXT", "CONTEXTO", "CONTEXTE", "КОНТЕКСТ", "CONTEXTO", "السياق", "CONTESTO", "संदर्भ", "KONTEKS"],
    ["CONNECTION", "连接", "連線", "接続", "연결", "VERBINDUNG", "CONEXIÓN", "CONNEXION", "ПОДКЛЮЧЕНИЕ", "CONEXÃO", "الاتصال", "CONNESSIONE", "कनेक्शन", "KONEKSI"],
    ["Default model: {model}", "默认模型：{model}", "預設模型：{model}", "既定のモデル：{model}", "기본 모델: {model}", "Standardmodell: {model}", "Modelo predeterminado: {model}", "Modèle par défaut : {model}", "Модель по умолчанию: {model}", "Modelo padrão: {model}", "النموذج الافتراضي: {model}", "Modello predefinito: {model}", "डिफ़ॉल्ट मॉडल: {model}", "Model bawaan: {model}"],
    ["No models yet. Connect one with: nola config", "还没有模型。可用此命令连接：nola config", "還沒有模型。可用此命令連線：nola config", "モデルはまだありません。接続するコマンド：nola config", "아직 모델이 없습니다. 연결하려면: nola config", "Noch keine Modelle. Verbinden mit: nola config", "Aún no hay modelos. Conecta uno con: nola config", "Aucun modèle pour l’instant. Connectez-en un avec : nola config", "Моделей пока нет. Подключить: nola config", "Ainda não há modelos. Conecte um com: nola config", "لا توجد نماذج بعد. اربط نموذجًا عبر: nola config", "Ancora nessun modello. Collegane uno con: nola config", "अभी कोई मॉडल नहीं है। जोड़ने के लिए: nola config", "Belum ada model. Hubungkan dengan: nola config"],
    ["STATE", "状态", "狀態", "状態", "상태", "STATUS", "ESTADO", "ÉTAT", "СОСТОЯНИЕ", "ESTADO", "الحالة", "STATO", "स्थिति", "STATUS"],
    ["connected", "已连接", "已連線", "接続済み", "연결됨", "verbunden", "conectado", "connecté", "подключено", "conectado", "متصل", "connesso", "कनेक्टेड", "terhubung"],
    ["needs sign-in", "需要登录", "需要登入", "サインインが必要", "로그인 필요", "Anmeldung nötig", "requiere iniciar sesión", "connexion requise", "нужен вход", "precisa de login", "يلزم تسجيل الدخول", "accesso richiesto", "साइन-इन ज़रूरी", "perlu masuk"],
    ["unavailable", "不可用", "無法使用", "利用不可", "사용할 수 없음", "nicht verfügbar", "no disponible", "indisponible", "недоступно", "indisponível", "غير متاح", "non disponibile", "अनुपलब्ध", "tidak tersedia"],
    ["not checked yet", "尚未检查", "尚未檢查", "未確認", "아직 확인 안 됨", "noch nicht geprüft", "sin comprobar", "pas encore vérifié", "ещё не проверено", "ainda não verificado", "لم يُفحص بعد", "non ancora verificato", "अभी जाँचा नहीं गया", "belum diperiksa"],
    ["Connected. Tools: {count}.", "已连接，工具：{count} 个。", "已連線，工具：{count} 個。", "接続しました。ツール: {count}。", "연결됨. 도구: {count}개.", "Verbunden. Werkzeuge: {count}.", "Conectado. Herramientas: {count}.", "Connecté. Outils : {count}.", "Подключено. Инструментов: {count}.", "Conectado. Ferramentas: {count}.", "متصل. الأدوات: {count}.", "Connesso. Strumenti: {count}.", "कनेक्टेड। टूल: {count}।", "Terhubung. Alat: {count}."],
    ["This server needs a sign-in: nola mcp login {id}", "此服务需要登录：nola mcp login {id}", "此服務需要登入：nola mcp login {id}", "このサーバーはサインインが必要です: nola mcp login {id}", "이 서버는 로그인이 필요합니다: nola mcp login {id}", "Dieser Server braucht eine Anmeldung: nola mcp login {id}", "Este servidor requiere iniciar sesión: nola mcp login {id}", "Ce serveur demande une connexion : nola mcp login {id}", "Этому серверу нужен вход: nola mcp login {id}", "Este servidor precisa de login: nola mcp login {id}", "يحتاج هذا الخادم إلى تسجيل الدخول: nola mcp login {id}", "Questo server richiede l’accesso: nola mcp login {id}", "इस सर्वर के लिए साइन-इन ज़रूरी है: nola mcp login {id}", "Server ini perlu masuk: nola mcp login {id}"],
    ["Signed out of {id}.", "已退出 {id}。", "已登出 {id}。", "{id} からサインアウトしました。", "{id}에서 로그아웃했습니다.", "Von {id} abgemeldet.", "Sesión cerrada en {id}.", "Déconnecté de {id}.", "Выход из {id} выполнен.", "Desconectado de {id}.", "تم تسجيل الخروج من {id}.", "Disconnesso da {id}.", "{id} से साइन आउट किया गया।", "Keluar dari {id}."],
    ["This computer no longer uses an official account.", "这台电脑不再使用官方账号。", "這台電腦不再使用官方帳號。", "このパソコンは公式アカウントを使わなくなりました。", "이 컴퓨터는 더 이상 공식 계정을 사용하지 않습니다.", "Dieser Computer nutzt kein offizielles Konto mehr.", "Este equipo ya no usa una cuenta oficial.", "Cet ordinateur n’utilise plus de compte officiel.", "Этот компьютер больше не использует официальный аккаунт.", "Este computador não usa mais uma conta oficial.", "لم يعد هذا الكمبيوتر يستخدم حسابًا رسميًا.", "Questo computer non usa più un account ufficiale.", "यह कंप्यूटर अब आधिकारिक खाता इस्तेमाल नहीं करता।", "Komputer ini tidak lagi memakai akun resmi."],
    ["Linked to {account}.", "已关联 {account}。", "已連結 {account}。", "{account} と連携しました。", "{account}에 연결했습니다.", "Mit {account} verknüpft.", "Vinculado a {account}.", "Associé à {account}.", "Привязано к {account}.", "Vinculado a {account}.", "تم الربط بـ {account}.", "Collegato a {account}.", "{account} से लिंक किया गया।", "Terhubung ke {account}."],
    ["If the browser is on another computer, paste the address where it ends here:", "如果浏览器在另一台电脑上，请把它最后停留的地址粘贴到这里：", "如果瀏覽器在另一台電腦上，請把它最後停留的網址貼到這裡：", "ブラウザが別のパソコンにある場合は、最後に表示されたアドレスをここに貼り付けてください:", "브라우저가 다른 컴퓨터에 있다면 마지막에 열린 주소를 여기에 붙여 넣으세요:", "Läuft der Browser auf einem anderen Computer, füge hier die Adresse ein, bei der er endet:", "Si el navegador está en otro equipo, pega aquí la dirección en la que termina:", "Si le navigateur est sur un autre ordinateur, collez ici l’adresse où il s’arrête :", "Если браузер на другом компьютере, вставьте сюда адрес, на котором он остановился:", "Se o navegador estiver em outro computador, cole aqui o endereço em que ele parar:", "إذا كان المتصفح على كمبيوتر آخر، فألصق هنا العنوان الذي توقف عنده:", "Se il browser è su un altro computer, incolla qui l’indirizzo su cui si ferma:", "अगर ब्राउज़र किसी दूसरे कंप्यूटर पर है, तो जिस पते पर वह रुके उसे यहाँ पेस्ट करें:", "Jika peramban ada di komputer lain, tempel di sini alamat tempat peramban berhenti:"],
    ["Merged {name} into the workspace.", "已将 {name} 合并到工作区。", "已將 {name} 合併到工作區。", "{name} をワークスペースにマージしました。", "{name}을(를) 작업 공간에 병합했습니다.", "{name} in den Arbeitsbereich übernommen.", "{name} fusionado en el espacio de trabajo.", "{name} fusionné dans l’espace de travail.", "{name}: изменения внесены в рабочую область.", "{name} mesclado ao espaço de trabalho.", "تم دمج {name} في مساحة العمل.", "{name} unito nello spazio di lavoro.", "{name} को कार्यक्षेत्र में मर्ज किया गया।", "{name} digabung ke ruang kerja."],
    ["Discarded {name}.", "已放弃 {name}。", "已放棄 {name}。", "{name} を破棄しました。", "{name}을(를) 버렸습니다.", "{name} verworfen.", "{name} descartado.", "{name} abandonné.", "{name}: изменения отброшены.", "{name} descartado.", "تم تجاهل {name}.", "{name} scartato.", "{name} को छोड़ा गया।", "{name} dibuang."],
    ["No MCP servers yet. Add one with: nola mcp add", "还没有 MCP 服务。可用此命令添加：nola mcp add", "還沒有 MCP 服務。可用此命令新增：nola mcp add", "MCP サーバーはまだありません。追加するには: nola mcp add", "아직 MCP 서버가 없습니다. 추가: nola mcp add", "Noch keine MCP-Server. Hinzufügen mit: nola mcp add", "Aún no hay servidores MCP. Añade uno con: nola mcp add", "Aucun serveur MCP. Ajoutez-en un avec : nola mcp add", "Серверов MCP пока нет. Добавить: nola mcp add", "Nenhum servidor MCP ainda. Adicione um com: nola mcp add", "لا توجد خوادم MCP بعد. أضف واحدًا باستخدام: nola mcp add", "Nessun server MCP ancora presente. Aggiungine uno con: nola mcp add", "अभी कोई MCP सर्वर नहीं है। इससे एक जोड़ें: nola mcp add", "Belum ada server MCP. Tambahkan satu dengan: nola mcp add"],
    ["ADDRESS", "地址", "位址", "アドレス", "주소", "ADRESSE", "DIRECCIÓN", "ADRESSE", "АДРЕС", "ENDEREÇO", "العنوان", "INDIRIZZO", "पता", "ALAMAT"],
    ["Added {id}. New messages can use its tools.", "已添加 {id}，新消息即可使用它的工具。", "已新增 {id}，新訊息即可使用它的工具。", "{id} を追加しました。次のメッセージからツールを使えます。", "{id}을(를) 추가했습니다. 새 메시지부터 도구를 쓸 수 있습니다.", "{id} hinzugefügt. Neue Nachrichten können die Werkzeuge nutzen.", "{id} añadido. Los mensajes nuevos pueden usar sus herramientas.", "{id} ajouté. Les nouveaux messages peuvent utiliser ses outils.", "{id} добавлен. Его инструменты доступны в новых сообщениях.", "{id} adicionado. Novas mensagens podem usar suas ferramentas.", "تمت إضافة {id}. يمكن للرسائل الجديدة استخدام أدواته.", "Aggiunto {id}. I nuovi messaggi possono usare i suoi strumenti.", "{id} जोड़ा गया। नए संदेश इसके टूल का उपयोग कर सकते हैं।", "{id} ditambahkan. Pesan baru dapat menggunakan alatnya."],
    ["Removed {id}.", "已移除 {id}。", "已移除 {id}。", "{id} を削除しました。", "{id}을(를) 제거했습니다.", "{id} entfernt.", "{id} eliminado.", "{id} supprimé.", "{id} удалён.", "{id} removido.", "تمت إزالة {id}.", "{id} rimosso.", "{id} हटा दिया गया।", "{id} dihapus."],
    ["Open this address to sign in:", "请打开此地址登录：", "請開啟此位址登入：", "次のアドレスを開いてサインインしてください:", "이 주소를 열어 로그인하세요:", "Zum Anmelden diese Adresse öffnen:", "Abre esta dirección para iniciar sesión:", "Ouvrez cette adresse pour vous connecter :", "Откройте этот адрес для входа:", "Abra este endereço para entrar:", "افتح هذا العنوان لتسجيل الدخول:", "Apri questo indirizzo per accedere:", "साइन इन करने के लिए यह पता खोलें:", "Buka alamat ini untuk masuk:"],
    ["Signed in to {id}.", "已登录 {id}。", "已登入 {id}。", "{id} にサインインしました。", "{id}에 로그인했습니다.", "Bei {id} angemeldet.", "Sesión iniciada en {id}.", "Connecté à {id}.", "Вход в {id} выполнен.", "Conectado em {id}.", "تم تسجيل الدخول إلى {id}.", "Accesso effettuato a {id}.", "{id} में साइन इन किया गया।", "Masuk ke {id}."],
    ["Version", "版本", "版本", "バージョン", "버전", "Version", "Versión", "Version", "Версия", "Versão", "الإصدار", "Versione", "संस्करण", "Versi"],
    ["Database", "数据库", "資料庫", "データベース", "데이터베이스", "Datenbank", "Base de datos", "Base de données", "База данных", "Banco de dados", "قاعدة البيانات", "Database", "डेटाबेस", "Basis data"],
    ["Model", "模型", "模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель", "Modelo", "النموذج", "Modello", "मॉडल", "Model"],
    ["Connection", "连接", "連線", "接続", "연결", "Verbindung", "Conexión", "Connexion", "Подключение", "Conexão", "الاتصال", "Connessione", "कनेक्शन", "Koneksi"],
    ["Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git"],
    ["MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP"],
    ["Instructions", "项目说明", "專案說明", "指示ファイル", "지침", "Anweisungen", "Instrucciones", "Instructions", "Инструкции", "Instruções", "التعليمات", "Istruzioni", "निर्देश", "Instruksi"],
    ["Sandbox", "沙盒", "沙盒", "サンドボックス", "샌드박스", "Sandbox", "Entorno aislado", "Bac à sable", "Песочница", "Sandbox", "بيئة معزولة", "Sandbox", "सैंडबॉक्स", "Sandbox"],
    ["not installed", "未安装", "未安裝", "未インストール", "설치되지 않음", "nicht installiert", "no instalado", "non installé", "не установлен", "não instalado", "غير مثبّت", "non installato", "इंस्टॉल नहीं है", "belum terpasang"],
    ["not a repository", "不是 Git 仓库", "不是 Git 儲存庫", "リポジトリではありません", "저장소가 아님", "kein Repository", "no es un repositorio", "pas un dépôt", "не репозиторий", "não é um repositório", "ليس مستودعًا", "non è un repository", "यह रिपॉजिटरी नहीं है", "bukan repositori"],
    ["none", "无", "無", "なし", "없음", "keine", "ninguna", "aucune", "нет", "nenhum", "لا شيء", "nessuno", "कोई नहीं", "tidak ada"],
    ["command not found", "找不到命令", "找不到命令", "コマンドが見つかりません", "명령을 찾을 수 없음", "Befehl nicht gefunden", "comando no encontrado", "commande introuvable", "команда не найдена", "comando não encontrado", "الأمر غير موجود", "comando non trovato", "कमांड नहीं मिला", "perintah tidak ditemukan"],
    ["{name} does not work here. Commands run without a sandbox.", "{name} 在此不可用，命令将不经沙盒运行。", "{name} 在此無法使用，命令將不經沙盒執行。", "{name} はここでは使えません。コマンドはサンドボックスなしで実行されます。", "여기서는 {name}을(를) 쓸 수 없습니다. 명령은 샌드박스 없이 실행됩니다.", "{name} funktioniert hier nicht. Befehle laufen ohne Sandbox.", "{name} no funciona aquí. Los comandos se ejecutan sin aislamiento.", "{name} ne fonctionne pas ici. Les commandes s’exécutent sans bac à sable.", "{name} здесь не работает. Команды выполняются без песочницы.", "{name} não funciona aqui. Os comandos são executados sem sandbox.", "{name} لا يعمل هنا. تُنفَّذ الأوامر بدون sandbox.", "{name} non funziona qui. I comandi vengono eseguiti senza sandbox.", "{name} यहाँ काम नहीं करता है। कमांड बिना sandbox के चलते हैं।", "{name} tidak berfungsi di sini. Perintah dijalankan tanpa sandbox."],
    ["Bots, experts and rooms", "Bot、专家与房间", "Bot、專家與房間", "Bot・エキスパート・ルーム", "봇, 전문가 및 룸", "Bots, Experten und Räume", "Bots, expertos y salas", "Bots, experts et salons", "Боты, эксперты и комнаты", "Bots, especialistas e salas", "الروبوتات والخبراء والغرف", "Bot, esperti e stanze", "Bot, विशेषज्ञ और रूम", "Bot, pakar, dan ruang"],
    ["Bots", "Bot", "Bot", "Bot", "봇", "Bots", "Bots", "Bots", "Боты", "Bots", "البوتات", "Bot", "Bots", "Bot"],
    ["Experts", "专家", "專家", "エキスパート", "전문가", "Experten", "Expertos", "Experts", "Эксперты", "Especialistas", "الخبراء", "Esperti", "विशेषज्ञ", "Pakar"],
    ["Rooms", "房间", "房間", "ルーム", "룸", "Räume", "Salas", "Salons", "Комнаты", "Salas", "الغرف", "Stanze", "रूम", "Ruang"],
    ["External agent runs", "外部智能体运行", "外部智慧體執行", "外部エージェントの実行", "외부 에이전트 실행", "Läufe externer Agenten", "Ejecuciones externas", "Exécutions externes", "Запуски внешних агентов", "Execuções de agente externo", "عمليات تشغيل الوكيل الخارجي", "Esecuzioni agente esterno", "बाहरी एजेंट रन", "Eksekusi agen eksternal"],
    ["Test computers online", "在线的验证电脑", "在線的驗證電腦", "オンラインの検証用 PC", "온라인 검증 컴퓨터", "Testcomputer online", "Equipos de prueba en línea", "Ordinateurs de test en ligne", "Компьютеры для проверки в сети", "Testar computadores online", "اختبار الأجهزة المتصلة بالإنترنت", "Test sui computer online", "ऑनलाइन कंप्यूटरों पर परीक्षण करें", "Uji komputer daring"],
    ["No bots yet. Create one on the Bots page of the app.", "还没有 Bot，可在应用的 Bot 页面创建。", "還沒有 Bot，可在應用程式的 Bot 頁面建立。", "Bot はまだありません。アプリの「Bot」ページで作成できます。", "아직 봇이 없습니다. 앱의 봇 페이지에서 만들 수 있습니다.", "Noch keine Bots. In der App unter „Bots“ anlegen.", "Aún no hay bots. Créalos en la página Bots de la aplicación.", "Aucun bot pour l’instant. Créez-en un sur la page Bots de l’application.", "Ботов пока нет. Создайте бота на странице «Боты» в приложении.", "Nenhum bot ainda. Crie um na página Bots do aplicativo.", "لا توجد بوتات بعد. أنشئ واحدًا في صفحة البوتات بالتطبيق.", "Nessun bot ancora presente. Creane uno nella pagina Bot dell'app.", "अभी कोई Bot नहीं हैं। ऐप के Bots पेज पर एक बनाएँ।", "Belum ada bot. Buat satu di halaman Bot di aplikasi."],
    ["No experts yet.", "还没有专家。", "還沒有專家。", "エキスパートはまだいません。", "아직 전문가가 없습니다.", "Noch keine Experten.", "Aún no hay expertos.", "Aucun expert pour l’instant.", "Экспертов пока нет.", "Ainda não há especialistas.", "لا يوجد خبراء بعد.", "Nessun esperto ancora.", "अभी तक कोई विशेषज्ञ नहीं है।", "Belum ada pakar."],
    ["No rooms yet.", "还没有房间。", "還沒有房間。", "ルームはまだありません。", "아직 룸이 없습니다.", "Noch keine Räume.", "Aún no hay salas.", "Aucun salon pour l’instant.", "Комнат пока нет.", "Ainda não há salas.", "لا توجد غرف بعد.", "Nessuna stanza ancora.", "अभी तक कोई रूम नहीं है।", "Belum ada ruang."],
    ["No runs of external agents yet.", "还没有外部智能体的运行记录。", "還沒有外部智慧體的執行記錄。", "外部エージェントの実行はまだありません。", "아직 외부 에이전트 실행이 없습니다.", "Noch keine Läufe externer Agenten.", "Aún no hay ejecuciones de agentes externos.", "Aucune exécution d’agent externe pour l’instant.", "Запусков внешних агентов пока нет.", "Ainda não há execuções de agentes externos.", "لا توجد عمليات تشغيل لوكلاء خارجيين بعد.", "Ancora nessuna esecuzione di agenti esterni.", "अभी तक बाहरी एजेंटों का कोई रन नहीं हुआ है।", "Belum ada eksekusi agen eksternal."],
    ["ID", "ID", "ID", "ID", "ID", "ID", "ID", "ID", "ID", "ID", "المعرّف", "ID", "ID", "ID"],
    ["NAME", "名称", "名稱", "名前", "이름", "NAME", "NOMBRE", "NOM", "НАЗВАНИЕ", "NOME", "الاسم", "NOME", "नाम", "NAMA"],
    ["MOBILE", "手机可用", "手機可用", "モバイル", "모바일", "MOBIL", "MÓVIL", "MOBILE", "МОБИЛЬНЫЙ", "MÓVEL", "جوال", "MOBILE", "मोबाइल", "SELULER"],
    ["BACKEND", "执行后端", "執行後端", "実行環境", "실행 환경", "BACKEND", "MOTOR", "MOTEUR", "ДВИЖОК", "BACKEND", "الواجهة الخلفية", "BACKEND", "BACKEND", "BACKEND"],
    ["MODEL", "模型", "模型", "モデル", "모델", "MODELL", "MODELO", "MODÈLE", "МОДЕЛЬ", "MODELO", "النموذج", "MODELLO", "मॉडल", "MODEL"],
    ["EXPERTS", "专家", "專家", "エキスパート", "전문가", "EXPERTEN", "EXPERTOS", "EXPERTS", "ЭКСПЕРТЫ", "ESPECIALISTAS", "الخبراء", "ESPERTI", "विशेषज्ञ", "PAKAR"],
    ["DESCRIPTION", "说明", "說明", "説明", "설명", "BESCHREIBUNG", "DESCRIPCIÓN", "DESCRIPTION", "ОПИСАНИЕ", "DESCRIÇÃO", "الوصف", "DESCRIZIONE", "विवरण", "DESKRIPSI"],
    ["STATUS", "状态", "狀態", "状態", "상태", "STATUS", "ESTADO", "ÉTAT", "СОСТОЯНИЕ", "STATUS", "الحالة", "STATO", "STATUS", "STATUS"],
    ["ACTIVE", "启用", "啟用", "有効", "활성", "AKTIV", "ACTIVO", "ACTIF", "АКТИВЕН", "ATIVO", "نشط", "ATTIVO", "सक्रिय", "AKTIF"],
    ["yes", "是", "是", "はい", "예", "ja", "sí", "oui", "да", "sim", "نعم", "sì", "हाँ", "ya"],
    ["no", "否", "否", "いいえ", "아니요", "nein", "no", "non", "нет", "não", "لا", "no", "नहीं", "tidak"],
    ["as in the chat", "跟随会话", "跟隨對話", "会話と同じ", "대화와 동일", "wie im Chat", "como en el chat", "comme le chat", "как в чате", "como no chat", "كما في المحادثة", "come nella chat", "चैट के अनुसार", "seperti di obrolan"],
    ["Room", "房间", "房間", "ルーム", "룸", "Raum", "Sala", "Salon", "Комната", "Sala", "غرفة", "Stanza", "रूम", "Ruang"],
    ["Name", "名称", "名稱", "名前", "이름", "Name", "Nombre", "Nom", "Название", "Nome", "الاسم", "Nome", "नाम", "Nama"],
    ["Revision", "版本", "版本", "リビジョン", "리비전", "Revision", "Revisión", "Révision", "Версия", "Revisão", "المراجعة", "Revisione", "संशोधन", "Revisi"],
    ["Created the room “{name}” ({id}).", "已创建房间“{name}”（{id}）。", "已建立房間「{name}」（{id}）。", "ルーム「{name}」（{id}）を作成しました。", "룸 “{name}”({id})을 만들었습니다.", "Raum „{name}“ ({id}) erstellt.", "Sala «{name}» ({id}) creada.", "Salon « {name} » ({id}) créé.", "Комната «{name}» ({id}) создана.", "Sala “{name}” ({id}) criada.", "تم إنشاء الغرفة «{name}» ({id}).", "Stanza «{name}» ({id}) creata.", "रूम “{name}” ({id}) बनाया गया।", "Ruang “{name}” ({id}) dibuat."],
    ["Work", "任务", "任務", "作業", "작업", "Aufgabe", "Tarea", "Tâche", "Задача", "Trabalho", "العمل", "Lavoro", "कार्य", "Kerja"],
    ["Branch", "分支", "分支", "ブランチ", "브랜치", "Branch", "Rama", "Branche", "Ветка", "Branch", "الفرع", "Branch", "ब्रांच", "Cabang"],
    ["No changes.", "没有更改。", "沒有變更。", "変更はありません。", "변경 사항이 없습니다.", "Keine Änderungen.", "No hay cambios.", "Aucune modification.", "Изменений нет.", "Nenhuma alteração.", "لا توجد تغييرات.", "Nessuna modifica.", "कोई बदलाव नहीं।", "Tidak ada perubahan."],
    ["Cancelled the run {id}.", "已取消运行 {id}。", "已取消執行 {id}。", "実行 {id} をキャンセルしました。", "실행 {id}을(를) 취소했습니다.", "Lauf {id} abgebrochen.", "Ejecución {id} cancelada.", "Exécution {id} annulée.", "Запуск {id} отменён.", "Execução {id} cancelada.", "تم إلغاء التشغيل {id}.", "Esecuzione {id} annullata.", "रन {id} रद्द कर दिया गया।", "Eksekusi {id} dibatalkan."],
    ["No test computers yet. Add one with: nola verify pair", "还没有验证电脑。可用此命令添加：nola verify pair", "還沒有驗證電腦。可用此命令新增：nola verify pair", "検証用 PC はまだありません。追加するには: nola verify pair", "아직 검증 컴퓨터가 없습니다. 추가하려면: nola verify pair", "Noch keine Testcomputer. Hinzufügen mit: nola verify pair", "Aún no hay equipos de prueba. Añade uno con: nola verify pair", "Aucun ordinateur de test. Pour en ajouter un : nola verify pair", "Компьютеров для проверки пока нет. Добавить: nola verify pair", "Ainda não há computadores de teste. Adicione um com: nola verify pair", "لا توجد أجهزة كمبيوتر اختبار بعد. أضف واحدًا باستخدام: nola verify pair", "Nessun computer di test ancora. Aggiungine uno con: nola verify pair", "अभी तक कोई टेस्ट कंप्यूटर नहीं है। इससे जोड़ें: nola verify pair", "Belum ada komputer uji. Tambahkan dengan: nola verify pair"],
    ["NODE", "电脑", "電腦", "PC", "컴퓨터", "COMPUTER", "EQUIPO", "ORDINATEUR", "КОМПЬЮТЕР", "NÓ", "العقدة", "NODO", "नोड", "NODE"],
    ["OS", "系统", "系統", "OS", "OS", "SYSTEM", "SISTEMA", "SYSTÈME", "ОС", "SO", "نظام التشغيل", "OS", "OS", "OS"],
    ["CAPS", "能力", "能力", "機能", "기능", "FÄHIGKEITEN", "CAPACIDADES", "CAPACITÉS", "ВОЗМОЖНОСТИ", "CAPS", "CAPS", "CAPS", "CAPS", "CAPS"],
    ["SLOTS", "占用", "使用量", "使用中", "사용 중", "BELEGT", "USO", "OCCUPATION", "ЗАНЯТО", "SLOTS", "المنافذ", "SLOT", "SLOTS", "SLOT"],
    ["online", "在线", "在線", "オンライン", "온라인", "online", "en línea", "en ligne", "в сети", "online", "متصل", "online", "ऑनलाइन", "online"],
    ["offline", "离线", "離線", "オフライン", "오프라인", "offline", "sin conexión", "hors ligne", "не в сети", "offline", "غير متصل", "offline", "ऑफ़लाइन", "offline"],
    ["No test runs yet.", "还没有验证记录。", "還沒有驗證記錄。", "検証の実行はまだありません。", "아직 검증 실행이 없습니다.", "Noch keine Testläufe.", "Aún no hay ejecuciones de prueba.", "Aucun test exécuté pour l’instant.", "Проверок пока не было.", "Ainda não há execuções de teste.", "لا توجد عمليات تشغيل اختبار بعد.", "Ancora nessuna esecuzione di test.", "अभी तक कोई टेस्ट रन नहीं हुआ है।", "Belum ada uji coba."],
    ["PHASE", "阶段", "階段", "段階", "단계", "PHASE", "FASE", "PHASE", "ЭТАП", "FASE", "المرحلة", "FASE", "चरण", "FASE"],
    ["EPOCH", "轮次", "輪次", "回", "회차", "RUNDE", "RONDA", "TOUR", "РАУНД", "ÉPOCA", "الحقبة", "EPOCA", "एपक", "EPOCH"],
    ["JOBS", "任务", "任務", "ジョブ", "작업", "AUFGABEN", "TAREAS", "TÂCHES", "ЗАДАЧИ", "TAREFAS", "المهام", "JOB", "जॉब्स", "TUGAS"],
    ["Run", "运行", "執行", "実行", "실행", "Lauf", "Ejecución", "Exécution", "Запуск", "Executar", "تشغيل", "Esegui", "चलाएँ", "Jalankan"],
    ["Phase", "阶段", "階段", "段階", "단계", "Phase", "Fase", "Phase", "Этап", "Fase", "المرحلة", "Fase", "चरण", "Fase"],
    ["Epoch", "轮次", "輪次", "回", "회차", "Runde", "Ronda", "Tour", "Раунд", "Época", "الحقبة", "Epoca", "एपक", "Epoch"],
    ["Snapshot", "快照", "快照", "スナップショット", "스냅샷", "Schnappschuss", "Instantánea", "Instantané", "Снимок", "Instantâneo", "لقطة", "Istantanea", "स्नैपशॉट", "Cuplikan"],
    ["JOB", "任务", "任務", "ジョブ", "작업", "AUFGABE", "TAREA", "TÂCHE", "ЗАДАЧА", "TAREFA", "مهمة", "JOB", "जॉब", "TUGAS"],
    ["TARGET", "目标", "目標", "対象", "대상", "ZIEL", "DESTINO", "CIBLE", "ЦЕЛЬ", "DESTINO", "الهدف", "DESTINAZIONE", "लक्ष्य", "TARGET"],
    ["EXIT", "退出码", "結束代碼", "終了コード", "종료 코드", "EXIT", "SALIDA", "SORTIE", "КОД", "SAIR", "خروج", "ESCI", "बाहर निकलें", "KELUAR"],
    ["Cancelled the test run {id}. Jobs stopped: {count}.", "已取消验证 {id}，停止了 {count} 个任务。", "已取消驗證 {id}，停止了 {count} 個任務。", "検証 {id} をキャンセルしました。停止したジョブ: {count}。", "검증 {id}을(를) 취소했습니다. 중지된 작업: {count}.", "Testlauf {id} abgebrochen. Gestoppte Aufgaben: {count}.", "Prueba {id} cancelada. Tareas detenidas: {count}.", "Test {id} annulé. Tâches arrêtées : {count}.", "Проверка {id} отменена. Остановлено задач: {count}.", "Execução de teste {id} cancelada. Tarefas interrompidas: {count}.", "تم إلغاء التشغيل التجريبي {id}. المهام المتوقفة: {count}.", "Esecuzione di test {id} annullata. Processi arrestati: {count}.", "टेस्ट रन {id} रद्द कर दिया गया। रोके गए जॉब्स: {count}।", "Uji coba {id} dibatalkan. Tugas dihentikan: {count}."],
    ["Run this on the other computer:", "在另一台电脑上运行：", "在另一台電腦上執行：", "別の PC で次を実行してください:", "다른 컴퓨터에서 실행하세요:", "Auf dem anderen Computer ausführen:", "Ejecuta esto en el otro equipo:", "Lancez ceci sur l’autre ordinateur :", "Выполните на другом компьютере:", "Execute isto no outro computador:", "شغّل هذا على الكمبيوتر الآخر:", "Esegui questo sull'altro computer:", "इसे दूसरे कंप्यूटर पर चलाएँ:", "Jalankan ini di komputer lain:"],
    ["Computer", "电脑", "電腦", "PC", "컴퓨터", "Computer", "Equipo", "Ordinateur", "Компьютер", "Computador", "الكمبيوتر", "Computer", "कंप्यूटर", "Komputer"],
    ["System", "系统", "系統", "OS", "OS", "System", "Sistema", "Système", "Система", "Sistema", "النظام", "Sistema", "सिस्टम", "Sistem"],
    ["Model from", "模型来源", "模型來源", "モデルの提供元", "모델 제공", "Modell von", "Modelo de", "Modèle de", "Источник модели", "Modelo de", "النموذج من", "Modello da", "मॉडल स्रोत", "Model dari"],
    ["Remote access", "远程访问", "遠端存取", "リモートアクセス", "원격 접속", "Fernzugriff", "Acceso remoto", "Accès à distance", "Удалённый доступ", "Acesso remoto", "الوصول عن بُعد", "Accesso remoto", "रिमोट एक्सेस", "Akses jarak jauh"],
    ["on", "已开启", "已開啟", "オン", "켜짐", "an", "activado", "activé", "включён", "ativado", "مفعّل", "attivo", "चालू", "aktif"],
    ["off", "已关闭", "已關閉", "オフ", "꺼짐", "aus", "desactivado", "désactivé", "выключен", "desativado", "متوقف", "disattivato", "बंद", "nonaktif"],
    ["App address", "应用地址", "應用程式位址", "アプリのアドレス", "앱 주소", "App-Adresse", "Dirección de la app", "Adresse de l’app", "Адрес приложения", "Endereço do app", "عنوان التطبيق", "Indirizzo dell'app", "ऐप पता", "Alamat aplikasi"],
    ["Relays", "中继", "中繼", "リレー", "릴레이", "Relays", "Relés", "Relais", "Ретрансляторы", "Retransmissores", "المرحّلات", "Relay", "रिले", "Relai"],
    ["Official account", "官方账号", "官方帳號", "公式アカウント", "공식 계정", "Offizielles Konto", "Cuenta oficial", "Compte officiel", "Официальный аккаунт", "Conta oficial", "الحساب الرسمي", "Account ufficiale", "आधिकारिक खाता", "Akun resmi"],
    ["Today relay traffic", "今日中继流量", "今日中繼流量", "本日のリレー通信量", "오늘 릴레이 트래픽", "Heutiger Relay-Datenverkehr", "Tráfico de relé hoy", "Trafic relais du jour", "Трафик ретранслятора за сегодня", "Tráfego de relé hoje", "حركة المرحّل اليوم", "Traffico relay di oggi", "आज का रिले ट्रैफ़िक", "Lalu lintas relai hari ini"],
    ["linked", "已关联", "已連結", "連携済み", "연결됨", "verknüpft", "vinculada", "associé", "привязан", "vinculada", "مرتبط", "collegato", "लिंक किया गया", "terhubung"],
    ["not linked", "未关联", "未連結", "未連携", "연결되지 않음", "nicht verknüpft", "no vinculada", "non associé", "не привязан", "não vinculada", "غير مرتبط", "non collegato", "लिंक नहीं है", "belum terhubung"],
    ["Paired devices", "已配对设备", "已配對裝置", "ペアリング済みデバイス", "페어링된 기기", "Gekoppelte Geräte", "Dispositivos vinculados", "Appareils associés", "Связанные устройства", "Dispositivos pareados", "الأجهزة المقترنة", "Dispositivi abbinati", "पेयर किए गए डिवाइस", "Perangkat yang dipasangkan"],
    ["Remote access is on. Room: {id}", "远程访问已开启。房间：{id}", "遠端存取已開啟。房間：{id}", "リモートアクセスをオンにしました。ルーム: {id}", "원격 접속을 켰습니다. 룸: {id}", "Fernzugriff ist an. Raum: {id}", "Acceso remoto activado. Sala: {id}", "Accès à distance activé. Salon : {id}", "Удалённый доступ включён. Комната: {id}", "O acesso remoto está ativado. Sala: {id}", "الوصول عن بُعد قيد التشغيل. الغرفة: {id}", "Accesso remoto attivo. Stanza: {id}", "रिमोट एक्सेस चालू है। रूम: {id}", "Akses jarak jauh aktif. Ruang: {id}"],
    ["Remote access is off. Room: {id}", "远程访问已关闭。房间：{id}", "遠端存取已關閉。房間：{id}", "リモートアクセスをオフにしました。ルーム: {id}", "원격 접속을 껐습니다. 룸: {id}", "Fernzugriff ist aus. Raum: {id}", "Acceso remoto desactivado. Sala: {id}", "Accès à distance désactivé. Salon : {id}", "Удалённый доступ выключен. Комната: {id}", "O acesso remoto está desativado. Sala: {id}", "الوصول عن بُعد متوقف. الغرفة: {id}", "Accesso remoto disattivato. Stanza: {id}", "रिमोट एक्सेस बंद है। रूम: {id}", "Akses jarak jauh mati. Ruang: {id}"],
    ["Scan the code with your phone, or open the link there.", "用手机扫描二维码，或在手机上打开链接。", "用手機掃描 QR 碼，或在手機上開啟連結。", "スマートフォンでコードを読み取るか、リンクを開いてください。", "휴대폰으로 코드를 스캔하거나 링크를 여세요.", "Code mit dem Handy scannen oder den Link dort öffnen.", "Escanea el código con el móvil o abre allí el enlace.", "Scannez le code avec le téléphone ou ouvrez-y le lien.", "Отсканируйте код телефоном или откройте ссылку на нём.", "Escaneie o código com seu telefone ou abra o link lá.", "امسح الرمز بهاتفك، أو افتح الرابط هناك.", "Scansiona il codice con il telefono o apri il link lì.", "अपने फ़ोन से कोड स्कैन करें, या वहाँ लिंक खोलें।", "Pindai kode dengan ponsel Anda, atau buka tautannya di sana."],
    ["Device", "设备", "裝置", "デバイス", "기기", "Gerät", "Dispositivo", "Appareil", "Устройство", "Dispositivo", "الجهاز", "Dispositivo", "डिवाइस", "Perangkat"],
    ["Link", "链接", "連結", "リンク", "링크", "Link", "Enlace", "Lien", "Ссылка", "Vincular", "رابط", "Collega", "लिंक", "Tautan"],
    ["Paste the pairing link and press Enter: ", "粘贴配对链接后按回车：", "貼上配對連結後按 Enter：", "ペアリング用リンクを貼り付けて Enter: ", "페어링 링크를 붙여넣고 Enter: ", "Kopplungslink einfügen und Enter drücken: ", "Pega el enlace de vinculación y pulsa Intro: ", "Collez le lien d’association puis Entrée : ", "Вставьте ссылку для связывания и нажмите Enter: ", "Cole o link de pareamento e pressione Enter: ", "الصق رابط الاقتران واضغط على Enter: ", "Incolla il link di associazione e premi Enter: ", "पेयरिंग लिंक पेस्ट करें और Enter दबाएं: ", "Tempel tautan pemasangan lalu tekan Enter: "],
    ["Connected. Open {url} on this computer. Ctrl+C disconnects.", "已连接。在这台电脑上打开 {url}，按 Ctrl+C 断开。", "已連線。在這台電腦上開啟 {url}，按 Ctrl+C 中斷連線。", "接続しました。この PC で {url} を開いてください。Ctrl+C で切断します。", "연결되었습니다. 이 컴퓨터에서 {url}을(를) 여세요. Ctrl+C 로 연결을 끊습니다.", "Verbunden. {url} auf diesem Computer öffnen. Strg+C trennt.", "Conectado. Abre {url} en este equipo. Ctrl+C desconecta.", "Connecté. Ouvrez {url} sur cet ordinateur. Ctrl+C déconnecte.", "Подключено. Откройте {url} на этом компьютере. Ctrl+C — отключиться.", "Conectado. Abra {url} neste computador. Ctrl+C desconecta.", "تم الاتصال. افتح {url} على هذا الكمبيوتر. Ctrl+C لقطع الاتصال.", "Connesso. Apri {url} su questo computer. Ctrl+C per disconnettersi.", "कनेक्ट हो गया। इस कंप्यूटर पर {url} खोलें। Ctrl+C से डिस्कनेक्ट करें।", "Terhubung. Buka {url} di komputer ini. Ctrl+C untuk memutus."],
    ["Relay", "中继", "中繼", "リレー", "릴레이", "Relay", "Relé", "Relais", "Ретранслятор", "Retransmissor", "المرحّل", "Relay", "रिले", "Relai"],
    ["Listening for messages from Telegram, Feishu and Weixin. Ctrl+C stops.", "正在接收 Telegram、飞书和微信的消息，按 Ctrl+C 停止。", "正在接收 Telegram、飛書和微信的訊息，按 Ctrl+C 停止。", "Telegram・Feishu・Weixin のメッセージを受信中です。Ctrl+C で停止します。", "Telegram, Feishu, Weixin 메시지를 받는 중입니다. Ctrl+C 로 중지합니다.", "Nachrichten von Telegram, Feishu und Weixin werden empfangen. Strg+C beendet.", "Recibiendo mensajes de Telegram, Feishu y Weixin. Ctrl+C detiene.", "Réception des messages Telegram, Feishu et Weixin. Ctrl+C arrête.", "Приём сообщений Telegram, Feishu и Weixin. Ctrl+C — остановить.", "Ouvindo mensagens do Telegram, Feishu e Weixin. Ctrl+C interrompe.", "الاستماع للرسائل من Telegram وFeishu وWeixin. Ctrl+C للإيقاف.", "In ascolto di messaggi da Telegram, Feishu e Weixin. Ctrl+C per interrompere.", "Telegram, Feishu और Weixin से संदेश सुन रहा है। रोकने के लिए Ctrl+C दबाएँ।", "Mendengarkan pesan dari Telegram, Feishu, dan Weixin. Ctrl+C untuk berhenti."],
    ["Stopped.", "已停止。", "已停止。", "停止しました。", "중지했습니다.", "Beendet.", "Detenido.", "Arrêté.", "Остановлено.", "Interrompido.", "متوقف.", "Arrestato.", "रोका गया।", "Dihentikan."],
    ["Scan with Weixin on your phone:", "用手机微信扫描：", "用手機微信掃描：", "スマートフォンの Weixin で読み取ってください:", "휴대폰 Weixin 으로 스캔하세요:", "Mit Weixin auf dem Handy scannen:", "Escanea con Weixin en el móvil:", "Scannez avec Weixin sur le téléphone :", "Отсканируйте в Weixin на телефоне:", "Escaneie com o Weixin no seu telefone:", "امسح عبر Weixin بهاتفك:", "Scansiona con Weixin sul telefono:", "अपने फ़ोन पर Weixin से स्कैन करें:", "Pindai dengan Weixin di ponsel Anda:"],
    ["Waiting for you to confirm on the phone…", "等待在手机上确认…", "等待在手機上確認…", "スマートフォンでの確認を待っています…", "휴대폰에서 확인하기를 기다리는 중…", "Warten auf Bestätigung am Handy…", "Esperando la confirmación en el móvil…", "En attente de confirmation sur le téléphone…", "Ожидание подтверждения на телефоне…", "Aguardando sua confirmação no telefone…", "في انتظار تأكيدك على الهاتف…", "In attesa della tua conferma sul telefono…", "फ़ोन पर आपकी पुष्टि की प्रतीक्षा की जा रही है…", "Menunggu konfirmasi Anda di ponsel…"],
];
