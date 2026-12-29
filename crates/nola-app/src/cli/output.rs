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
            "Hier ist noch nichts.\n", "Aún no hay nada.\n", "Rien pour l’instant.\n", "Пока ничего нет.\n",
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

const WORDS: &[[&str; 9]] = &[
    ["Merged {name} into the workspace.", "已将 {name} 合并到工作区。", "已將 {name} 合併到工作區。", "{name} をワークスペースにマージしました。", "{name}을(를) 작업 공간에 병합했습니다.", "{name} in den Arbeitsbereich übernommen.", "{name} fusionado en el espacio de trabajo.", "{name} fusionné dans l’espace de travail.", "{name}: изменения внесены в рабочую область."],
    ["Discarded {name}.", "已放弃 {name}。", "已放棄 {name}。", "{name} を破棄しました。", "{name}을(를) 버렸습니다.", "{name} verworfen.", "{name} descartado.", "{name} abandonné.", "{name}: изменения отброшены."],
    ["queued", "排队中", "排隊中", "待機中", "대기 중", "wartet", "en cola", "en attente", "в очереди"],
    ["waiting for quota", "等待额度", "等待額度", "利用枠を待機中", "한도 대기 중", "wartet auf Kontingent", "esperando cuota", "en attente de quota", "ждёт лимита"],
    ["running", "运行中", "執行中", "実行中", "실행 중", "läuft", "en curso", "en cours", "выполняется"],
    ["checking", "校验中", "驗證中", "検証中", "확인 중", "wird geprüft", "verificando", "vérification", "проверяется"],
    ["ready to merge", "可合并", "可合併", "マージ可能", "병합 가능", "bereit zum Übernehmen", "listo para fusionar", "prêt à fusionner", "готово к слиянию"],
    ["completed", "已完成", "已完成", "完了", "완료", "fertig", "completado", "terminé", "готово"],
    ["merged", "已合并", "已合併", "マージ済み", "병합됨", "übernommen", "fusionado", "fusionné", "слито"],
    ["discarded", "已放弃", "已放棄", "破棄済み", "버려짐", "verworfen", "descartado", "abandonné", "отброшено"],
    ["failed", "失败", "失敗", "失敗", "실패", "fehlgeschlagen", "fallido", "échec", "ошибка"],
    ["partly failed", "部分失败", "部分失敗", "一部失敗", "일부 실패", "teilweise fehlgeschlagen", "fallo parcial", "échec partiel", "частично с ошибкой"],
    ["cancelled", "已取消", "已取消", "キャンセル済み", "취소됨", "abgebrochen", "cancelado", "annulé", "отменено"],
    ["No MCP servers yet. Add one with: nola mcp add", "还没有 MCP 服务。可用此命令添加：nola mcp add", "還沒有 MCP 服務。可用此命令新增：nola mcp add", "MCP サーバーはまだありません。追加するには: nola mcp add", "아직 MCP 서버가 없습니다. 추가: nola mcp add", "Noch keine MCP-Server. Hinzufügen mit: nola mcp add", "Aún no hay servidores MCP. Añade uno con: nola mcp add", "Aucun serveur MCP. Ajoutez-en un avec : nola mcp add", "Серверов MCP пока нет. Добавить: nola mcp add"],
    ["ADDRESS", "地址", "位址", "アドレス", "주소", "ADRESSE", "DIRECCIÓN", "ADRESSE", "АДРЕС"],
    ["Added {id}. New messages can use its tools.", "已添加 {id}，新消息即可使用它的工具。", "已新增 {id}，新訊息即可使用它的工具。", "{id} を追加しました。次のメッセージからツールを使えます。", "{id}을(를) 추가했습니다. 새 메시지부터 도구를 쓸 수 있습니다.", "{id} hinzugefügt. Neue Nachrichten können die Werkzeuge nutzen.", "{id} añadido. Los mensajes nuevos pueden usar sus herramientas.", "{id} ajouté. Les nouveaux messages peuvent utiliser ses outils.", "{id} добавлен. Его инструменты доступны в новых сообщениях."],
    ["Removed {id}.", "已移除 {id}。", "已移除 {id}。", "{id} を削除しました。", "{id}을(를) 제거했습니다.", "{id} entfernt.", "{id} eliminado.", "{id} supprimé.", "{id} удалён."],
    ["Open this address to sign in:", "请打开此地址登录：", "請開啟此位址登入：", "次のアドレスを開いてサインインしてください:", "이 주소를 열어 로그인하세요:", "Zum Anmelden diese Adresse öffnen:", "Abre esta dirección para iniciar sesión:", "Ouvrez cette adresse pour vous connecter :", "Откройте этот адрес для входа:"],
    ["Signed in to {id}.", "已登录 {id}。", "已登入 {id}。", "{id} にサインインしました。", "{id}에 로그인했습니다.", "Bei {id} angemeldet.", "Sesión iniciada en {id}.", "Connecté à {id}.", "Вход в {id} выполнен."],
    ["Version", "版本", "版本", "バージョン", "버전", "Version", "Versión", "Version", "Версия"],
    ["Database", "数据库", "資料庫", "データベース", "데이터베이스", "Datenbank", "Base de datos", "Base de données", "База данных"],
    ["Model", "模型", "模型", "モデル", "모델", "Modell", "Modelo", "Modèle", "Модель"],
    ["Connection", "连接", "連線", "接続", "연결", "Verbindung", "Conexión", "Connexion", "Подключение"],
    ["Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git", "Git"],
    ["MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP", "MCP"],
    ["Instructions", "项目说明", "專案說明", "指示ファイル", "지침", "Anweisungen", "Instrucciones", "Instructions", "Инструкции"],
    ["Sandbox", "沙盒", "沙盒", "サンドボックス", "샌드박스", "Sandbox", "Entorno aislado", "Bac à sable", "Песочница"],
    ["not installed", "未安装", "未安裝", "未インストール", "설치되지 않음", "nicht installiert", "no instalado", "non installé", "не установлен"],
    ["not a repository", "不是 Git 仓库", "不是 Git 儲存庫", "リポジトリではありません", "저장소가 아님", "kein Repository", "no es un repositorio", "pas un dépôt", "не репозиторий"],
    ["none", "无", "無", "なし", "없음", "keine", "ninguna", "aucune", "нет"],
    ["command not found", "找不到命令", "找不到命令", "コマンドが見つかりません", "명령을 찾을 수 없음", "Befehl nicht gefunden", "comando no encontrado", "commande introuvable", "команда не найдена"],
    ["{name} does not work here. Commands run without a sandbox.", "{name} 在此不可用，命令将不经沙盒运行。", "{name} 在此無法使用，命令將不經沙盒執行。", "{name} はここでは使えません。コマンドはサンドボックスなしで実行されます。", "여기서는 {name}을(를) 쓸 수 없습니다. 명령은 샌드박스 없이 실행됩니다.", "{name} funktioniert hier nicht. Befehle laufen ohne Sandbox.", "{name} no funciona aquí. Los comandos se ejecutan sin aislamiento.", "{name} ne fonctionne pas ici. Les commandes s’exécutent sans bac à sable.", "{name} здесь не работает. Команды выполняются без песочницы."],
    ["Bots, experts and rooms", "Bot、专家与房间", "Bot、專家與房間", "Bot・エキスパート・ルーム", "봇, 전문가 및 룸", "Bots, Experten und Räume", "Bots, expertos y salas", "Bots, experts et salons", "Боты, эксперты и комнаты"],
    ["Bots", "Bot", "Bot", "Bot", "봇", "Bots", "Bots", "Bots", "Боты"],
    ["Experts", "专家", "專家", "エキスパート", "전문가", "Experten", "Expertos", "Experts", "Эксперты"],
    ["Rooms", "房间", "房間", "ルーム", "룸", "Räume", "Salas", "Salons", "Комнаты"],
    ["External agent runs", "外部智能体运行", "外部智慧體執行", "外部エージェントの実行", "외부 에이전트 실행", "Läufe externer Agenten", "Ejecuciones externas", "Exécutions externes", "Запуски внешних агентов"],
    ["Test computers online", "在线的验证电脑", "在線的驗證電腦", "オンラインの検証用 PC", "온라인 검증 컴퓨터", "Testcomputer online", "Equipos de prueba en línea", "Ordinateurs de test en ligne", "Компьютеры для проверки в сети"],
    ["No bots yet. Create one on the Bots page of the app.", "还没有 Bot，可在应用的 Bot 页面创建。", "還沒有 Bot，可在應用程式的 Bot 頁面建立。", "Bot はまだありません。アプリの「Bot」ページで作成できます。", "아직 봇이 없습니다. 앱의 봇 페이지에서 만들 수 있습니다.", "Noch keine Bots. In der App unter „Bots“ anlegen.", "Aún no hay bots. Créalos en la página Bots de la aplicación.", "Aucun bot pour l’instant. Créez-en un sur la page Bots de l’application.", "Ботов пока нет. Создайте бота на странице «Боты» в приложении."],
    ["No experts yet.", "还没有专家。", "還沒有專家。", "エキスパートはまだいません。", "아직 전문가가 없습니다.", "Noch keine Experten.", "Aún no hay expertos.", "Aucun expert pour l’instant.", "Экспертов пока нет."],
    ["No rooms yet.", "还没有房间。", "還沒有房間。", "ルームはまだありません。", "아직 룸이 없습니다.", "Noch keine Räume.", "Aún no hay salas.", "Aucun salon pour l’instant.", "Комнат пока нет."],
    ["No runs of external agents yet.", "还没有外部智能体的运行记录。", "還沒有外部智慧體的執行記錄。", "外部エージェントの実行はまだありません。", "아직 외부 에이전트 실행이 없습니다.", "Noch keine Läufe externer Agenten.", "Aún no hay ejecuciones de agentes externos.", "Aucune exécution d’agent externe pour l’instant.", "Запусков внешних агентов пока нет."],
    ["ID", "ID", "ID", "ID", "ID", "ID", "ID", "ID", "ID"],
    ["NAME", "名称", "名稱", "名前", "이름", "NAME", "NOMBRE", "NOM", "НАЗВАНИЕ"],
    ["MOBILE", "手机可用", "手機可用", "モバイル", "모바일", "MOBIL", "MÓVIL", "MOBILE", "МОБИЛЬНЫЙ"],
    ["BACKEND", "执行后端", "執行後端", "実行環境", "실행 환경", "BACKEND", "MOTOR", "MOTEUR", "ДВИЖОК"],
    ["MODEL", "模型", "模型", "モデル", "모델", "MODELL", "MODELO", "MODÈLE", "МОДЕЛЬ"],
    ["EXPERTS", "专家", "專家", "エキスパート", "전문가", "EXPERTEN", "EXPERTOS", "EXPERTS", "ЭКСПЕРТЫ"],
    ["DESCRIPTION", "说明", "說明", "説明", "설명", "BESCHREIBUNG", "DESCRIPCIÓN", "DESCRIPTION", "ОПИСАНИЕ"],
    ["STATUS", "状态", "狀態", "状態", "상태", "STATUS", "ESTADO", "ÉTAT", "СОСТОЯНИЕ"],
    ["ACTIVE", "启用", "啟用", "有効", "활성", "AKTIV", "ACTIVO", "ACTIF", "АКТИВЕН"],
    ["yes", "是", "是", "はい", "예", "ja", "sí", "oui", "да"],
    ["no", "否", "否", "いいえ", "아니요", "nein", "no", "non", "нет"],
    ["as in the chat", "跟随会话", "跟隨對話", "会話と同じ", "대화와 동일", "wie im Chat", "como en el chat", "comme le chat", "как в чате"],
    ["Room", "房间", "房間", "ルーム", "룸", "Raum", "Sala", "Salon", "Комната"],
    ["Name", "名称", "名稱", "名前", "이름", "Name", "Nombre", "Nom", "Название"],
    ["Revision", "版本", "版本", "リビジョン", "리비전", "Revision", "Revisión", "Révision", "Версия"],
    ["Created the room “{name}” ({id}).", "已创建房间“{name}”（{id}）。", "已建立房間「{name}」（{id}）。", "ルーム「{name}」（{id}）を作成しました。", "룸 “{name}”({id})을 만들었습니다.", "Raum „{name}“ ({id}) erstellt.", "Sala «{name}» ({id}) creada.", "Salon « {name} » ({id}) créé.", "Комната «{name}» ({id}) создана."],
    ["Work", "任务", "任務", "作業", "작업", "Aufgabe", "Tarea", "Tâche", "Задача"],
    ["Branch", "分支", "分支", "ブランチ", "브랜치", "Branch", "Rama", "Branche", "Ветка"],
    ["No changes.", "没有更改。", "沒有變更。", "変更はありません。", "변경 사항이 없습니다.", "Keine Änderungen.", "No hay cambios.", "Aucune modification.", "Изменений нет."],
    ["Cancelled the run {id}.", "已取消运行 {id}。", "已取消執行 {id}。", "実行 {id} をキャンセルしました。", "실행 {id}을(를) 취소했습니다.", "Lauf {id} abgebrochen.", "Ejecución {id} cancelada.", "Exécution {id} annulée.", "Запуск {id} отменён."],
    ["No test computers yet. Add one with: nola verify pair", "还没有验证电脑。可用此命令添加：nola verify pair", "還沒有驗證電腦。可用此命令新增：nola verify pair", "検証用 PC はまだありません。追加するには: nola verify pair", "아직 검증 컴퓨터가 없습니다. 추가하려면: nola verify pair", "Noch keine Testcomputer. Hinzufügen mit: nola verify pair", "Aún no hay equipos de prueba. Añade uno con: nola verify pair", "Aucun ordinateur de test. Pour en ajouter un : nola verify pair", "Компьютеров для проверки пока нет. Добавить: nola verify pair"],
    ["NODE", "电脑", "電腦", "PC", "컴퓨터", "COMPUTER", "EQUIPO", "ORDINATEUR", "КОМПЬЮТЕР"],
    ["OS", "系统", "系統", "OS", "OS", "SYSTEM", "SISTEMA", "SYSTÈME", "ОС"],
    ["CAPS", "能力", "能力", "機能", "기능", "FÄHIGKEITEN", "CAPACIDADES", "CAPACITÉS", "ВОЗМОЖНОСТИ"],
    ["SLOTS", "占用", "使用量", "使用中", "사용 중", "BELEGT", "USO", "OCCUPATION", "ЗАНЯТО"],
    ["online", "在线", "在線", "オンライン", "온라인", "online", "en línea", "en ligne", "в сети"],
    ["offline", "离线", "離線", "オフライン", "오프라인", "offline", "sin conexión", "hors ligne", "не в сети"],
    ["No test runs yet.", "还没有验证记录。", "還沒有驗證記錄。", "検証の実行はまだありません。", "아직 검증 실행이 없습니다.", "Noch keine Testläufe.", "Aún no hay ejecuciones de prueba.", "Aucun test exécuté pour l’instant.", "Проверок пока не было."],
    ["PHASE", "阶段", "階段", "段階", "단계", "PHASE", "FASE", "PHASE", "ЭТАП"],
    ["EPOCH", "轮次", "輪次", "回", "회차", "RUNDE", "RONDA", "TOUR", "РАУНД"],
    ["JOBS", "任务", "任務", "ジョブ", "작업", "AUFGABEN", "TAREAS", "TÂCHES", "ЗАДАЧИ"],
    ["Run", "运行", "執行", "実行", "실행", "Lauf", "Ejecución", "Exécution", "Запуск"],
    ["Phase", "阶段", "階段", "段階", "단계", "Phase", "Fase", "Phase", "Этап"],
    ["Epoch", "轮次", "輪次", "回", "회차", "Runde", "Ronda", "Tour", "Раунд"],
    ["Snapshot", "快照", "快照", "スナップショット", "스냅샷", "Schnappschuss", "Instantánea", "Instantané", "Снимок"],
    ["JOB", "任务", "任務", "ジョブ", "작업", "AUFGABE", "TAREA", "TÂCHE", "ЗАДАЧА"],
    ["TARGET", "目标", "目標", "対象", "대상", "ZIEL", "DESTINO", "CIBLE", "ЦЕЛЬ"],
    ["EXIT", "退出码", "結束代碼", "終了コード", "종료 코드", "EXIT", "SALIDA", "SORTIE", "КОД"],
    ["Cancelled the test run {id}. Jobs stopped: {count}.", "已取消验证 {id}，停止了 {count} 个任务。", "已取消驗證 {id}，停止了 {count} 個任務。", "検証 {id} をキャンセルしました。停止したジョブ: {count}。", "검증 {id}을(를) 취소했습니다. 중지된 작업: {count}.", "Testlauf {id} abgebrochen. Gestoppte Aufgaben: {count}.", "Prueba {id} cancelada. Tareas detenidas: {count}.", "Test {id} annulé. Tâches arrêtées : {count}.", "Проверка {id} отменена. Остановлено задач: {count}."],
    ["Run this on the other computer:", "在另一台电脑上运行：", "在另一台電腦上執行：", "別の PC で次を実行してください:", "다른 컴퓨터에서 실행하세요:", "Auf dem anderen Computer ausführen:", "Ejecuta esto en el otro equipo:", "Lancez ceci sur l’autre ordinateur :", "Выполните на другом компьютере:"],
    ["Computer", "电脑", "電腦", "PC", "컴퓨터", "Computer", "Equipo", "Ordinateur", "Компьютер"],
    ["System", "系统", "系統", "OS", "OS", "System", "Sistema", "Système", "Система"],
    ["Model from", "模型来源", "模型來源", "モデルの提供元", "모델 제공", "Modell von", "Modelo de", "Modèle de", "Источник модели"],
    ["Remote access", "远程访问", "遠端存取", "リモートアクセス", "원격 접속", "Fernzugriff", "Acceso remoto", "Accès à distance", "Удалённый доступ"],
    ["on", "已开启", "已開啟", "オン", "켜짐", "an", "activado", "activé", "включён"],
    ["off", "已关闭", "已關閉", "オフ", "꺼짐", "aus", "desactivado", "désactivé", "выключен"],
    ["App address", "应用地址", "應用程式位址", "アプリのアドレス", "앱 주소", "App-Adresse", "Dirección de la app", "Adresse de l’app", "Адрес приложения"],
    ["Relays", "中继", "中繼", "リレー", "릴레이", "Relays", "Relés", "Relais", "Ретрансляторы"],
    ["Paired devices", "已配对设备", "已配對裝置", "ペアリング済みデバイス", "페어링된 기기", "Gekoppelte Geräte", "Dispositivos vinculados", "Appareils associés", "Связанные устройства"],
    ["Remote access is on. Room: {id}", "远程访问已开启。房间：{id}", "遠端存取已開啟。房間：{id}", "リモートアクセスをオンにしました。ルーム: {id}", "원격 접속을 켰습니다. 룸: {id}", "Fernzugriff ist an. Raum: {id}", "Acceso remoto activado. Sala: {id}", "Accès à distance activé. Salon : {id}", "Удалённый доступ включён. Комната: {id}"],
    ["Remote access is off. Room: {id}", "远程访问已关闭。房间：{id}", "遠端存取已關閉。房間：{id}", "リモートアクセスをオフにしました。ルーム: {id}", "원격 접속을 껐습니다. 룸: {id}", "Fernzugriff ist aus. Raum: {id}", "Acceso remoto desactivado. Sala: {id}", "Accès à distance désactivé. Salon : {id}", "Удалённый доступ выключен. Комната: {id}"],
    ["Scan the code with your phone, or open the link there.", "用手机扫描二维码，或在手机上打开链接。", "用手機掃描 QR 碼，或在手機上開啟連結。", "スマートフォンでコードを読み取るか、リンクを開いてください。", "휴대폰으로 코드를 스캔하거나 링크를 여세요.", "Code mit dem Handy scannen oder den Link dort öffnen.", "Escanea el código con el móvil o abre allí el enlace.", "Scannez le code avec le téléphone ou ouvrez-y le lien.", "Отсканируйте код телефоном или откройте ссылку на нём."],
    ["Device", "设备", "裝置", "デバイス", "기기", "Gerät", "Dispositivo", "Appareil", "Устройство"],
    ["Link", "链接", "連結", "リンク", "링크", "Link", "Enlace", "Lien", "Ссылка"],
    ["Paste the pairing link and press Enter: ", "粘贴配对链接后按回车：", "貼上配對連結後按 Enter：", "ペアリング用リンクを貼り付けて Enter: ", "페어링 링크를 붙여넣고 Enter: ", "Kopplungslink einfügen und Enter drücken: ", "Pega el enlace de vinculación y pulsa Intro: ", "Collez le lien d’association puis Entrée : ", "Вставьте ссылку для связывания и нажмите Enter: "],
    ["Connected. Open {url} on this computer. Ctrl+C disconnects.", "已连接。在这台电脑上打开 {url}，按 Ctrl+C 断开。", "已連線。在這台電腦上開啟 {url}，按 Ctrl+C 中斷連線。", "接続しました。この PC で {url} を開いてください。Ctrl+C で切断します。", "연결되었습니다. 이 컴퓨터에서 {url}을(를) 여세요. Ctrl+C 로 연결을 끊습니다.", "Verbunden. {url} auf diesem Computer öffnen. Strg+C trennt.", "Conectado. Abre {url} en este equipo. Ctrl+C desconecta.", "Connecté. Ouvrez {url} sur cet ordinateur. Ctrl+C déconnecte.", "Подключено. Откройте {url} на этом компьютере. Ctrl+C — отключиться."],
    ["Relay", "中继", "中繼", "リレー", "릴레이", "Relay", "Relé", "Relais", "Ретранслятор"],
    ["Listening for messages from Telegram, Feishu and Weixin. Ctrl+C stops.", "正在接收 Telegram、飞书和微信的消息，按 Ctrl+C 停止。", "正在接收 Telegram、飛書和微信的訊息，按 Ctrl+C 停止。", "Telegram・Feishu・Weixin のメッセージを受信中です。Ctrl+C で停止します。", "Telegram, Feishu, Weixin 메시지를 받는 중입니다. Ctrl+C 로 중지합니다.", "Nachrichten von Telegram, Feishu und Weixin werden empfangen. Strg+C beendet.", "Recibiendo mensajes de Telegram, Feishu y Weixin. Ctrl+C detiene.", "Réception des messages Telegram, Feishu et Weixin. Ctrl+C arrête.", "Приём сообщений Telegram, Feishu и Weixin. Ctrl+C — остановить."],
    ["Stopped.", "已停止。", "已停止。", "停止しました。", "중지했습니다.", "Beendet.", "Detenido.", "Arrêté.", "Остановлено."],
    ["Scan with Weixin on your phone:", "用手机微信扫描：", "用手機微信掃描：", "スマートフォンの Weixin で読み取ってください:", "휴대폰 Weixin 으로 스캔하세요:", "Mit Weixin auf dem Handy scannen:", "Escanea con Weixin en el móvil:", "Scannez avec Weixin sur le téléphone :", "Отсканируйте в Weixin на телефоне:"],
    ["Waiting for you to confirm on the phone…", "等待在手机上确认…", "等待在手機上確認…", "スマートフォンでの確認を待っています…", "휴대폰에서 확인하기를 기다리는 중…", "Warten auf Bestätigung am Handy…", "Esperando la confirmación en el móvil…", "En attente de confirmation sur le téléphone…", "Ожидание подтверждения на телефоне…"],
];
