// SPDX-License-Identifier: AGPL-3.0-only
//! Data sources in a chat: a real host, a folder, a mailbox on a real socket and a
//! scripted model that searches them.
use super::shared_state::App;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use reqwest::Method;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Searches for what the message asks, once, and keeps what came back.
fn searching_model() -> (String, Arc<Mutex<Vec<String>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let found = Arc::new(Mutex::new(Vec::new()));
    let keep = Arc::clone(&found);
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|rows| rows.last()).cloned().unwrap_or_default();
        let (delta, end) = if last["role"] == "tool" {
            keep.lock().unwrap().push(last["content"].as_str().unwrap_or_default().to_owned());
            (json!({"content": "All done."}), "stop")
        } else {
            let asked = last["content"].to_string();
            let query = asked.split("FIND ").nth(1).and_then(|rest| rest.split(" END").next()).unwrap_or("nothing");
            (json!({"tool_calls": [{"index": 0, "id": format!("call_{}", nola_types::new_id()), "type": "function",
                "function": {"name": "document_search", "arguments": json!({"query": query}).to_string()}}]}), "tool_calls")
        };
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    (address, found)
}

fn search(app: &App, found: &Mutex<Vec<String>>, query: &str) -> Value {
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": query}))["conversationId"].as_str().unwrap().to_owned();
    let reply = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
        .json(&json!({"content": format!("FIND {query} END")})).send().unwrap().text().unwrap();
    assert!(reply.contains("All done."), "{reply}");
    let answer = found.lock().unwrap().pop().unwrap();
    serde_json::from_str(&answer).unwrap_or_else(|_| json!({"refused": answer}))
}

/// A mailbox as real servers keep it: whole messages, `ID` before a mailbox opens.
struct Mailbox { port: u16, lose_after: Arc<AtomicUsize>, password: &'static str }

fn mailbox(mails: Vec<Vec<u8>>) -> Mailbox {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mailbox = Mailbox { port: listener.local_addr().unwrap().port(), lose_after: Arc::new(AtomicUsize::new(usize::MAX)), password: "app-pass-xyz" };
    let (lose_after, password) = (Arc::clone(&mailbox.lose_after), mailbox.password);
    std::thread::spawn(move || for stream in listener.incoming().flatten() {
        let mut out = stream.try_clone().unwrap();
        out.write_all(b"* OK ready\r\n").unwrap();
        let (mut introduced, mut sent) = (false, 0);
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let (tag, rest) = line.split_once(' ').unwrap();
            let answer = match rest.split(' ').next().unwrap() {
                "LOGIN" if !rest.contains(password) => format!("{tag} NO [AUTHENTICATIONFAILED] invalid credentials\r\n").into_bytes(),
                "CAPABILITY" => format!("* CAPABILITY IMAP4rev1 ID UIDPLUS\r\n{tag} OK done\r\n").into_bytes(),
                "ID" => { introduced = true; format!("* ID NIL\r\n{tag} OK done\r\n").into_bytes() }
                "EXAMINE" if !introduced => format!("{tag} NO EXAMINE Unsafe Login.\r\n").into_bytes(),
                "EXAMINE" => format!("* {} EXISTS\r\n{tag} OK [READ-ONLY] done\r\n", mails.len()).into_bytes(),
                "FETCH" => {
                    sent += 1;
                    if sent > lose_after.load(Ordering::SeqCst) { break; }
                    assert!(rest.contains("BODY.PEEK["), "reading must not mark mail as read: {rest}");
                    let seq: usize = rest.split(' ').nth(1).unwrap().parse().unwrap();
                    let mail = &mails[seq - 1];
                    let mut answer = format!("* {seq} FETCH (BODY[]<0> {{{}}}\r\n", mail.len()).into_bytes();
                    answer.extend_from_slice(mail);
                    answer.extend(format!(")\r\n{tag} OK done\r\n").bytes());
                    answer
                }
                _ => format!("{tag} OK done\r\n").into_bytes(),
            };
            if out.write_all(&answer).is_err() || rest == "LOGOUT" { break; }
        }
        let _ = out.shutdown(std::net::Shutdown::Both);
    });
    mailbox
}

fn mail(subject: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut mail = format!("From: Zhang <z@corp.example>\r\nTo: me@corp.example\r\nSubject: {subject}\r\nDate: Thu, 10 Dec 2026 10:00:00 +0800\r\nMIME-Version: 1.0\r\n{headers}\r\n\r\n").into_bytes();
    mail.extend_from_slice(body);
    mail
}

#[test]
fn a_mailbox_is_read_as_people_read_it_and_codes_never_leave_it_e2e() {
    let app = App::new();
    let (model, found) = searching_model();
    app.models_at(&model, [64_000, 64_000]);
    let both = |plain: &str, html: &str| format!(
        "--b1\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b1\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--b1--\r\n",
        BASE64.encode(plain), BASE64.encode(html)).into_bytes();
    let in_two = "Content-Type: multipart/alternative; boundary=\"b1\"";
    let plain = "Content-Type: text/plain; charset=UTF-8";
    let mailbox = mailbox(vec![
        mail("Q4 roadmap", plain, b"We launch MuseImapConnector77 next week."),
        mail(&format!("=?UTF-8?B?{}?=\r\n =?UTF-8?B?{}?=", BASE64.encode("关于明年华东区域仓库"), BASE64.encode("搬迁计划的通知")), in_two,
            &both("预算评审改到周四下午三点。", "<p>预算评审改到<b>周四</b>下午三点。</p>")),
        mail("Contract", "Content-Type: text/plain; charset=GBK\r\nContent-Transfer-Encoding: base64", b"us/NrL2r1NrUwrXXtb3G2qOsx+u+ob/s0PjHqaGj"), // 合同将在月底到期，请尽快续签。
        mail("Menu", "Content-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: quoted-printable", b"<style>p{color:red}</style><p>Caf=C3=A9 Aurora opens at nine</p>"),
        // The same kinds of mail, each with a secret that only decoding brings to light.
        mail("Hello", in_two, &both("Your verification code is 849201.", "<p>Your verification code is <b>849201</b>.</p>")),
        mail("Hello", "Content-Type: text/html; charset=UTF-8\r\nContent-Transfer-Encoding: base64", BASE64.encode("<p>您的验证码是 <b>482913</b>，五分钟内有效。</p>").as_bytes()),
        mail("Account", plain, b"Click https://example.com/reset-password?token=supersecret999 to reset your password."),
    ]);
    let source = |password: &str| json!({"id": "mail", "name": "Work mail", "kind": "imap", "location": format!("imap+test://127.0.0.1:{}/INBOX", mailbox.port),
        "accessPolicy": "defaultEnabled", "privacy": "allow-cloud-context", "metadata": {"username": "me@corp.example", "mailbox": "INBOX"}, "appPassword": password});

    // A refused sign-in is told in the language of the page, and the password stays in the vault.
    let refused = app.http.post(format!("{}/api/data-sources", app.base)).header("Origin", &app.base).header("Accept-Language", "zh-CN")
        .json(&source("wrong")).send().unwrap().text().unwrap();
    assert!(refused.contains("邮箱服务器拒绝了登录，请检查邮箱地址和应用专用密码。"), "{refused}");
    let listed = app.web(Method::GET, "/api/data-sources", Value::Null);
    let revision = listed["data_sources"][0]["revision"].clone();
    assert_eq!(listed["data_sources"][0]["lastError"], "邮箱服务器拒绝了登录，请检查邮箱地址和应用专用密码。");
    let mut fixed = source(mailbox.password);
    fixed["expected_revision"] = revision;
    let saved = app.web(Method::PATCH, "/api/data-sources/mail", fixed);
    assert_eq!(saved["probe"]["messageCount"], 7, "{saved}");
    assert!(!saved.to_string().contains(mailbox.password), "{saved}");

    let indexed = app.web(Method::POST, "/api/data-sources/mail/index", json!({}));
    assert_eq!(indexed["ok"], true, "{indexed}");
    let kept = || app.store.search_doc_chunks(Some(&["mail".into()]), "email", 50).unwrap().iter().map(|hit| hit.content.clone()).collect::<Vec<_>>().join("\n");
    for (query, content) in [("MuseImapConnector77", "next week"), ("预算评审", "关于明年华东区域仓库搬迁计划的通知"), ("合同将在月底到期", "请尽快续签"), ("Aurora", "Café Aurora opens at nine")] {
        let hits = search(&app, &found, query);
        assert!(hits["hits"].as_array().is_some_and(|hits| hits.iter().any(|hit| hit["content"].as_str().unwrap().contains(content))), "{query}: {hits}");
    }
    for secret in ["849201", "482913", "supersecret999", &BASE64.encode("Your verification code is 849201."), "color:red"] {
        assert_eq!(search(&app, &found, secret)["count"], 0, "{secret}");
        assert!(!kept().contains(secret), "{secret}");
    }
    let record: Value = app.store.get_module_record(nola_modules::data_sources::KIND_DATA_SOURCE, "mail").unwrap().unwrap();
    assert_eq!(record["metadata"]["redacted_security_emails"], 3, "{record}");

    // The connection drops while the mailbox is read again. What was there stays.
    mailbox.lose_after.store(1, Ordering::SeqCst);
    let failed = app.http.post(format!("{}/api/data-sources/mail/index", app.base)).header("Origin", &app.base).json(&json!({})).send().unwrap();
    assert!(!failed.status().is_success());
    assert_eq!(search(&app, &found, "Aurora")["count"], 1);
}

#[test]
fn a_new_source_is_found_by_its_first_search_e2e() {
    let app = App::new();
    let (model, found) = searching_model();
    app.models_at(&model, [64_000, 64_000]);
    let nothing = search(&app, &found, "Heron");
    assert!(nothing["note"].as_str().is_some_and(|note| !note.is_empty()), "the model must learn that no source is turned on: {nothing}");

    let folder = app.suite.workspace_root.join("handbook");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("rules.md"), "Project Heron ships on Tuesdays.").unwrap();
    app.web(Method::POST, "/api/data-sources", json!({"id": "handbook", "name": "Handbook", "kind": "localFolder", "location": folder, "accessPolicy": "defaultEnabled", "privacy": "allow-cloud-context"}));
    // Nobody pressed "index". The search does it.
    let hits = search(&app, &found, "Heron");
    assert_eq!(hits["count"], 1, "{hits}");
    assert_eq!(hits["searched_sources"], 1, "{hits}");
}

#[test]
fn a_large_folder_is_searched_in_chinese_and_only_changes_are_read_again_e2e() {
    let app = App::new();
    let (model, found) = searching_model();
    app.models_at(&model, [64_000, 64_000]);
    let folder = app.suite.workspace_root.join("制度");
    std::fs::create_dir_all(folder.join("财务")).unwrap();
    let write = |name: &str, content: &[u8]| std::fs::write(folder.join(name), content).unwrap();
    write("财务/报销制度.md", "# 报销制度\n\n员工出差回来以后，请在三十天内提交报销单，由部门经理审批。\n酒店每晚不超过六百元。\n".as_bytes());
    write("vpn.md", "连接公司网络需要先安装客户端，VPN账号就是工号。".as_bytes());
    // 会议改到周四下午三点，请提前准备季度预算。(Windows Notepad of a Chinese system)
    write("旧笔记.txt", &BASE64.decode("u+HS6bjEtb3W3MvEz8LO58j9teOjrMfrzOHHsNe8sbi8vrbI1KTL46GjDQo=").unwrap());
    write("长文.txt", "灯塔计划说明 ".repeat(40_000).as_bytes());
    write("camera.log", &vec![b'x'; (24 << 20) + 1]);
    for n in 0..2_100 { write(&format!("note-{n:04}.md"), format!("Item number{n}end").as_bytes()); }
    app.web(Method::POST, "/api/data-sources", json!({"id": "rules", "name": "制度", "kind": "localFolder", "location": folder, "accessPolicy": "defaultEnabled", "privacy": "allow-cloud-context"}));

    let top = |query: &str| {
        let hits = search(&app, &found, query);
        (hits["hits"][0]["path"].as_str().unwrap_or_default().to_owned(), hits)
    };
    for (question, path) in [
        ("报销单要在多少天内提交", "财务/报销制度.md"), ("出差 报销 期限", "财务/报销制度.md"), ("酒店标准", "财务/报销制度.md"),
        ("VPN账号是什么", "vpn.md"), ("季度预算什么时候准备", "旧笔记.txt"), ("number2099end", "note-2099.md"),
    ] {
        let (first, hits) = top(question);
        assert_eq!(first, path, "{question}: {hits}");
        let missing = hits["indexed_in_part"][0]["missing"].as_str().unwrap_or_default();
        assert!(missing.contains("1 file(s) larger than 24 MB") && missing.contains("only a part is indexed"), "{hits}");
    }
    let listed = app.http.get(format!("{}/api/data-sources", app.base)).header("Origin", &app.base).header("Accept-Language", "zh-CN").send().unwrap().json::<Value>().unwrap();
    assert_eq!(listed["data_sources"][0]["indexReport"], "已收录 2104 个文档。超过 24 MB 未收录：1 个。内容过长，只收录了一部分：1 个。", "{listed}");

    // One file is written again, one goes. Nothing else is read a second time.
    let read_at = |query: &str| app.store.search_doc_chunks(Some(&["rules".into()]), query, 1).unwrap()[0].updated_at_ms;
    let before = read_at("number7end");
    write("vpn.md", "企鹅计划在三月启动。".as_bytes());
    std::fs::remove_file(folder.join("note-2099.md")).unwrap();
    let (first, hits) = top("企鹅计划");
    assert_eq!(first, "vpn.md", "{hits}");
    assert_eq!(search(&app, &found, "number2099end")["count"], 0);
    assert_eq!(search(&app, &found, "工号")["count"], 0);
    assert_eq!(read_at("number7end"), before);
    assert!(read_at("企鹅计划") > before);

    // An older Nola on the same data writes the whole index and keeps no list of files.
    let kind = nola_modules::data_sources::KIND_DATA_SOURCE;
    let mut record: Value = app.store.get_module_record(kind, "rules").unwrap().unwrap();
    record["metadata"]["indexed_at_ms"] = json!(record["metadata"]["indexed_at_ms"].as_i64().unwrap() + 1);
    app.store.put_module_record(kind, "rules", &record).unwrap();
    assert_eq!(top("酒店标准").0, "财务/报销制度.md");
    assert!(read_at("number7end") > before, "an index of another version is built anew");
}

#[test]
fn a_database_source_holds_its_newest_rows_e2e() {
    let app = App::new();
    let (model, found) = searching_model();
    app.models_at(&model, [64_000, 64_000]);
    let file = app.suite.workspace_root.join("orders.sqlite");
    let made = std::process::Command::new("python3").args(["-c", "import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute('CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT)')
c.executemany('INSERT INTO orders (note) VALUES (?)', ((f'order{n}end ' + ('很长的备注' * 60) + f' tail{n}end',) for n in range(1200)))
c.execute('CREATE VIEW latest AS SELECT note FROM orders WHERE id = 1200')
c.commit()"]).arg(&file).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    app.web(Method::POST, "/api/data-sources", json!({"id": "orders", "name": "Orders", "kind": "sqlite", "location": file, "accessPolicy": "defaultEnabled", "privacy": "allow-cloud-context"}));
    let hits = search(&app, &found, "tail1199end");
    assert!(hits["count"].as_u64().unwrap() >= 1, "{hits}");
    assert!(hits["indexed_in_part"][0]["missing"].as_str().is_some_and(|text| text.starts_with("1 document(s) or table(s)")), "{hits}");
    assert_eq!(search(&app, &found, "order3end")["count"], 0);
}
