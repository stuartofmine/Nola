// SPDX-License-Identifier: AGPL-3.0-only
//! The page that a browser shows when it comes back to this computer from a sign-in.
//! Every sign-in ends here: the Nola account, a model provider, an MCP server.
use serde_json::{json, Value};

/// language, done, done and back in Nola, done without an app to open, not done, what to do, button
const WORDS: [[&str; 7]; 14] = [
    ["en", "Sign-in complete", "Returning to Nola automatically. If Nola does not open, click below.", "You can close this page and go back to Nola.", "Sign-in incomplete", "Return to Nola to review or try again.", "Return to Nola"],
    ["zh-Hans", "登录已完成", "正在自动切回 Nola；若窗口未自动弹出，请点击下方按钮或直接关闭此页。", "可以关闭此页，回到 Nola。", "登录未完成", "请返回 Nola 查看详情或重新发起登录。", "返回 Nola"],
    ["zh-Hant", "登入已完成", "正在自動返回 Nola；若視窗未自動彈出，請點擊下方按鈕或關閉此頁。", "可以關閉此頁，回到 Nola。", "登入未完成", "請返回 Nola 查看詳情或重新發起登入。", "返回 Nola"],
    ["ja", "ログイン完了", "自動的に Nola に戻ります。切り替わらない場合は下のボタンを押してください。", "このページを閉じて Nola に戻ってください。", "ログインが未完了です", "Nola に戻って詳細を確認してください。", "Nola に戻る"],
    ["ko", "로그인 완료", "자동으로 Nola로 돌아갑니다. 전환되지 않으면 아래 버튼을 누르세요.", "이 페이지를 닫고 Nola로 돌아가세요.", "로그인 미완료", "Nola로 돌아가 다시 시도해 주세요.", "Nola로 돌아가기"],
    ["de", "Anmeldung abgeschlossen", "Rückkehr zu Nola erfolgt automatisch. Falls nicht, unten klicken.", "Sie können diese Seite schließen und zu Nola zurückkehren.", "Anmeldung nicht abgeschlossen", "Bitte kehren Sie zu Nola zurück und versuchen Sie es erneut.", "Zurück zu Nola"],
    ["es", "Inicio de sesión completado", "Volviendo a Nola automáticamente. Si no cambia, pulsa abajo.", "Puedes cerrar esta página y volver a Nola.", "Inicio de sesión incompleto", "Vuelve a Nola para revisar o reintentar.", "Volver a Nola"],
    ["fr", "Connexion terminée", "Retour automatique vers Nola. Sinon, cliquez ci-dessous.", "Vous pouvez fermer cette page et revenir à Nola.", "Connexion incomplète", "Revenez dans Nola pour réessayer.", "Retourner à Nola"],
    ["ru", "Вход завершён", "Автоматический возврат в Nola. Если окно не открылось, нажмите ниже.", "Можно закрыть эту страницу и вернуться в Nola.", "Вход не завершён", "Вернитесь в Nola и попробуйте снова.", "Вернуться в Nola"],
    ["pt-BR", "Login concluído", "Voltando para o Nola automaticamente. Se não abrir, clique abaixo.", "Você pode fechar esta página e voltar ao Nola.", "Login incompleto", "Volte ao Nola para revisar ou tentar novamente.", "Voltar ao Nola"],
    ["ar", "اكتمل تسجيل الدخول", "جارٍ العودة إلى Nola تلقائيًا. إذا لم يُفتح Nola، فانقر أدناه.", "يمكنك إغلاق هذه الصفحة والعودة إلى Nola.", "تسجيل الدخول غير مكتمل", "عُد إلى Nola للمراجعة أو المحاولة مرة أخرى.", "العودة إلى Nola"],
    ["it", "Accesso completato", "Ritorno automatico a Nola. Se non si apre, fai clic qui sotto.", "Puoi chiudere questa pagina e tornare a Nola.", "Accesso incompleto", "Torna a Nola per controllare o riprovare.", "Torna a Nola"],
    ["hi", "साइन-इन पूरा हुआ", "स्वतः Nola पर वापस जा रहे हैं। यदि Nola नहीं खुलता है, तो नीचे क्लिक करें।", "आप यह पेज बंद करके Nola पर लौट सकते हैं।", "साइन-इन अधूरा है", "जांचने या फिर से प्रयास करने के लिए Nola पर लौटें।", "Nola पर लौटें"],
    ["id", "Berhasil masuk", "Kembali ke Nola secara otomatis. Jika Nola tidak terbuka, klik di bawah.", "Anda dapat menutup halaman ini dan kembali ke Nola.", "Belum berhasil masuk", "Kembali ke Nola untuk meninjau atau mencoba lagi.", "Kembali ke Nola"],
];

/// An address on this computer that a sign-in may send the browser back to.
pub(crate) fn loopback_address(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.len() > 512 { return None; }
    let parsed = url::Url::parse(raw).ok()?;
    (parsed.scheme() == "http" && parsed.username().is_empty() && parsed.password().is_none()
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))).then(|| parsed.into())
}

/// The whole HTTP answer. `back` is a loopback address or an address that opens the app.
pub(crate) fn answer(status: u16, ok: bool, back: Option<&str>) -> String {
    let nonce = nola_types::new_id().replace('-', "");
    let page = loopback_address(back);
    let app = back.filter(|back| back.starts_with("nola-account://"));
    let words: Value = WORDS.iter().map(|[lang, done, returning, close, failed, retry, button]| {
        let detail = if !ok { retry } else if page.is_some() || app.is_some() { returning } else { close };
        ((*lang).to_owned(), json!([if ok { done } else { failed }, detail, button]))
    }).collect::<serde_json::Map<_, _>>().into();
    // `<` cannot end the script element early.
    let data = json!({"words": words, "ok": ok, "page": page, "app": app}).to_string().replace('<', "\\u003c");
    let (color, icon) = if ok { ("#198754", "✓") } else { ("#c94a38", "!") };
    let html = format!(r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Nola</title><style>
:root{{color-scheme:light dark;--bg:#f6f7f9;--card:#ffffff;--fg:#171a1f;--sub:#586170;--edge:#e1e5ec;--btn:#171a1f;--btn-fg:#ffffff}}
@media(prefers-color-scheme:dark){{:root{{--bg:#0f1114;--card:#181b20;--fg:#f2f4f8;--sub:#a6b0bf;--edge:#2d323b;--btn:#f2f4f8;--btn-fg:#111317}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100dvh;display:grid;place-items:center;padding:20px;background:var(--bg);color:var(--fg);font:15px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif}}
main{{width:min(100%,420px);padding:28px 26px;background:var(--card);border:1px solid var(--edge);border-radius:20px;box-shadow:0 12px 36px rgba(0,0,0,.08);text-align:center}}
.badge{{width:44px;height:44px;margin:0 auto 14px;border-radius:50%;display:grid;place-items:center;background:{color};color:#fff;font-weight:700;font-size:20px}}
h1{{margin:0 0 8px;font-size:20px;font-weight:650;letter-spacing:-.01em}}p{{margin:0;color:var(--sub);font-size:14px}}
a.btn{{display:inline-flex;align-items:center;justify-content:center;min-height:42px;margin-top:20px;padding:0 20px;border-radius:11px;background:var(--btn);color:var(--btn-fg);text-decoration:none;font-weight:600;font-size:14px}}a[hidden]{{display:none}}
</style></head><body><main><div class="badge" aria-hidden="true">{icon}</div><h1 id="t"></h1><p id="d"></p><a id="b" class="btn" hidden></a></main><script nonce="{nonce}">
(function(){{
  var d={data},lang=(navigator.language||"en").toLowerCase(),base=lang.split("-")[0];
  var key=base==="zh"?(/hant|tw|hk|mo/.test(lang)?"zh-Hant":"zh-Hans"):base==="pt"?"pt-BR":base==="in"?"id":d.words[base]?base:"en";
  var words=d.words[key],button=document.getElementById("b"),back=d.page||d.app;
  document.documentElement.lang=key;
  document.documentElement.dir=key==="ar"?"rtl":"ltr";
  document.getElementById("t").textContent=words[0];
  document.getElementById("d").textContent=words[1];
  button.textContent=words[2];
  if(back){{button.href=back;button.hidden=false;}}
  var opener=function(){{try{{return window.opener&&!window.opener.closed?window.opener:null;}}catch(_){{return null;}}}};
  button.addEventListener("click",function(ev){{if(opener()){{opener().focus();window.close();ev.preventDefault();}}}});
  if(opener()){{opener().postMessage({{type:"nola:signin-complete",ok:d.ok}},"*");opener().focus();}}
  if(d.app){{var f=document.createElement("iframe");f.style.display="none";f.src=d.app;document.body.appendChild(f);}}
  setTimeout(function(){{
    window.close();
    if(d.page){{setTimeout(function(){{if(!document.hidden){{window.location.replace(d.page);}}}},220);}}
  }},120);
}})();
</script></body></html>"#);
    let reason = tiny_http::StatusCode(status).default_reason_phrase();
    format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; frame-src nola-account:\r\n\r\n{html}", html.len())
}
