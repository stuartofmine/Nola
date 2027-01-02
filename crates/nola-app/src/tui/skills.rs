// SPDX-License-Identifier: AGPL-3.0-only
//! `/skills` in the terminal. Finding, downloading and saving happen in Core, as for the apps.

use super::*;
use nola_types::commands::Text;

const ADDED: Text = ["Added {0}. New messages can use it.", "已添加 {0}，新消息即可使用。", "已新增 {0}，新訊息即可使用。", "{0} を追加しました。次のメッセージから使えます。", "{0}을(를) 추가했습니다. 다음 메시지부터 사용할 수 있습니다.", "{0} hinzugefügt. Neue Nachrichten können es nutzen.", "{0} añadido. Los mensajes nuevos pueden usarlo.", "{0} ajouté. Les nouveaux messages peuvent l’utiliser.", "{0} добавлен. Доступен в новых сообщениях.", "{0} adicionado. Novas mensagens já podem usar.", "تمت إضافة {0}. يمكن للرسائل الجديدة استخدامه.", "{0} aggiunto. I nuovi messaggi possono usarlo.", "{0} जोड़ा गया। नए संदेश इसका उपयोग कर सकते हैं।", "{0} ditambahkan. Pesan baru dapat memakainya."];
const TURNED_ON: Text = ["Turned on {0}.", "已开启 {0}。", "已開啟 {0}。", "{0} をオンにしました。", "{0}을(를) 켰습니다.", "{0} eingeschaltet.", "{0} activado.", "{0} activé.", "{0} включён.", "{0} ativado.", "تم تفعيل {0}.", "{0} attivato.", "{0} चालू किया गया।", "{0} diaktifkan."];
const TURNED_OFF: Text = ["Turned off {0}.", "已关闭 {0}。", "已關閉 {0}。", "{0} をオフにしました。", "{0}을(를) 껐습니다.", "{0} ausgeschaltet.", "{0} desactivado.", "{0} désactivé.", "{0} выключен.", "{0} desativado.", "تم إيقاف {0}.", "{0} disattivato.", "{0} बंद किया गया।", "{0} dinonaktifkan."];
const REMOVED: Text = ["Removed {0}.", "已移除 {0}。", "已移除 {0}。", "{0} を削除しました。", "{0}을(를) 제거했습니다.", "{0} entfernt.", "{0} eliminado.", "{0} supprimé.", "{0} удалён.", "{0} removido.", "تمت إزالة {0}.", "{0} rimosso.", "{0} हटाया गया।", "{0} dihapus."];
const UNKNOWN: Text = ["There is no Skill named {0}. /skills lists them.", "没有名为 {0} 的技能，可用 /skills 查看。", "沒有名為 {0} 的技能，可用 /skills 檢視。", "{0} というスキルはありません。/skills で一覧を確認できます。", "{0}(이)라는 스킬이 없습니다. /skills 로 목록을 확인하세요.", "Es gibt keinen Skill namens {0}. /skills zeigt alle.", "No hay ningún Skill llamado {0}. Consulta /skills.", "Aucun Skill nommé {0}. Voir /skills.", "Нет навыка {0}. Список: /skills.", "Não há Skill chamada {0}. Veja /skills.", "لا توجد مهارة باسم {0}. اعرضها عبر /skills.", "Nessuna Skill chiamata {0}. Vedi /skills.", "{0} नाम की कोई स्किल नहीं है। /skills से सूची देखें।", "Tidak ada Skill bernama {0}. Lihat /skills."];
const KEPT: Text = ["{0} was not installed by Nola, so it can only be turned off: /skills off {1}", "{0} 不是通过 Nola 安装的，只能关闭：/skills off {1}", "{0} 不是透過 Nola 安裝的，只能關閉：/skills off {1}", "{0} は Nola でインストールしたものではないため、オフにのみできます：/skills off {1}", "{0}은(는) Nola로 설치한 것이 아니어서 끄기만 할 수 있습니다: /skills off {1}", "{0} wurde nicht von Nola installiert und lässt sich nur ausschalten: /skills off {1}", "Nola no instaló {0}; solo se puede desactivar: /skills off {1}", "{0} n’a pas été installé par Nola ; on peut seulement le désactiver : /skills off {1}", "{0} установлен не через Nola, его можно только выключить: /skills off {1}", "{0} não foi instalado pelo Nola; só pode ser desativado: /skills off {1}", "لم يثبّت Nola المهارة {0}، لذا يمكن إيقافها فقط: ‎/skills off {1}", "{0} non è stato installato da Nola; si può solo disattivare: /skills off {1}", "{0} को Nola ने इंस्टॉल नहीं किया, इसलिए इसे केवल बंद किया जा सकता है: /skills off {1}", "{0} tidak dipasang oleh Nola, jadi hanya bisa dimatikan: /skills off {1}"];
const NOTHING_FOUND: Text = ["Nothing found.", "没有找到。", "找不到結果。", "見つかりませんでした。", "찾지 못했습니다.", "Nichts gefunden.", "No se encontró nada.", "Aucun résultat.", "Ничего не найдено.", "Nada encontrado.", "لا توجد نتائج.", "Nessun risultato.", "कुछ नहीं मिला।", "Tidak ditemukan."];

fn change(suite: &ModulesSuite, step: &str, body: &str, locale: TuiLocale) -> Result<String, String> {
    let store = &suite.store;
    let core = |command: Value| crate::daemon::domain::dispatch_domain_command(store, suite, "skill", &json!({"command": command}))
        .map_err(|(_, why)| crate::reasons::explain(&why, locale));
    let said = |words: Text, name: &str| locale.fmt(words, &[("{0}", name)]);
    match step {
        "find" => {
            let found = core(json!({"type": "github_search", "query": body, "limit": 10}))?;
            let list = crate::slash_commands::list_style(TERMINAL, locale);
            Ok(list.show(found["results"].as_array().into_iter().flatten().map(|one| {
                let about = [format!("★ {}", one["stars"]), one["description"].as_str().unwrap_or_default().to_owned()];
                list.row("", one["repo"].as_str().unwrap_or_default(), about.join(" · ").trim_end_matches(" · "))
            }), NOTHING_FOUND))
        }
        "install" => {
            let (source, folder) = split_subcmd(body);
            let done = core(json!({"type": "github_install", "source": source, "skill_path": folder}))?;
            Ok(said(ADDED, done["installed"]["name"].as_str().unwrap_or(source)))
        }
        _ => {
            let skill = crate::web_api::host_skills(store, suite).into_iter().find(|skill| nola_modules::skills::goes_by(skill, body)).ok_or_else(|| said(UNKNOWN, body))?;
            let name = crate::slash_commands::list_style(TERMINAL, locale).skill_text(&skill, "display_name", "name");
            if step == "remove" {
                if !skill["path"].is_null() || skill["built_in"] == true { return Err(locale.fmt(KEPT, &[("{0}", name), ("{1}", skill["id"].as_str().unwrap_or(name))])); }
                core(json!({"type": "delete_user", "id": skill["id"]}))?;
                return Ok(said(REMOVED, name));
            }
            nola_modules::skills::set_skill_enabled(suite, skill["name"].as_str().unwrap_or(body), step == "on")?;
            Ok(said(if step == "on" { TURNED_ON } else { TURNED_OFF }, name))
        }
    }
}

impl TuiApp {
    pub(super) fn cmd_skills(&mut self, rest: &str) {
        let (step, body) = split_subcmd(rest);
        if matches!(step, "" | "list") && body.is_empty() { return self.cmd_shared("/skills", ""); }
        if body.is_empty() || !matches!(step, "find" | "install" | "on" | "off" | "remove") { return self.push_usage("/skills"); }
        let suite = ModulesSuite::new(self.store.clone(), self.workspace.clone(), self.suite.user_home.clone());
        let (step, body, locale) = (step.to_owned(), body.to_owned(), self.locale);
        let waits = matches!(step.as_str(), "find" | "install");
        let work = move || match change(&suite, &step, &body, locale) { Ok(text) => (false, text), Err(why) => (true, why) };
        if waits { self.tell_when_done(work); } else { self.tell(work()); }
    }
}
