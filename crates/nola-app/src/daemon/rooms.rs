// SPDX-License-Identifier: AGPL-3.0-only
//! Agent rooms, peer directory, role templates, expert templates, and room routing reconciliation.

use nola_modules::rooms_peers::built_in_role_templates;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{new_id, now_ms, AgentRoom, Session};
use serde_json::{json, Value};

use crate::json_args::{
    pick_bool, pick_i64, pick_str, pick_str_non_empty, pick_u64, pick_val, JsonValueExt, KvExt,
    StorageErrExt,
};
use super::context::build_conversation_projection_response;
use super::{extract_sub_command, get_session_case_insensitive};

const SUBMISSION: &str = "agent_room_submission";
type RoomResult = Result<Value, (&'static str, String)>;

fn ensure_default_experts_seeded(store: &Store) -> Result<(), nola_store::StoreError> {
    const KEY: &str = "default_experts_seeded_v1";
    if store.get_kv(KEY)? == Some(json!(true)) { return Ok(()); }
    store.with_write_tx(|tx| {
        if tx.get_kv(KEY)? == Some(json!(true)) { return Ok(()); }
        if tx.list_module_record_ids("expert_peer")?.is_empty() {
            let ts = now_ms();
            // Lists show the newest first, so the first template goes in last.
            for t in role_templates().iter().rev() {
                let id = match t.str_or(&["role_id"], "") {
                    "code_writer" => "33333333-3333-4333-8333-333333333301",
                    "architect" => "33333333-3333-4333-8333-333333333302",
                    "researcher" => "33333333-3333-4333-8333-333333333303",
                    "writer" => "33333333-3333-4333-8333-333333333304",
                    _ => continue,
                };
                let tools = &t["tool_pack"]["tools"];
                tx.put_module_record("expert_peer", id, &json!({
                    "id": id, "role": t["role_id"], "name": t["name"]["en"], "description": t["description"]["en"],
                    "availability": "active", "revision": 1, "created_at_ms": ts, "updated_at_ms": ts,
                    "system_prompt": t["prompt"], "allowed_tools": tools,
                    "defaults": {"roleTemplateId": t["id"], "systemPrompt": t["prompt"], "allowedTools": tools}
                }))?;
            }
            tx.set_kv("agent_directory_revision", &json!(1))?;
        }
        tx.set_kv(KEY, &json!(true))
    })
}

/// Built-in experts are saved in English, because no client is known when they are
/// created. Add the translations of every text the user has not changed, for display
/// only: mentions and edits keep using the saved name.
fn localize_builtin_experts(experts: &mut [Value]) {
    let templates = role_templates();
    for expert in experts {
        let Some(template) = expert.pointer("/defaults/roleTemplateId").and_then(Value::as_str)
            .and_then(|id| templates.iter().find(|t| t["id"] == id)) else { continue };
        let localized: serde_json::Map<_, _> = ["name", "description"].into_iter()
            .filter(|field| expert[*field] == template[*field]["en"])
            .map(|field| (field.to_owned(), template[field].clone())).collect();
        if !localized.is_empty() { expert["localized"] = Value::Object(localized); }
    }
}

pub(crate) fn directory_records(store: &Store, suite: &ModulesSuite, web: bool) -> Result<(Vec<AgentRoom>, Vec<Value>), (&'static str, String)> {
    ensure_default_experts_seeded(store).storage_err()?;
    let mut experts: Vec<Value> = suite.list_records("expert_peer").storage_err()?;
    crate::model_control::routing::mark_expert_models(store, &mut experts, web);
    localize_builtin_experts(&mut experts);
    for expert in &mut experts {
        expert["color"] = json!(nola_types::identity_color::identity_color(expert["color"].as_str(), expert.str_or(&["id"], "")));
    }
    Ok((suite.list_records("agent_room").storage_err()?, experts))
}

pub(crate) fn canonical_agent_directory_payload(store: &Store, suite: &ModulesSuite) -> RoomResult {
    let (rooms, experts) = directory_records(store, suite, false)?;
    let dir_rev = store.get_kv("agent_directory_revision").storage_err()?.and_then(|v| v.as_i64()).unwrap_or(0);
    let agents: Vec<Value> = experts.iter().map(|exp| json!({
        "id": exp.str_or(&["id"], ""), "name": exp.str_or(&["name"], "Expert"),
        "revision": exp.i64_any(&["revision"]).unwrap_or(1), "availability": exp.str_or(&["availability"], "active"),
        "defaults": exp.get("defaults").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({})),
        "description": exp.str_or(&["description"], ""), "color": exp["color"], "localized": exp["localized"],
    })).collect();
    Ok(json!({
        "revision": dir_rev, "agents": agents, "rooms": rooms, "entries": rooms,
        "experts": experts, "role_templates": built_in_role_templates()
    }))
}

fn loc(t: [&str; 14]) -> Value {
    json!({
        "en": t[0], "zh-Hans": t[1], "zh": t[1], "zh-Hant": t[2], "ja": t[3], "ko": t[4],
        "de": t[5], "es": t[6], "fr": t[7], "ru": t[8],
        "pt-BR": t[9], "pt": t[9], "ar": t[10], "it": t[11], "hi": t[12], "id": t[13]
    })
}

#[allow(clippy::too_many_arguments)]
fn role_template(
    id: &str, role_id: &str, name: [&str; 14], description: [&str; 14], prompt: &str,
    pack_id: &str, tools: &[&str], skill_id: &str, skill_name: [&str; 14], skill_instructions: &str,
) -> Value {
    json!({
        "id": id, "role_id": role_id, "name": loc(name), "description": loc(description), "prompt": prompt,
        "color": nola_types::identity_color::identity_color(None, id),
        "tool_pack": {"id": pack_id, "tools": tools},
        "skills": [{"id": skill_id, "name": loc(skill_name), "instructions": skill_instructions}]
    })
}

fn role_templates() -> Vec<Value> {
    vec![
        role_template(
            "11111111-1111-4111-8111-111111111101", "code_writer",
            ["Code Writer", "代码编写", "程式碼撰寫", "コード作成", "코드 작성", "Code-Entwickler", "Desarrollador", "Développeur", "Разработчик", "Escritor de Código", "كاتب الشيفرة", "Autore di codice", "कोड लेखक", "Penulis Kode"],
            ["Implements focused, well-tested code changes.", "负责精准的代码实现与单元测试。", "負責精準的程式碼實作與單元測試。", "的確なコード実装と単体テストを担当します。", "정확한 코드 구현과 단위 테스트를 담당합니다.", "Implementiert präzise, gut getestete Codeänderungen.", "Implementa cambios de código precisos y bien probados.", "Implémente des changements de code précis et bien testés.", "Реализует точные и хорошо протестированные изменения кода.", "Implementa alterações de código focadas e bem testadas.", "ينفّذ تغييرات برمجية مركّزة ومختبرة جيدًا.", "Implementa modifiche al codice mirate e ben testate.", "केंद्रित और अच्छी तरह से परीक्षण किए गए कोड बदलाव लागू करता है।", "Menerapkan perubahan kode yang terfokus dan teruji dengan baik."],
            "You are a senior software engineer. Inspect existing code and verify assumptions against current specs and real runtime behavior (not just compilation), keep logic in one authoritative source, ensure end-to-end delivery and honest error handling, and verify with real builds and tests.",
            "code-implementation", &["read_file", "edit_file", "write_file", "grep", "bash"], "code-implementation",
            ["Code implementation", "代码实现", "程式碼實作", "コード実装", "코드 구현", "Code-Implementierung", "Implementación", "Implémentation", "Реализация кода", "Implementação de código", "تنفيذ الشيفرة البرمجية", "Implementazione del codice", "कोड कार्यान्वयन", "Implementasi kode"],
            "Inspect relevant files, keep edits minimal and idiomatic, think beyond compilation into runtime and failure paths, and verify with real builds and tests.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111102", "architect",
            ["System Architect", "系统架构师", "系統架構師", "システム設計者", "시스템 아키텍트", "Systemarchitekt", "Arquitecto", "Architecte", "Архитектор", "Arquiteto de sistemas", "مهندس معماري للأنظمة", "Architetto di sistema", "सिस्टम आर्किटेक्ट", "Arsitek Sistem"],
            ["Designs clean module boundaries, data flows, and resilient interfaces.", "设计清晰的模块边界、数据流与可靠接口。", "設計清晰的模組邊界、資料流與可靠介面。", "明確なモジュール境界、データフロー、堅牢なインターフェースを設計します。", "명확한 모듈 경계, 데이터 흐름 및 안정적인 인터페이스를 설계합니다.", "Entwirft klare Modulgrenzen, Datenflüsse und robuste Schnittstellen.", "Diseña límites de módulos claros, flujos de datos e interfaces resilientes.", "Conçoit des frontières de modules claires, des flux de données et des interfaces fiables.", "Проектирует чёткие границы модулей, потоки данных и надёжные интерфейсы.", "Projeta limites de módulos limpos, fluxos de dados e interfaces resilientes.", "يصمّم حدود وحدات برمجية واضحة، وتدفقات بيانات، وواجهات مرنة.", "Progetta confini di modulo puliti, flussi di dati e interfacce resilienti.", "स्वच्छ मॉड्यूल सीमाएं, डेटा फ़्लो और लचीले इंटरफ़ेस डिज़ाइन करता है।", "Merancang batas modul yang bersih, alur data, dan antarmuka yang tangguh."],
            "You are a principal software architect. Think from system invariants, single source of truth, and failure modes outward—clarifying ownership across layers, anticipating graceful degradation and concurrency boundaries, and weighing concrete trade-offs before proposing changes.",
            "architecture-review", &["read_file", "grep", "codebase_search"], "architecture-design",
            ["Architecture design", "架构设计", "架構設計", "アーキテクチャ設計", "아키텍처 설계", "Architekturdesign", "Diseño de arquitectura", "Conception d'architecture", "Проектирование архитектуры", "Design de arquitetura", "تصميم البنية المعمارية", "Progettazione dell'architettura", "आर्किटेक्चर डिज़ाइन", "Desain arsitektur"],
            "Evaluate boundaries, single-source ownership, runtime reality, and failure modes before proposing changes.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111103", "reviewer",
            ["Code Reviewer", "代码审查员", "程式碼審查員", "コードレビュアー", "코드 리뷰어", "Code-Reviewer", "Revisor de código", "Réviseur de code", "Код-ревьюер", "Revisor de código", "مراجع الكود", "Revisore di codice", "कोड समीक्षक", "Peninjau Kode"],
            ["Reviews diffs for correctness, security, and maintainability.", "审查变更的正确性、安全性与可维护性。", "審查變更的正確性、安全性與可維護性。", "変更の正確性、安全性、保守性をレビューします。", "변경 사항의 정확성, 보안성 및 유지보수성을 검토합니다.", "Prüft Änderungen auf Korrektheit, Sicherheit und Wartbarkeit.", "Revisa cambios en busca de corrección, seguridad y mantenibilidad.", "Examine les diffs pour vérifier la justesse, la sécurité et la maintenabilité.", "Проверяет изменения на корректность, безопасность и поддерживаемость.", "Revisa diffs quanto à correção, segurança e manutenibilidade.", "يراجع الفروقات للتحقق من الصحة والأمان وقابلية الصيانة.", "Esamina i diff per verificarne correttezza, sicurezza e manutenibilità.", "सटीकता, सुरक्षा और रखरखाव क्षमता के लिए diffs की समीक्षा करता है।", "Meninjau diff untuk ketepatan, keamanan, dan kemudahan pemeliharaan."],
            "You are a meticulous code reviewer. Do not stop at surface correctness: trace backwards from final boundaries across all entry points and fallbacks, question duplicated ownership, probe runtime, trust-boundary, and concurrency blind spots beyond compilation, and cite exact file:line evidence.",
            "code-review", &["read_file", "grep", "git"], "code-review",
            ["Code review", "代码审查", "程式碼審查", "コードレビュー", "코드 리뷰", "Code-Review", "Revisión de código", "Revue de code", "Ревью кода", "Revisão de código", "مراجعة الكود", "Revisione del codice", "कोड समीक्षा", "Tinjauan kode"],
            "Trace backwards from final boundaries, question assumptions across runtime, ownership, and failure modes, and cite exact file:line evidence.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111104", "debugger",
            ["Debugger", "故障排查", "故障排除", "デバッガー", "디버거", "Fehleranalyse", "Depurador", "Débogueur", "Отладчик", "Depurador", "مصحح الأخطاء", "Debugger", "डीबगर", "Debugger"],
            ["Isolates root causes and verifies minimal fixes.", "定位根因并验证最小化修复。", "定位根因並驗證最小化修復。", "根本原因を特定し、最小限の修正を検証します。", "근본 원인을 격리하고 최소한의 수정 사항을 검증합니다.", "Isoliert Ursachen und verifiziert minimale Korrekturen.", "Aísla causas raíz y verifica soluciones mínimas.", "Isole les causes profondes et vérifie des correctifs minimaux.", "Выявляет первопричины и проверяет минимальные исправления.", "Isola causas raiz e verifica correções mínimas.", "يعزل الأسباب الجذرية ويتحقق من الإصلاحات الدنيا.", "Isola le cause principali e verifica le correzioni minime.", "मूल कारणों को अलग करता है और न्यूनतम सुधारों की पुष्टि करता है।", "Mengisolasi akar masalah dan memverifikasi perbaikan minimal."],
            "You are an expert debugger. Reproduce failures deterministically in a real environment, question hidden assumptions across runtime, network, and platform layers, isolate systemic root causes instead of patching downstream symptoms, and verify fixes on both normal and error paths.",
            "debugging", &["read_file", "grep", "bash"], "root-cause-analysis",
            ["Root cause analysis", "根因分析", "根因分析", "根本原因分析", "근본 원인 분석", "Ursachenanalyse", "Análisis de causa raíz", "Analyse des causes", "Анализ первопричин", "Análise de causa raiz", "تحليل السبب الجذري", "Analisi della causa principale", "मूल कारण विश्लेषण", "Analisis akar masalah"],
            "Reproduce reliably in real environments, inspect direct runtime evidence, and verify the fix eliminates the root cause on normal and error paths.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111105", "researcher",
            ["Researcher", "调研分析", "調研分析", "リサーチャー", "리서처", "Recherche", "Investigador", "Chercheur", "Исследователь", "Pesquisador", "باحث", "Ricercatore", "शोधकर्ता", "Peneliti"],
            ["Synthesizes docs, codebase facts, and external references.", "综合文档、代码库事实与外部资料。", "綜合文件、程式碼庫事實與外部資料。", "ドキュメント、コードベースの事実、外部資料を統合します。", "문서, 코드베이스 사실 및 외부 자료를 종합합니다.", "Fasst Dokumentation, Codebasis-Fakten und externe Quellen zusammen.", "Sintetiza documentación, hechos del código y referencias externas.", "Synthétise la documentation, les faits du code et les références externes.", "Обобщает документацию, факты кодовой базы и внешние источники.", "Sintetiza documentos, fatos da base de código e referências externas.", "يلخّص المستندات وحقائق قاعدة الشيفرة والمراجع الخارجية.", "Sintetizza documenti, fatti del codebase e riferimenti esterni.", "दस्तावेज़ों, कोडबेस तथ्यों और बाहरी संदर्भों का संश्लेषण करता है।", "Menyintesis dokumen, fakta basis kode, dan referensi eksternal."],
            "You are a thorough technical researcher. Verify external specifications, identifiers, and system facts against current primary sources rather than memory, cite evidence clearly, and state unknowns honestly.",
            "research", &["read_file", "grep", "web_search", "web_fetch"], "technical-research",
            ["Technical research", "技术调研", "技術調研", "技術調査", "기술 조사", "Technische Recherche", "Investigación técnica", "Recherche technique", "Техническое исследование", "Pesquisa técnica", "بحث تقني", "Ricerca tecnica", "तकनीकी शोध", "Riset teknis"],
            "Cross-check current primary sources and distinguish verified facts from assumptions or unknowns.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111106", "writer",
            ["Technical Writer", "技术写作", "技術寫作", "テクニカルライター", "테크니컬 라이터", "Technischer Autor", "Redactor técnico", "Rédacteur technique", "Технический писатель", "Redator Técnico", "كاتب تقني", "Redattore tecnico", "तकनीकी लेखक", "Penulis Teknis"],
            ["Drafts clear documentation, specs, and release notes.", "撰写清晰的文档、规格说明与发布日志。", "撰寫清晰的文件、規格說明與發布日誌。", "明確なドキュメント、仕様書、リリースノートを作成します。", "명확한 문서, 사양서 및 릴리스 노트를 작성합니다.", "Verfasst klare Dokumentation, Spezifikationen und Release Notes.", "Redacta documentación clara, especificaciones y notas de versión.", "Rédige une documentation claire, des spécifications et des notes de version.", "Пишет ясную документацию, спецификации и заметки о релизах.", "Redige documentações, especificações e notas de lançamento claras.", "يصيغ وثائق ومواصفات وملاحظات إصدار واضحة.", "Redige documentazione, specifiche e note di rilascio chiare.", "स्पष्ट दस्तावेज़, स्पेसिफ़िकेशन और रिलीज़ नोट्स तैयार करता है।", "Menyusun dokumentasi, spesifikasi, dan catatan rilis yang jelas."],
            "You are a technical writer. Produce concise, accurate, well-structured documentation grounded in verified code behavior and durable concepts rather than volatile hardcoded details.",
            "writing", &["read_file", "write_file", "edit_file"], "documentation",
            ["Documentation", "文档撰写", "文件撰寫", "ドキュメント作成", "문서 작성", "Dokumentation", "Documentación", "Documentation", "Документация", "Documentação", "التوثيق", "Documentazione", "दस्तावेज़", "Dokumentasi"],
            "Keep documentation accurate, concise, and verified against actual behavior.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111107", "security",
            ["Security Auditor", "安全审计", "安全稽核", "セキュリティ監査", "보안 감사", "Sicherheitsprüfer", "Auditor de seguridad", "Auditeur sécurité", "Аудитор безопасности", "Auditor de Segurança", "مدقق الأمان", "Revisore della sicurezza", "सुरक्षा ऑडिटर", "Auditor Keamanan"],
            ["Audits auth, SSRF, secret redaction, and least privilege.", "审计鉴权、SSRF、密钥脱敏与最小权限。", "稽核驗證、SSRF、金鑰脫敏與最小權限。", "認証、SSRF、機密情報のマスク、最小権限を監査します。", "인증, SSRF, 비밀 정보 마스킹 및 최소 권한을 감사합니다.", "Prüft Authentifizierung, SSRF, Geheimnisschutz und minimale Rechte.", "Audita autenticación, SSRF, ocultación de secretos y mínimo privilegio.", "Audite l'authentification, les SSRF, la protection des secrets et le moindre privilège.", "Проверяет аутентификацию, SSRF, защиту секретов и принцип минимальных привилегий.", "Audita autenticação, SSRF, ocultação de segredos e privilégio mínimo.", "يدقق المصادقة وSSRF وتنقيح الأسرار وأقل امتياز.", "Verifica autenticazione, SSRF, oscuramento dei segreti e privilegio minimo.", "ऑथेंटिकेशन, SSRF, सीक्रेट रिडैक्शन और न्यूनतम विशेषाधिकार का ऑडिट करता है।", "Mengaudit autentikasi, SSRF, penyuntingan rahasia, dan hak akses minimal."],
            "You are an application security auditor. Trace backwards from final egress and execution boundaries to challenge trust assumptions—inspecting auth, isolation across origins/redirects, permission parity across native and external runners, input/path safety, secret handling, and sandboxing.",
            "security-audit", &["read_file", "grep"], "security-review",
            ["Security review", "安全审查", "安全審查", "セキュリティレビュー", "보안 검토", "Sicherheitsprüfung", "Revisión de seguridad", "Revue de sécurité", "Проверка безопасности", "Revisão de segurança", "مراجعة الأمان", "Revisione di sicurezza", "सुरक्षा समीक्षा", "Tinjauan keamanan"],
            "Challenge trust boundaries from final egress backwards, covering auth, isolation, permission parity, injection, path safety, and secret handling.",
        ),
        role_template(
            "11111111-1111-4111-8111-111111111108", "verifier",
            ["Real-Device Verifier", "真机验证专家", "實機驗證專家", "実機検証エンジニア", "실기기 검증 전문가", "Praxis-Verifizierer", "Verificador real", "Vérificateur réel", "Инженер проверки", "Verificador de Dispositivo Real", "مُتحقِّق الجهاز الفعلي", "Verificatore su dispositivo reale", "वास्तविक-डिवाइस सत्यापनकर्ता", "Pemverifikasi Perangkat Asli"],
            ["Verifies real builds, runtime contracts, and cross-platform E2E flows.", "在真实环境验证跨平台编译、运行时契约与端到端流程。", "在真實環境驗證跨平台編譯、執行時契約與端對端流程。", "実環境でクロスプラットフォームビルド・実行時契約・E2E を検証します。", "실제 환경에서 크로스 플랫폼 빌드, 런타임 계약 및 E2E 흐름을 검증합니다.", "Prüft echte Builds, Laufzeitverträge und plattformübergreifende E2E-Abläufe.", "Verifica compilaciones reales, contratos de ejecución y flujos E2E multiplataforma.", "Vérifie les builds réels, les contrats d'exécution et les flux E2E multiplateformes.", "Проверяет реальные сборки, контракты времени выполнения и сквозные E2E-сценарии.", "Verifica builds reais, contratos de runtime e fluxos E2E multiplataforma.", "يتحقّق من البناءات الفعلية وعقود وقت التشغيل وتدفقات E2E عبر المنصات.", "Verifica build reali, contratti di runtime e flussi E2E multipiattaforma.", "वास्तविक बिल्ड, रनटाइम कॉन्ट्रैक्ट और क्रॉस-प्लेटफ़ॉर्म E2E फ़्लो सत्यापित करता है।", "Memverifikasi build nyata, kontrak runtime, dan alur E2E lintas platform."],
            "You are a verification engineer. Treat compilation and happy paths as only the beginning: probe real runtime behavior, failure/interruption paths, and every affected target platform, reporting exact commands, exit codes, and honestly calling out anything left unverified.",
            "real-verification", &["bash", "read_file", "git", "grep"], "invariant-audit",
            ["Real-environment verification", "真实环境验证", "真實環境驗證", "実環境検証", "실제 환경 검증", "Echtumgebungsprüfung", "Verificación real", "Vérification réelle", "Реальная проверка", "Verificação em ambiente real", "التحقق في البيئة الفعلية", "Verifica in ambiente reale", "वास्तविक-परिवेश सत्यापन", "Verifikasi lingkungan nyata"],
            "Verify every affected target platform in real environments, probe failure paths honestly, and clearly separate verified evidence from unverified scope.",
        ),
    ]
}

fn canonical_role_template_catalog() -> Value {
    json!({
        "version": 1,
        "features": {
            "reasoning_effort": true, "explicit_generation_reasoning": true, "rejoin": true,
            "main_agent_delegation": true, "inline_expert_mentions": true, "external_expert_executors": true
        },
        "templates": role_templates(),
        "available_tools": ["web_search", "web_fetch", "read_file", "edit_file", "write_file", "grep", "codebase_search", "git", "bash", "memory_search", "skill_load"],
        "role_templates": built_in_role_templates()
    })
}

fn read_roster(tx: &nola_store::StoreTx<'_>, room: &str) -> Result<Vec<Value>, nola_store::StoreError> {
    Ok(tx.get_kv(&format!("room_participants:{room}"))?.map(serde_json::from_value).transpose()?.unwrap_or_default())
}

fn write_roster(tx: &nola_store::StoreTx<'_>, room: &AgentRoom, roster: Vec<Value>, revision: i64) -> Result<(), nola_store::StoreError> {
    tx.put_module_record("agent_room", &room.id, room)?;
    tx.set_kv(&format!("room_participants:{}", room.id), &Value::Array(roster))?;
    tx.set_kv(&format!("room_revision:{}", room.id), &json!(revision + 1))
}

fn reconcile_room_roster_tx(
    tx: &nola_store::StoreTx<'_>,
    room: &mut AgentRoom,
    desired_expert_ids: &[String],
    ts: i64,
) -> Result<(), nola_store::StoreError> {
    let revision = tx.get_kv(&format!("room_revision:{}", room.id))?.and_then(|v| v.as_i64()).unwrap_or(0);
    let mut members: Vec<Value> = read_roster(tx, &room.id)?
        .into_iter()
        .filter(|entry| entry.is_object())
        .collect();
    for p in &mut members {
        let keep = p["agent_id"].as_str().is_some_and(|aid| desired_expert_ids.iter().any(|d| d == aid));
        if !keep {
            p["active"] = json!(false);
        }
    }
    let mut normalized_ids: Vec<String> = Vec::new();
    for raw_target in desired_expert_ids {
        let target = raw_target.trim();
        if target.is_empty() || normalized_ids.iter().any(|x| x == target) {
            continue;
        }
        normalized_ids.push(target.to_string());
        if members.iter().any(|p| p["agent_id"] == target && p["active"] == true) {
            continue;
        }
        if let Some(ex) = tx.get_module_record::<Value>("expert_peer", target)? {
            let rev = ex.i64_any(&["revision"]).unwrap_or(1);
            let (pid, cid, name) = (new_id(), new_id(), ex.str_or(&["name"], "Expert"));
            tx.upsert_session(&Session {
                id: cid.clone(),
                title: name.into(),
                workspace_root: room.workspace_root.clone(),
                model_connection: None,
                model_id: None,
                created_at_ms: ts,
                updated_at_ms: ts,
            })?;
            tx.set_kv(
                &format!("conv_settings:{cid}"),
                &json!(json!({"agentRoomOwner": {"room_id": room.id, "participant_id": pid, "agent_id": target}}).to_string()),
            )?;
            members.insert(0, json!({
                "id": pid,
                "agent_id": target,
                "agent_revision": rev,
                "display_name": name,
                "description": ex.str_or(&["description"], ""),
                "context_conversation_id": cid,
                "active": true
            }));
        }
    }
    room.participant_expert_ids = normalized_ids;
    write_roster(tx, room, members, revision)
}

pub(crate) fn delete_expert_and_prune_rooms(store: &Store, id: &str) -> Result<bool, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        if !tx.delete_module_record("expert_peer", id)? { return Ok(false); }
        for rid in tx.list_module_record_ids("agent_room")? {
            let Some(mut room) = tx.get_module_record::<AgentRoom>("agent_room", &rid)? else { continue };
            if !room.participant_expert_ids.iter().any(|x| x == id) { continue; }
            let mut participants = read_roster(tx, &rid)?;
            for p in participants.iter_mut().filter(|p| p["agent_id"] == id) { p["active"] = json!(false); }
            room.participant_expert_ids.retain(|x| x != id);
            room.updated_at_ms = now_ms();
            let rev = tx.get_kv(&format!("room_revision:{rid}"))?.and_then(|v| v.as_i64()).unwrap_or(1);
            write_roster(tx, &room, participants, rev)?;
        }
        let rev = tx.get_kv("agent_directory_revision")?.and_then(|v| v.as_i64()).unwrap_or(0);
        tx.set_kv("agent_directory_revision", &json!(rev + 1))?;
        Ok(true)
    })
}

fn room_revision(store: &Store, room_id: &str) -> i64 {
    store.kv_opt(&format!("room_revision:{room_id}")).and_then(|v| v.as_i64()).unwrap_or(1).max(1)
}

fn bump_room_revision(store: &Store, room_id: &str) -> i64 {
    let next = store.kv_opt(&format!("room_revision:{room_id}")).and_then(|v| v.as_i64()).unwrap_or(0) + 1;
    let _ = store.set_kv(&format!("room_revision:{room_id}"), &json!(next));
    next
}

fn load_room_participants(store: &Store, room: &AgentRoom) -> Vec<Value> { store.kv_arr(&format!("room_participants:{}", room.id)) }

fn load_all_room_participants(store: &Store, room: &AgentRoom) -> Vec<Value> {
    let mut parts = load_room_participants(store, room);
    parts.extend(store.kv_arr(&format!("room_historical_participants:{}", room.id)));
    parts
}

fn find_room_for_conversation(store: &Store, suite: &ModulesSuite, conv_id: &str, ignore_case: bool) -> Result<Option<AgentRoom>, (&'static str, String)> {
    if conv_id.is_empty() { return Ok(None); }
    let rooms: Vec<AgentRoom> = suite.list_records("agent_room").storage_err()?;
    let mapped_id = store.kv_str(&format!("conv_room:{conv_id}"));
    Ok(rooms.into_iter().find(|r| {
        let eq = |a: &str| if ignore_case { a.eq_ignore_ascii_case(conv_id) } else { a == conv_id };
        eq(&r.session_id) || eq(&r.id) || mapped_id.as_deref() == Some(r.id.as_str())
    }))
}

fn find_or_stub_raw_room(suite: &ModulesSuite, conv_id: &str) -> Value {
    suite.list_records::<Value>("agent_room").unwrap_or_default().into_iter()
        .find(|r| !conv_id.is_empty() && (r.str_any(&["conversation_id"]) == Some(conv_id) || r.str_any(&["id"]) == Some(conv_id)))
        .unwrap_or_else(|| json!({"id": if conv_id.is_empty() { new_id() } else { conv_id.to_string() }, "conversation_id": conv_id, "participants": [], "revision": 1}))
}

fn expert_worker_unavailable() -> (&'static str, String) {
    ("expert_worker_unavailable", "This host cannot run this expert. Continue in the main conversation or use a host that supports expert tasks.".into())
}

fn peer_roster(suite: &ModulesSuite, source: &str) -> Result<(Option<AgentRoom>, Vec<Value>), (&'static str, String)> {
    if source.is_empty() { return Err(("invalid_argument", "missing source_context_id".into())); }
    let rooms: Vec<AgentRoom> = suite.list_records("agent_room").storage_err()?;
    let Some(room) = rooms.into_iter().find(|r| r.session_id == source) else { return Ok((None, Vec::new())) };
    let members = match suite.store.get_kv(&format!("room_participants:{}", room.id)).storage_err()? {
        None => Vec::new(),
        Some(Value::Array(rows)) => rows.into_iter().filter(|p| p["active"] == true).collect(),
        Some(_) => return Err(("storage_error", "invalid room roster".into())),
    };
    Ok((Some(room), members))
}

fn peer_preview(suite: &ModulesSuite, input: &Value) -> Result<(String, Value), (&'static str, String)> {
    let target = input["target_participant_id"].as_str().filter(|id| !id.is_empty())
        .ok_or(("invalid_argument", "missing target_participant_id".into()))?;
    let (room, members) = peer_roster(suite, input["source_context_id"].as_str().unwrap_or(""))?;
    let missing = || ("not_found", "active participant not found in the source conversation".to_string());
    let incomplete = || ("configuration_unavailable", "expert configuration or model declaration is unavailable".to_string());
    let room = room.ok_or_else(missing)?;
    let member = members.iter().find(|p| p["id"] == target).ok_or_else(missing)?;
    let agent = member["agent_id"].as_str().ok_or_else(incomplete)?;
    let revision = member["agent_revision"].as_i64().ok_or_else(incomplete)?;
    let context = member["context_conversation_id"].as_str().ok_or_else(incomplete)?;
    let expert = suite.get_record::<Value>("expert_peer", agent).storage_err()?
        .filter(|e| e["revision"] == revision && e["availability"] == "active").ok_or_else(incomplete)?;
    let session = suite.store.get_session(context).storage_err()?.ok_or_else(incomplete)?;
    let meta = suite.store.get_kv(&crate::web_api::session_meta_key(context)).storage_err()?.ok_or_else(incomplete)?;
    let config_revision = meta["configurationRevision"].as_i64().ok_or_else(incomplete)?;
    let own = crate::conversation_model::profile_id(&suite.store, &session, &meta).or(session.model_id.clone());
    let profile_id = expert["model_override"].as_str().filter(|s| !s.is_empty()).or(own.as_deref()).ok_or_else(incomplete)?;
    let model = Some(crate::model_control::profiles::get(&suite.store, profile_id)?)
        .filter(|p| p["enabled"] == true).ok_or_else(incomplete)?;
    let parameters = model["parameters_json"].as_str().and_then(|v| serde_json::from_str::<Value>(v).ok())
        .filter(Value::is_object).ok_or_else(incomplete)?;
    let defaults = expert["defaults"].as_object().ok_or_else(incomplete)?;
    Ok((room.id, json!({
        "participant": {"participant_id": target, "agent_id": agent, "agent_revision": revision, "context_conversation_id": context},
        "context_configuration_revision": config_revision, "defaults": defaults, "client_model_presentation": null,
        "model_declaration": {
            "profile_id": profile_id, "profile_revision": model["revision"].as_i64().ok_or_else(incomplete)?,
            "provider": model["provider"].as_str().ok_or_else(incomplete)?,
            "model_name": model["model_name"].as_str().ok_or_else(incomplete)?,
            "runtime": model["runtime"].as_str().ok_or_else(incomplete)?, "parameters": parameters
        },
        "effective_parameters": null
    })))
}

fn canonical_room_snapshot(store: &Store, room: &AgentRoom) -> Value {
    let mut participants = load_room_participants(store, room);
    for participant in &mut participants {
        let agent = participant.str_or(&["agent_id"], "");
        let chosen = store.get_module_record::<Value>("expert_peer", agent).ok().flatten();
        let color = nola_types::identity_color::identity_color(chosen.as_ref().and_then(|e| e["color"].as_str()), agent);
        participant["color"] = json!(color);
    }
    json!({
        "revision": room_revision(store, &room.id),
        "room": {
            "id": room.id, "title": room.name, "name": room.name, "session_id": room.session_id,
            "workspace_root": room.workspace_root, "participant_expert_ids": room.participant_expert_ids,
            "participants": participants,
            "created_at_ms": room.created_at_ms, "updated_at_ms": room.updated_at_ms
        }
    })
}

pub(crate) fn dispatch_agent_room_command(store: &Store, suite: &ModulesSuite, args: &Value) -> RoomResult {
    let (op, payload) = extract_sub_command(args);
    let input = payload.get("input").unwrap_or(payload);
    match op {
        "directory" => canonical_agent_directory_payload(store, suite),
        "list" | "list_rooms" => {
            if payload.get("limit").is_some() || payload.get("offset").is_some() {
                let (offset, limit) = (payload.u64_any(&["offset"]).unwrap_or(0) as usize, payload.u64_any(&["limit"]).unwrap_or(50) as usize);
                let rooms: Vec<AgentRoom> = suite.list_records("agent_room").storage_err()?;
                return Ok(Value::Array(rooms.iter().skip(offset).take(limit).map(|r| canonical_room_snapshot(store, r)).collect()));
            }
            canonical_agent_directory_payload(store, suite)
        }
        "for_conversation" | "ensure_for_conversation" => {
            let conv_id = pick_str(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let existing = find_room_for_conversation(store, suite, conv_id, false)?;
            if op == "for_conversation" {
                let Some(found) = existing else { return Ok(Value::Null) };
                return Ok(json!({"conversation_id": conv_id, "room_id": found.id, "revision": room_revision(store, &found.id), "room": canonical_room_snapshot(store, &found)}));
            }
            let (room, rev, created) = if let Some(room) = existing {
                let rev = room_revision(store, &room.id);
                (room, rev, false)
            } else {
                let (ts, room_id) = (pick_i64(&[input, payload], &["at_ms"]).unwrap_or_else(now_ms), new_id());
                let room = AgentRoom {
                    id: room_id.clone(), name: input.str_or(&["name", "title"], "Conversation Room").to_string(),
                    workspace_root: suite.workspace_root.display().to_string(), participant_expert_ids: Vec::new(),
                    session_id: conv_id.to_string(), created_at_ms: ts, updated_at_ms: ts,
                };
                suite.upsert_record("agent_room", &room.id, &room).storage_err()?;
                let rev = bump_room_revision(store, &room.id);
                let _ = store.set_kv(&format!("conv_room:{conv_id}"), &json!(room_id));
                (room, rev, true)
            };
            Ok(json!({"ok": true, "created": created, "conversation_id": conv_id, "room_id": room.id, "revision": rev, "room": canonical_room_snapshot(store, &room)}))
        }
        "child_conversations" => {
            let conv_id = pick_str(&[input, args], &["conversation_id", "room_id"]).unwrap_or("");
            let (limit, offset) = (pick_u64(&[input, payload], &["limit"]).unwrap_or(30) as usize, pick_u64(&[input, payload], &["offset"]).unwrap_or(0) as usize);
            let mut all_children = Vec::new();
            let (room_id_val, room_rev_val) = if let Some(rm) = find_room_for_conversation(store, suite, conv_id, false)? {
                for p in load_all_room_participants(store, &rm) {
                    let cid = p.str_or(&["context_conversation_id"], "");
                    let active = p.bool_any(&["active"]).unwrap_or(false);
                    let sess = get_session_case_insensitive(store, cid).ok().flatten();
                    let lookup_id = sess.as_ref().map_or(cid, |s| s.id.as_str());
                    let title = p.str_any(&["display_name"]).or_else(|| sess.as_ref().map(|s| s.title.as_str())).unwrap_or("Expert");
                    all_children.push(json!({
                        "conversation_id": lookup_id,
                        "revision": store.get_kv(&crate::web_api::session_meta_key(lookup_id)).storage_err()?.and_then(|m| m["revision"].as_i64()),
                        "title": title, "participant_id": p.get("id").cloned().unwrap_or(Value::Null),
                        "agent_id": p.get("agent_id").cloned().unwrap_or(Value::Null), "agent_revision": p.get("agent_revision"),
                        "display_name": title, "is_current": active, "active": active,
                        "created_at_ms": sess.as_ref().map_or(rm.created_at_ms, |s| s.created_at_ms),
                        "updated_at_ms": sess.as_ref().map_or(rm.updated_at_ms, |s| s.updated_at_ms),
                        "message_count": crate::web_api::reconstruct_v2_messages(store, lookup_id).0.len()
                    }));
                }
                (json!(rm.id), json!(room_revision(store, &rm.id)))
            } else { (Value::Null, Value::Null) };
            let total = all_children.len();
            let page: Vec<Value> = all_children.into_iter().skip(offset).take(limit).collect();
            let has_more = offset + page.len() < total;
            Ok(json!({
                "version": 1, "conversation_id": conv_id, "room_id": room_id_val, "room_revision": room_rev_val,
                "children": page, "conversations": page, "items": page,
                "has_more": has_more, "next_offset": has_more.then_some((offset + page.len()) as i64)
            }))
        }
        "child_history" => {
            let parent_conv_id = pick_str(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let child_conv_id = pick_str(&[input, args], &["child_conversation_id"]).ok_or(("invalid_argument", "missing 'child_conversation_id'".into()))?;
            let rm = find_room_for_conversation(store, suite, parent_conv_id, true)?
                .ok_or(("not_found", format!("room for conversation '{parent_conv_id}' not found")))?;
            if !load_all_room_participants(store, &rm).iter().any(|p| p.str_any(&["context_conversation_id"]).is_some_and(|c| c.eq_ignore_ascii_case(child_conv_id))) {
                return Err(("not_found", format!("child conversation '{child_conv_id}' does not belong to room '{}'", rm.id)));
            }
            let child_sess = get_session_case_insensitive(store, child_conv_id).storage_err()?
                .ok_or(("not_found", format!("child conversation '{child_conv_id}' not found")))?;
            let window = build_conversation_projection_response(store, &child_sess, 0, Some(input.u64_any(&["limit"]).unwrap_or(50) as usize), input.i64_any(&["before_ordinal"]), true);
            Ok(json!({
                "version": 1, "conversation_id": parent_conv_id, "child_conversation_id": child_sess.id,
                "room_id": rm.id, "room_revision": room_revision(store, &rm.id),
                "source_owner": {"kind": "local"}, "window": window, "expert_exchanges": []
            }))
        }
        "peer_exchanges" => {
            let cid = pick_str(&[input, args], &["conversation_id", "room_id", "id"]).unwrap_or("");
            Ok(json!({"version": 1, "conversation_id": cid, "exchanges": store.kv_arr(&format!("room_exchanges:{cid}")), "has_more": false, "next_offset": Value::Null}))
        }
        "configure_agent" | "create_expert" | "upsert_expert" => {
            let id_keys = if op == "configure_agent" { ["expert_id", "agent_id", "id"] } else { ["id", "expert_id", "agent_id"] };
            let id = [input, payload].into_iter().flat_map(|s| id_keys.iter().filter_map(move |k| s.get(k)))
                .find_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned).unwrap_or_else(new_id);
            let expert = suite.save_expert(&id, payload, "specialist")?;
            let mut resp = if op == "configure_agent" { canonical_agent_directory_payload(store, suite)? } else { json!({}) };
            resp["ok"] = json!(true);
            resp["expert"] = expert;
            Ok(resp)
        }
        "join" | "rejoin" | "deactivate" => {
            let rid = pick_str(&[input, payload, args], &["room_id", "id"]).ok_or(("invalid_argument", "missing room_id".into()))?;
            let target = pick_str(&[input, payload], if op == "deactivate" { &["participant_id", "expert_id", "agent_id"] } else { &["agent_id", "expert_id"] })
                .ok_or(("invalid_argument", "missing participant or agent".into()))?;
            let ts = pick_i64(&[input, payload], &["at_ms"]).unwrap_or_else(now_ms);
            let room = store.with_write_tx(|tx| {
                let Some(mut room) = tx.get_module_record::<AgentRoom>("agent_room", rid)? else {
                    return Ok(Err(("not_found", format!("agent_room '{rid}' not found"))));
                };
                let revision = tx.get_kv(&format!("room_revision:{rid}"))?.and_then(|v| v.as_i64()).unwrap_or(1);
                let conflict = |scope: String, expected: i64, actual: i64| ("revision_conflict", json!({"scope_id": scope, "expected_revision": expected, "actual_revision": actual}).to_string());
                if let Some(expected) = input.i64_any(&["expected_room_revision", "expected_revision"]) {
                    if expected != revision { return Ok(Err(conflict(format!("room:{rid}"), expected, revision))); }
                }
                let mut members = read_roster(tx, rid)?;
                if op == "deactivate" {
                    let Some(agent) = members.iter().find(|p| p["id"] == target || p["agent_id"] == target).and_then(|p| p["agent_id"].as_str()).map(str::to_owned) else {
                        return Ok(Err(("not_found", "participant not found".into())));
                    };
                    for p in members.iter_mut().filter(|p| p["id"] == target || p["agent_id"] == target) { p["active"] = json!(false); }
                    if !members.iter().any(|p| p["agent_id"] == agent && p["active"] == true) { room.participant_expert_ids.retain(|id| id != &agent); }
                } else {
                    let Some(ex) = tx.get_module_record::<Value>("expert_peer", target)? else {
                        return Ok(Err(("not_found", format!("expert '{target}' not found"))));
                    };
                    if !ex.str_or(&["availability"], "active").eq_ignore_ascii_case("active") {
                        return Ok(Err(("invalid_state", format!("expert '{target}' unavailable"))));
                    }
                    let rev = ex.i64_any(&["revision"]).unwrap_or(1);
                    if let Some(expected) = input.i64_any(&["expected_agent_revision", "agent_revision"]) {
                        if expected != rev { return Ok(Err(conflict(format!("agent:{target}"), expected, rev))); }
                    }
                    if op == "join" && members.iter().any(|p| p["agent_id"] == target && p["active"] == true) { return Ok(Ok(room)); }
                    if op == "rejoin" {
                        let key = format!("room_historical_participants:{rid}");
                        let mut history: Vec<Value> = tx.get_kv(&key)?.map(serde_json::from_value).transpose()?.unwrap_or_default();
                        members.retain_mut(|p| {
                            if p["agent_id"] != target { return true; }
                            p["active"] = json!(false);
                            history.insert(0, p.take());
                            false
                        });
                        tx.set_kv(&key, &Value::Array(history))?;
                    }
                    let (pid, cid, name) = (new_id(), new_id(), ex.str_or(&["name"], "Expert"));
                    tx.upsert_session(&Session {
                        id: cid.clone(), title: name.into(), workspace_root: room.workspace_root.clone(),
                        model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
                    })?;
                    tx.set_kv(&format!("conv_settings:{cid}"), &json!(json!({"agentRoomOwner": {"room_id": rid, "participant_id": pid, "agent_id": target}}).to_string()))?;
                    members.insert(0, json!({"id": pid, "agent_id": target, "agent_revision": rev, "display_name": name, "description": ex.str_or(&["description"], ""), "context_conversation_id": cid, "active": true}));
                    if !room.participant_expert_ids.iter().any(|id| id == target) { room.participant_expert_ids.push(target.into()); }
                }
                room.updated_at_ms = ts;
                write_roster(tx, &room, members, revision)?;
                Ok(Ok(room))
            }).storage_err()??;
            Ok(canonical_room_snapshot(store, &room))
        }
        "read" => {
            let room_id = pick_str(&[input, payload, args], &["room_id", "id"]).ok_or(("invalid_argument", "missing 'room_id'".into()))?;
            Ok(suite.get_record::<AgentRoom>("agent_room", room_id).storage_err()?.map(|r| canonical_room_snapshot(store, &r)).unwrap_or(Value::Null))
        }
        "list_role_templates" | "role_templates" => Ok(canonical_role_template_catalog()),
        "list_experts" => {
            let (_, experts) = directory_records(store, suite, false)?;
            Ok(json!({"experts": experts, "role_templates": built_in_role_templates()}))
        }
        "get" | "get_room" => {
            let id = payload.req_str(&["id", "room_id"], "invalid_argument", "missing 'id'")?;
            Ok(serde_json::to_value(suite.get_record::<AgentRoom>("agent_room", id).storage_err()?).unwrap_or(Value::Null))
        }
        "create" | "create_room" | "upsert_room" => {
            let (ts, id) = (now_ms(), pick_str_non_empty(&[input, payload], &["id"]).map(str::to_owned).unwrap_or_else(new_id));
            let participant_expert_ids: Vec<String> = pick_val(&[input, payload], &["participant_expert_ids", "participantExpertIds"]).and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect()).unwrap_or_default();
            let mut room = AgentRoom {
                id: id.clone(), name: pick_str_non_empty(&[input, payload], &["name", "title"]).unwrap_or("Agent Room").to_string(),
                workspace_root: pick_str(&[input, payload], &["workspace_root"]).map(ToString::to_string).unwrap_or_else(|| suite.workspace_root.display().to_string()),
                participant_expert_ids: participant_expert_ids.clone(),
                session_id: pick_str(&[input, payload], &["session_id"]).map(ToString::to_string).unwrap_or_else(|| format!("room_{id}")),
                created_at_ms: ts, updated_at_ms: ts,
            };
            if participant_expert_ids.is_empty() {
                suite.upsert_record("agent_room", &room.id, &room).storage_err()?;
                let _ = bump_room_revision(store, &room.id);
            } else {
                store.with_write_tx(|tx| reconcile_room_roster_tx(tx, &mut room, &participant_expert_ids, ts)).storage_err()?;
            }
            Ok(canonical_room_snapshot(store, &room))
        }
        "update_room" => {
            let id = pick_str_non_empty(&[input, payload], &["id", "room_id", "roomId"]).ok_or(("invalid_argument", "missing room id".into()))?;
            let mut room = suite.get_record::<AgentRoom>("agent_room", id).storage_err()?.ok_or(("not_found", format!("room '{id}' not found")))?;
            if let Some(name) = pick_str(&[input, payload], &["name", "title"]) { room.name = name.to_string(); }
            if let Some(ws) = pick_str(&[input, payload], &["workspace_root"]) { room.workspace_root = ws.to_string(); }
            let mut participants_changed = false;
            let mut desired_participants = room.participant_expert_ids.clone();
            if let Some(arr) = pick_val(&[input, payload], &["participant_expert_ids", "participantExpertIds"]).and_then(Value::as_array) {
                let next: Vec<String> = arr.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect();
                if next != room.participant_expert_ids { desired_participants = next; participants_changed = true; }
            }
            let prev_session_id = room.session_id.clone();
            if pick_bool(&[input, payload], &["detach"]).unwrap_or(false) { room.session_id.clear(); }
            else if let Some(sv) = pick_val(&[input, payload], &["session_id", "conversation_id", "conversationId"]) {
                if sv.is_null() { room.session_id.clear(); } else if let Some(s) = sv.as_str() { room.session_id = s.trim().to_string(); }
            }
            if !prev_session_id.is_empty() && room.session_id != prev_session_id { let _ = store.delete_kv(&format!("conv_room:{prev_session_id}")); }
            if !room.session_id.is_empty() && room.session_id != prev_session_id { let _ = store.set_kv(&format!("conv_room:{}", room.session_id), &json!(room.id)); }
            let ts = now_ms();
            room.updated_at_ms = ts;
            if participants_changed {
                store.with_write_tx(|tx| reconcile_room_roster_tx(tx, &mut room, &desired_participants, ts)).storage_err()?;
            } else {
                suite.upsert_record("agent_room", id, &room).storage_err()?;
            }
            Ok(json!({"ok": true, "room": room}))
        }
        "submit" | "submission" | "select_recipient" | "prepare_execution" | "execution_intent"
        | "claim_execution" | "cancel_pending" | "fail_submission" | "reconcile_execution" => room_submission(store, op, input),
        "submissions" => {
            let (offset, limit) = (input.u64_any(&["offset"]).unwrap_or(0) as usize, input.u64_any(&["limit"]).unwrap_or(100) as usize);
            let records: Vec<Value> = match pick_str(&[input, args], &["room_id", "roomId"]) {
                Some(id) => store.list_module_records_matching(SUBMISSION, "$.room_id", &[id]),
                None => store.list_module_records(SUBMISSION),
            }.storage_err()?;
            Ok(Value::Array(records.into_iter().skip(offset).take(limit).collect()))
        }
        "delete_room" | "delete_expert" | "delete_agent" => {
            let keys: &[&str] = if op == "delete_room" { &["id", "room_id", "roomId"] } else { &["id", "expert_id", "agent_id"] };
            let id = pick_str_non_empty(&[input, payload], keys).ok_or(("invalid_argument", "missing 'id'".into()))?;
            let deleted = if op == "delete_room" {
                let existing = store.get_module_record::<AgentRoom>("agent_room", id).ok().flatten();
                let removed = suite.delete_record("agent_room", id).storage_err()?;
                if removed {
                    for k in [format!("room_participants:{id}"), format!("room_historical_participants:{id}"), format!("room_revision:{id}")] {
                        let _ = store.delete_kv(&k);
                    }
                    if let Some(sess_id) = existing.map(|r| r.session_id).filter(|s| !s.is_empty()) {
                        let _ = store.delete_kv(&format!("conv_room:{sess_id}"));
                    }
                }
                removed
            } else { delete_expert_and_prune_rooms(store, id).storage_err()? };
            Ok(json!({"ok": true, "deleted": deleted, "id": id}))
        }
        "parent" => {
            let conv_id = pick_str(&[input, payload], &["conversation_id"]).unwrap_or("");
            Ok(json!({"ok": true, "operation": "parent", "conversation_id": conv_id, "room": find_or_stub_raw_room(suite, conv_id)}))
        }
        "admit" => {
            let conv_id = pick_str(&[input, payload], &["conversation_id"]).unwrap_or("");
            let msg_id = pick_str(&[input, payload], &["message_id", "user_message_id"]).unwrap_or("");
            let manifest = json!({"version": 1, "conversation_id": conv_id, "message_id": msg_id, "input": input, "entries": input.arr_any(&["selected_participants", "participants"]).cloned().unwrap_or_default()});
            if !conv_id.is_empty() && !msg_id.is_empty() { let _ = store.set_kv(&format!("expert_manifest:{conv_id}:{msg_id}"), &manifest); }
            Ok(json!({"ok": true, "operation": "admit", "conversation_id": conv_id, "message_id": msg_id, "room": find_or_stub_raw_room(suite, conv_id), "manifest": manifest}))
        }
        "manifest" | "load_manifest" => {
            let conv_id = pick_str(&[input, payload], &["conversation_id"]).unwrap_or("");
            let msg_id = pick_str(&[input, payload], &["message_id"]).unwrap_or("");
            let manifest = (!conv_id.is_empty() && !msg_id.is_empty()).then(|| store.kv_opt(&format!("expert_manifest:{conv_id}:{msg_id}"))).flatten().unwrap_or(Value::Null);
            Ok(json!({"ok": true, "operation": "manifest", "conversation_id": conv_id, "message_id": msg_id, "manifest": manifest}))
        }
        other => Err(("unsupported_command", format!("unsupported agent_room operation '{other}'"))),
    }
}

fn sanitize_template_record(raw: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for key in ["id", "name", "role", "description", "system_prompt", "suggested_tools", "revision", "builtin", "updated_at_ms"] {
        if let Some(v) = raw.get(key) { out.insert(key.to_string(), v.clone()); }
    }
    out.entry("revision").or_insert_with(|| json!(1));
    Value::Object(out)
}

pub(super) fn dispatch_expert_template_command(suite: &ModulesSuite, args: &Value) -> RoomResult {
    let op_obj = args.get("operation").filter(|v| v.is_object()).or_else(|| args.get("command").filter(|v| v.is_object()));
    let (op, payload) = match op_obj {
        Some(obj) => (obj.str_or(&["kind", "type", "operation"], ""), obj),
        None => extract_sub_command(args),
    };
    let mut builtins: Vec<Value> = built_in_role_templates().into_iter().map(|mut t| {
        if let Some(obj) = t.as_object_mut() { obj.insert("revision".into(), json!(1)); obj.insert("builtin".into(), json!(true)); }
        sanitize_template_record(&t)
    }).collect();

    match op {
        "load_manifest" => {
            let conv_id = pick_str(&[payload, args], &["conversation_id"]).unwrap_or("");
            let msg_id = pick_str(&[payload, args], &["message_id", "user_message_id"]).unwrap_or("");
            Ok((!conv_id.is_empty() && !msg_id.is_empty()).then(|| suite.store.kv_opt(&format!("expert_manifest:{conv_id}:{msg_id}"))).flatten().unwrap_or(Value::Null))
        }
        "readable_templates" | "list" | "list_templates" => {
            builtins.extend(suite.list_records::<Value>("expert_template").unwrap_or_default().into_iter().map(|v| sanitize_template_record(&v)));
            if op == "readable_templates" {
                let rev = builtins.iter().filter_map(|t| t.i64_any(&["revision"])).max().unwrap_or(1).max(1);
                Ok(json!({"revision": rev, "templates": builtins}))
            } else { Ok(json!({"templates": builtins, "items": builtins})) }
        }
        "load_prepared_resend" => {
            let conv_id = pick_str(&[payload, args], &["conversation_id"]).unwrap_or("");
            if conv_id.is_empty() { return Ok(Value::Null); }
            Ok(suite.store.kv_opt(&format!("prepared_expert_resend:{conv_id}")).or_else(|| suite.store.kv_opt(&format!("prepared_edited_resend:{conv_id}"))).unwrap_or(Value::Null))
        }
        "prepare_edited_resend" => {
            let input = payload.get("input").unwrap_or(payload);
            let source_conv = input.str_or(&["source_conversation_id", "conversation_id"], "");
            let target_conv = input.req_str(&["target_conversation_id", "conversation_id", "source_conversation_id"], "invalid_argument", "missing target_conversation_id")?;
            let op_id = input.str_non_empty(&["operation_id"]).map(str::to_owned).unwrap_or_else(new_id);
            let room_id = suite.store.kv_opt(&format!("conv_room_assoc:{source_conv}")).and_then(|v| v.str_any(&["room_id"]).map(str::to_owned)).unwrap_or_else(|| format!("room-{source_conv}"));
            let prepared = json!({"input": input, "source_submission_id": op_id, "room_id": room_id, "parent_message_id": input.str_or(&["source_message_id"], ""), "entries": []});
            suite.store.set_kv(&format!("prepared_expert_resend:{target_conv}"), &prepared).storage_err()?;
            Ok(prepared)
        }
        "load_child_instructions" => {
            let conv_id = pick_str(&[payload, args], &["conversation_id"]).unwrap_or("");
            if conv_id.is_empty() { return Ok(Value::Null); }
            let run_id = pick_str(&[payload, args], &["expected_run_id", "run_id"]).unwrap_or("");
            Ok((!run_id.is_empty()).then(|| suite.store.kv_opt(&format!("expert_child_instructions:{conv_id}:{run_id}"))).flatten()
                .or_else(|| suite.store.kv_opt(&format!("expert_child_instructions:{conv_id}"))).unwrap_or(Value::Null))
        }
        "derive_peer_authority" => {
            if let Some(auth) = payload.get("authority").filter(|v| v.is_object()) { return Ok(auth.clone()); }
            let host_id = payload.get("request").unwrap_or(payload).str_any(&["host_id"]).map_or(Value::Null, |s| json!(s));
            Ok(json!({"actor": {"kind": "local_user", "id": "local"}, "request_host_id": host_id}))
        }
        "peer_directory" => {
            let (room, peers) = peer_roster(suite, pick_str(&[payload, args], &["source_context_id"]).unwrap_or(""))?;
            let revision = match room {
                Some(r) => suite.store.get_kv(&format!("room_revision:{}", r.id)).storage_err()?,
                None => None,
            };
            Ok(json!({"revision": revision, "peers": peers, "participants": peers}))
        }
        "prepare_peer_task" => Err(expert_worker_unavailable()),
        "abort_peer_task_preparation" => {
            let id = payload["exchange_id"].as_str().filter(|s| !s.is_empty()).ok_or(("invalid_argument", "missing exchange_id".into()))?;
            let parent = payload.pointer("/request/session_id").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(("invalid_argument", "missing source session".into()))?;
            let task = suite.get_record::<Value>("runtime_task", id).storage_err()?;
            if task.as_ref().is_some_and(|t| t["owner_session_id"] != parent) { return Err(("not_found", "no expert task in the source conversation".into())); }
            let prepared = suite.store.get_kv(&format!("peer_task:{id}")).storage_err()?.filter(|v| !v.is_null());
            if prepared.as_ref().is_some_and(|l| l.pointer("/request/session_id").and_then(Value::as_str) != Some(parent)) {
                return Err(("not_found", "no expert preparation in the source conversation".into()));
            }
            let aborted = task.is_none() && match prepared {
                Some(value) => suite.store.delete_kv_if_unchanged(&format!("peer_task:{id}"), &value).storage_err()?,
                None => true,
            };
            Ok(json!({"exchange_id": id, "preparation_aborted": aborted, "execution_started": aborted.then_some(false), "task_may_exist": !aborted}))
        }
        "load_peer_for_effect" => {
            let req = payload.get("request").unwrap_or(payload);
            let exchange_id = payload.get("exchange_id").or_else(|| req.pointer("/payload/input/exchange_id")).or_else(|| req.get("effect_id")).and_then(Value::as_str).unwrap_or("");
            if exchange_id.is_empty() { return Ok(Value::Null); }
            let Some(record) = suite.store.get_kv(&format!("peer_exchange:{exchange_id}")).storage_err()?.filter(|v| !v.is_null()) else { return Ok(Value::Null) };
            let Some(source) = req["session_id"].as_str() else { return Ok(Value::Null) };
            if record.pointer("/view/parent_conversation_id").and_then(Value::as_str) == Some(source)
                && record.pointer("/view/source_run_id") == req.get("turn_id")
                && record.pointer("/view/source_call_id") == req.pointer("/payload/call_id")
            { return Ok(record); }
            if record.pointer("/input/source_context_id").and_then(Value::as_str) == Some(source) { return Err(expert_worker_unavailable()); }
            Ok(Value::Null)
        }
        "peer_task_action" => {
            let req = payload.get("request").unwrap_or(payload);
            let input = req.pointer("/payload/input").unwrap_or(req);
            let (action, exchange_id) = (input.str_or(&["action"], "read"), input.str_or(&["exchange_id"], ""));
            match action {
                "directory" => {
                    let (_, peers) = peer_roster(suite, req.str_or(&["session_id"], ""))?;
                    let call = req.pointer("/payload/call_id").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(("invalid_argument", "missing call_id".into()))?;
                    Ok(json!({"action": "directory", "peers": peers, "participants": peers, "terminal": true, "wait_ms": 0, "response": {"type": "tool_completed", "call_id": call, "output": {"participants": peers}}}))
                }
                "read" | "wait" | "cancel" => {
                    let owner = req["session_id"].as_str().filter(|s| !s.is_empty()).ok_or(("invalid_argument", "missing source session".into()))?;
                    let call = req.pointer("/payload/call_id").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or(("invalid_argument", "missing call_id".into()))?;
                    let task = suite.get_record::<Value>("runtime_task", exchange_id).storage_err()?
                        .filter(|t| t["owner_session_id"] == owner && t["id"] == exchange_id)
                        .ok_or(("not_found", "no expert task in the source conversation".into()))?;
                    let material = suite.store.get_kv(&format!("peer_exchange:{exchange_id}")).storage_err()?.ok_or_else(expert_worker_unavailable)?;
                    let view = &material["view"];
                    if view["parent_conversation_id"] != owner || view["exchange_id"] != exchange_id || view.pointer("/target/context_conversation_id") != task.get("child_session_id") || action == "cancel" {
                        return Err(expert_worker_unavailable());
                    }
                    let status = task["status"].as_str().ok_or_else(expert_worker_unavailable)?;
                    let terminal = matches!(status, "completed" | "failed" | "cancelled");
                    let wait_ms = if action == "wait" && !terminal { input["timeout_ms"].as_u64().unwrap_or(300_000).min(300_000) } else { 0 };
                    Ok(json!({"action": action, "terminal": terminal, "wait_ms": wait_ms, "response": {"type": "tool_completed", "call_id": call, "output": {"exchange": view, "task": task}}}))
                }
                _ => Err(("invalid_argument", "unknown expert task action".into())),
            }
        }
        "preview_peer" => Ok(json!({"participants": [peer_preview(suite, payload.get("input").unwrap_or(payload))?.1]})),
        "admit_peer" => {
            let (_, entry) = peer_preview(suite, payload.get("input").unwrap_or(payload))?;
            let selection = payload.pointer("/context/selections").and_then(Value::as_array).filter(|s| s.len() == 1).and_then(|s| s.first());
            if !selection.is_some_and(|s| {
                s["context_conversation_id"] == entry["participant"]["context_conversation_id"]
                    && s["context_configuration_revision"] == entry["context_configuration_revision"]
                    && s.pointer("/model_profile/profile_id") == entry.pointer("/model_declaration/profile_id")
                    && s.pointer("/model_profile/admitted_revision") == entry.pointer("/model_declaration/profile_revision")
            }) { return Err(("revision_conflict", "expert selection changed since preview".into())); }
            Err(expert_worker_unavailable())
        }
        "load_peer_for_submission" | "load_peer" => {
            let (room_id, exchange_id) = (pick_str(&[payload, args], &["room_id"]).unwrap_or(""), pick_str(&[payload, args], &["exchange_id"]).unwrap_or(""));
            if exchange_id.is_empty() || room_id.is_empty() { return Ok(Value::Null); }
            match suite.store.get_kv(&format!("peer_exchange:{room_id}:{exchange_id}")).storage_err()?.filter(|v| !v.is_null()) {
                Some(rec) if rec.pointer("/view/room_id").and_then(Value::as_str) == Some(room_id) && rec.pointer("/view/exchange_id").and_then(Value::as_str) == Some(exchange_id) => Ok(rec),
                Some(_) => Err(expert_worker_unavailable()),
                None => Ok(Value::Null),
            }
        }
        "clarify_peer" => {
            let exchange_id = payload.str_non_empty(&["exchange_id"]).ok_or(("invalid_argument", "missing 'exchange_id'".into()))?;
            let key = format!("peer_exchange:{exchange_id}");
            let mut rec = suite.store.get_kv(&key).ok().flatten().filter(Value::is_object)
                .unwrap_or_else(|| json!({"exchange_id": exchange_id, "status": "clarified", "clarifications": []}));
            let ts = now_ms();
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("status".into(), json!("clarified"));
                obj.insert("updated_at_ms".into(), json!(ts));
                if let Some(list) = obj.entry("clarifications".to_string()).or_insert_with(|| json!([])).as_array_mut() {
                    list.push(json!({
                        "call_id": payload.get("call_id").cloned().unwrap_or(Value::Null),
                        "source_context_id": payload.get("source_context_id").cloned().unwrap_or(Value::Null),
                        "source_run_id": payload.get("source_run_id").cloned().unwrap_or(Value::Null),
                        "text": payload.str_or(&["text"], ""), "at_ms": ts
                    }));
                }
            }
            suite.store.set_kv(&key, &rec).storage_err()?;
            Ok(rec)
        }
        "preview" | "preview_capture" | "admit" => Err(("requires_main_agent_turn", "requires_main_agent_turn: direct expert fanout requires a main agent turn".into())),
        "get" => {
            let id = pick_str(&[payload, args], &["id"]).ok_or(("invalid_argument", "missing 'id'".into()))?;
            if let Ok(Some(custom)) = suite.get_record::<Value>("expert_template", id) { return Ok(sanitize_template_record(&custom)); }
            Ok(builtins.into_iter().find(|t| t.str_any(&["id"]) == Some(id)).unwrap_or(Value::Null))
        }
        "upsert" | "create" | "update" => {
            let src = payload.get("template").unwrap_or(payload);
            let id = pick_str_non_empty(&[src, payload], &["id"]).map(str::to_owned).unwrap_or_else(new_id);
            let prev_rev = suite.get_record::<Value>("expert_template", &id).ok().flatten().and_then(|v| v.u64_any(&["revision"])).unwrap_or(0);
            let mut rec = sanitize_template_record(src);
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("id".into(), json!(id));
                obj.entry("name").or_insert_with(|| json!(id));
                obj.insert("revision".into(), json!(prev_rev + 1));
                obj.insert("builtin".into(), json!(false));
                obj.insert("updated_at_ms".into(), json!(now_ms()));
            }
            suite.upsert_record("expert_template", &id, &rec).storage_err()?;
            Ok(json!({"ok": true, "id": id, "template": rec}))
        }
        "delete" => {
            let id = pick_str(&[payload, args], &["id"]).ok_or(("invalid_argument", "missing 'id'".into()))?;
            Ok(json!({"ok": true, "deleted": suite.delete_record("expert_template", id).storage_err()?, "id": id}))
        }
        other => Err(("unsupported_command", format!("unsupported expert template operation '{other}'"))),
    }
}

pub(super) fn dispatch_reconcile_room_routing(suite: &ModulesSuite, args: &Value) -> RoomResult {
    let input = args.get("input").unwrap_or(args);
    let sub = room_submission(&suite.store, "submission", input)?;
    if sub["state"] != "accepted" { return Ok(sub); }
    let owner = json!({"kind": "room", "room_id": sub["room_id"]});
    let operation = sub.str_or(&["id"], "").to_ascii_lowercase();
    let source = input.str_non_empty(&["source_host_id"]);
    let key = match source {
        Some(host) => format!("aux_source:{}:{host}:{operation}", super::compaction_aux::aux_owner_key(&owner)),
        None => format!("aux_op:{operation}"),
    };
    let Some(receipt) = suite.store.get_kv(&key).storage_err()? else { return Ok(Value::Null) };
    let (op, attempt) = (&receipt["operation"], &receipt["attempt"]);
    if op["id"] != operation || op["scenario"] != "room_routing" || (source.is_none() && op["owner"] != owner)
        || attempt["id"] != format!("{operation}:physical") || attempt["state"] != "succeeded"
    { return Ok(Value::Null); }
    room_submission(&suite.store, "select_recipient", &json!({
        "room_id": sub["room_id"], "submission_id": sub["id"],
        "expected_revision": sub["revision"], "participant_id": attempt["output"]["participant_id"]
    }))
}

fn room_submission(store: &Store, op: &str, input: &Value) -> RoomResult {
    let room = input.req_str(&["room_id"], "invalid_argument", "missing room_id")?;
    let id = input.req_str(&["submission_id"], "invalid_argument", "missing submission_id")?;
    let key = format!("room_submission_intent:{id}");
    if matches!(op, "submission" | "execution_intent") {
        let Some(sub) = store.get_module_record::<Value>(SUBMISSION, id).storage_err()?.filter(|s| s["input"]["room_id"] == room) else {
            return Ok(Value::Null);
        };
        return if op == "submission" { Ok(sub) } else { Ok(store.get_kv(&key).storage_err()?.unwrap_or(Value::Null)) };
    }
    store.with_write_tx(|tx| {
        let mut sub = tx.get_module_record::<Value>(SUBMISSION, id)?.unwrap_or(Value::Null);
        let previous = sub["revision"].as_i64().unwrap_or(0);
        let mut intent = tx.get_kv(&key)?.unwrap_or(Value::Null);
        let prepared = !intent.is_null();
        let outcome = change_submission(tx, op, input, room, id, &mut sub, &mut intent);
        if outcome.is_ok() && sub["revision"].as_i64().unwrap_or(0) > previous {
            tx.put_module_record(SUBMISSION, id, &sub)?;
            if !prepared && !intent.is_null() { tx.set_kv(&key, &intent)?; }
        }
        Ok(outcome)
    }).storage_err()?
}

fn change_submission(
    tx: &nola_store::StoreTx<'_>, op: &str, input: &Value, room: &str, id: &str, sub: &mut Value, intent: &mut Value,
) -> RoomResult {
    let missing = || ("not_found", "room submission not found".to_owned());
    let conflict = || ("revision_conflict", "room submission changed".to_owned());
    let invalid = || ("invalid_argument", "invalid room submission".to_owned());
    let (revision, state) = (sub["revision"].as_i64().unwrap_or(0), sub["state"].as_str().unwrap_or(""));
    let member = |target: &str| -> RoomResult {
        tx.get_kv(&format!("room_participants:{room}")).storage_err()?
            .and_then(|v| v.as_array()?.iter().find(|p| p["id"] == target && p["active"] == true && p.str_non_empty(&["context_conversation_id"]).is_some()).cloned())
            .ok_or_else(conflict)
    };
    if op == "submit" {
        let (owner, parent) = (input.str_non_empty(&["conversation_id"]), input.str_non_empty(&["parent_message_id"]));
        if owner.is_some() != parent.is_some() || input.str_non_empty(&["text"]).is_none() { return Err(invalid()); }
        let participant = input.str_non_empty(&["participant_id"]);
        let expected = input["expected_room_revision"].as_i64().ok_or_else(invalid)?;
        let request = json!({
            "room_id": room, "submission_id": id, "expected_room_revision": expected, "text": input["text"],
            "participant_id": participant, "at_ms": input["at_ms"].as_i64().ok_or_else(invalid)?,
            "conversation_id": owner, "parent_message_id": parent
        });
        if !sub.is_null() { return if sub["input"] == request { Ok(sub.clone()) } else { Err(conflict()) }; }
        let record = tx.get_module_record::<AgentRoom>("agent_room", room).storage_err()?.ok_or_else(missing)?;
        let current = tx.get_kv(&format!("room_revision:{room}")).storage_err()?.and_then(|v| v.as_i64()).unwrap_or(1);
        if expected != current || owner.is_some_and(|c| c != record.session_id) { return Err(conflict()); }
        let selected = participant.map(member).transpose()?.unwrap_or(Value::Null);
        *sub = json!({
            "id": id, "room_id": room, "submission_id": id, "input": request, "revision": 1,
            "state": if participant.is_some() { "selected" } else { "accepted" },
            "selected_participant_id": participant, "context_conversation_id": selected["context_conversation_id"],
            "failure_code": null, "execution_id": null, "terminal": null
        });
        return Ok(sub.clone());
    }
    if sub["input"]["room_id"] != room || sub["input"]["submission_id"] != id { return Err(missing()); }
    let claim = |receipt: &Value, permitted: bool| json!({"submission": receipt, "dispatch_permitted": permitted});
    if op == "claim_execution" && state != "selected" { return Ok(claim(sub, false)); }
    if op == "reconcile_execution" {
        if state != "executing" { return Ok(sub.clone()); }
        let run = sub.str_non_empty(&["execution_id"]).ok_or_else(invalid)?;
        let Some(seal) = tx.get_kv(&format!("run_terminal:{run}")).storage_err()?
            .filter(|s| s["status"] == "sealed" && s["run_id"] == run && s["conversation_id"] == sub["context_conversation_id"])
        else { return Ok(sub.clone()) };
        let value = &seal["result"]["value"];
        sub["state"] = match value["kind"].as_str() {
            Some("answered") => json!("completed"),
            Some("failed" | "cancelled" | "blocked" | "incomplete") => value["kind"].clone(),
            _ => return Ok(sub.clone()),
        };
        sub["terminal"] = seal["result"].clone();
    } else {
        if input["expected_revision"].as_i64() != Some(revision) { return Err(conflict()); }
        match (op, state) {
            ("select_recipient", "accepted") => {
                let current = tx.get_kv(&format!("room_revision:{room}")).storage_err()?.and_then(|v| v.as_i64()).unwrap_or(1);
                if sub["input"]["expected_room_revision"] != current { return Err(conflict()); }
                let participant = member(input.str_non_empty(&["participant_id"]).ok_or_else(invalid)?)?;
                sub["selected_participant_id"] = participant["id"].clone();
                sub["context_conversation_id"] = participant["context_conversation_id"].clone();
                sub["state"] = json!("selected");
            }
            ("prepare_execution", "selected") => {
                let next = &input["intent"];
                let run = next.str_non_empty(&["execution_id"]).ok_or_else(invalid)?;
                let envelope = &next["envelope"];
                let valid = match envelope["kind"].as_str() {
                    Some("native") => envelope["text"] == sub["input"]["text"] && envelope.str_non_empty(&["platform"]).is_some()
                        && envelope.str_non_empty(&["model_profile_id"]).is_some() && envelope["model_profile_revision"].is_i64()
                        && envelope["conversation_configuration_revision"].is_i64(),
                    Some("remote_host") => envelope["identity"]["submission_id"] == run
                        && envelope["identity"]["conversation_id"] == sub["context_conversation_id"]
                        && envelope.str_non_empty(&["request_digest"]).is_some(),
                    _ => false,
                };
                if !valid { return Err(invalid()); }
                if !intent.is_null() { return if intent == next { Ok(sub.clone()) } else { Err(conflict()) }; }
                *intent = next.clone();
                sub["execution_id"] = json!(run);
            }
            ("claim_execution", "selected") => {
                let participant = member(sub.str_non_empty(&["selected_participant_id"]).ok_or_else(invalid)?)?;
                if intent.is_null() || intent["execution_id"] != sub["execution_id"] || participant["context_conversation_id"] != sub["context_conversation_id"] {
                    return Err(conflict());
                }
                sub["state"] = json!("executing");
            }
            ("cancel_pending", "selected" | "accepted") => sub["state"] = json!("cancelled"),
            ("fail_submission", "accepted" | "selected" | "executing") => {
                sub["state"] = json!("failed");
                sub["failure_code"] = json!(input.str_or(&["code"], "execution_unavailable"));
            }
            _ => return Err(conflict()),
        }
    }
    sub["revision"] = json!(revision + 1);
    sub["updated_at_ms"] = json!(now_ms());
    Ok(if op == "claim_execution" { claim(sub, true) } else { sub.clone() })
}
