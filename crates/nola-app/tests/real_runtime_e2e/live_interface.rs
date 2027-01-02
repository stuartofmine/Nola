// SPDX-License-Identifier: AGPL-3.0-only
//! Interfaces a model writes the way it writes React, in a real nola web: state, derived values,
//! lists and clicks work in Core, also while the reply is still arriving, and the model is asked
//! again only when a click is meant for it.
use super::isolated_conversation_web;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, Arc};
use std::time::{Duration, Instant};

const QUIZ: &str = r#"Here is a quiz.

```nola-ui
import { useState } from 'react';

// Two questions are enough.
export default function Quiz() {
  const questions = [
    { id: 'capital', text: 'What is the capital of France?', options: ['Lyon', 'Paris', 'Nice'], answer: 1 },
    { id: 'river', text: "Which river crosses it? It's long.", options: ['Seine', 'Rhine'], answer: 0 },
  ];
  const [step, setStep] = useState(0);
  const [answers, setAnswers] = useState({});
  const question = questions[step];
  const chosen = answers[question.id];
  const score = questions.filter(q => answers[q.id] === q.answer).length;
  const next = () => setStep(s => Math.min(s + 1, questions.length - 1));

  return (
    <Card title="Paris quiz">
      <Text id="progress" variant="caption">Question {step + 1} of {questions.length}</Text>
      <Progress id="bar" value={step + 1} max={questions.length} />
      <Heading id="question">{question.text}</Heading>
      <Column>
        {question.options.map((option, i) => (
          <Button
            id="option"
            key={option}
            variant={chosen === i ? 'primary' : 'default'}
            disabled={chosen !== undefined}
            onClick={() => setAnswers({ ...answers, [question.id]: i })}
          >
            {option}
          </Button>
        ))}
      </Column>
      {chosen !== undefined && (
        <Callout id="verdict" title={chosen === question.answer ? 'Right' : 'Not quite'}>
          It's {question.options[question.answer]}.
        </Callout>
      )}
      <Row>
        <Button id="back" disabled={step === 0} onClick={() => setStep(step - 1)}>Back</Button>
        {step < questions.length - 1
          ? <Button id="next" variant="primary" disabled={chosen === undefined} onClick={next}>Next</Button>
          : <Button id="finish" variant="primary" onClick={() => sendMessage(`I scored ${score} of ${questions.length}`)}>Finish</Button>}
      </Row>
    </Card>
  );
}
```
Good luck.
"#;

const TODOS: &str = r#"```nola-ui
const [todos, setTodos] = useState([
  { id: 1, text: 'Buy milk', done: false, price: 1.1 },
  { id: 2, text: 'Call mum', done: true, price: 2.2 },
]);
const [draft, setDraft] = useState('');
const [open, setOpen] = useState(false);
const [size, setSize] = useState(2);
const left = todos.filter(t => !t.done).length;
const total = todos.reduce((sum, t) => sum + t.price, 0);
const label = (n) => {
  if (n === 0) return 'nothing left';
  return n === 1 ? 'one left' : `${n} left`;
};
function addTodo() {
  if (!draft.trim()) return;
  setTodos(prev => [...prev, { id: prev.length + 1, text: draft.trim(), done: false, price: 0 }]);
  setDraft('');
}

<Card title="To-do" summary="To-do list">
  <Text id="left">{label(left)}, {total.toFixed(2)} in total</Text>
  {todos.map(todo => (
    <Row key={todo.id}>
      <CheckBox id="done" label={todo.text} checked={todo.done}
        onChange={() => setTodos(todos.map(t => t.id === todo.id ? { ...t, done: !t.done } : t))} />
      <Button id="remove" onClick={() => setTodos(todos.filter(t => t.id !== todo.id))}>Remove</Button>
    </Row>
  ))}
  {todos.length === 0 && <Text id="empty">All done.</Text>}
  <CheckBox id="open" label="Add one" checked={open} onChange={setOpen} />
  {open && <TextField id="draft" label="New" value={draft} onChange={e => setDraft(e.target.value)} />}
  <Button id="add" disabled={!draft.trim()} onClick={addTodo}>Add</Button>
  <select id="size" value={size} onChange={e => setSize(Number(e.target.value))}>
    {[1, 2, 3].map(n => <option key={n} value={n}>{n} people</option>)}
  </select>
  <Text id="portions">{(0.1 * size).toLocaleString()} kg</Text>
  <Tabs id="tabs">
    {['Monday', 'Tuesday'].map(day => <Tab title={day}><Text id="day">{day.toUpperCase()}</Text></Tab>)}
  </Tabs>
</Card>
```
"#;

/// The counter works while the chart is still to come.
const COUNTER: [&str; 2] = [r#"```nola-ui
const [count, setCount] = useState(10);
<Column>
  <Row>
    <Button id="less" onClick={() => setCount(count - 1)}>-</Button>
    <Text id="count">{count}</Text>
    <Button id="more" onClick={() => setCount(c => c + 1)}>+</Button>
  </Row>
  <Text id="double">{count * 2}</Text>
"#, r#"
  <Text id="row1">The first row, still to come.</Text><Text id="row2">The second row, still to come.</Text>
  <Text id="row3">The third row, still to come.</Text><Text id="row4">The fourth row, still to come.</Text>
  <Text id="row5">The fifth row, still to come.</Text><Text id="row6">The sixth row, still to come.</Text>
  <Chart id="chart" type="bar" data={[1, 2, 3].map(n => ({ label: `x${n}`, value: n * count }))} />
</Column>
```
That was it.
"#];

/// Charts, in the forms in which models write their data.
const CHARTS: &str = r#"```nola-ui
const [rate, setRate] = useState(2);
const [倍数, 设倍数] = useState(2);
const 各月 = [{ 名: '一月', 收入: 10 }, { 名: '二月', 收入: 12 }];
const years = [{ month: 'Jan', 2025: 120, 2026: 180 }, { month: 'Feb', 2025: 90, 2026: 60 * rate }];
<Column>
  <TextField id="rate" label="Rate" variant="number" value={rate} onChange={setRate} />
  <Chart id="one" type="bar" title="Result" unit="k" data={[{ label: 'Q1', value: 3 }, { label: 'Q2', value: -2, color: 'red' }, { label: 'Q3', value: 7, color: 'url(https://elsewhere.example/)' }]} />
  <Chart id="rows" type="line" unit="km" data={years} />
  <Chart id="nested" type="bar" series={[{ name: 'Sales', data: [{ label: 'Q1', value: 10 }, { label: 'Q2', value: 25 }] }, { name: 'Costs', color: '#abc', data: [8, 9] }]} />
  <Chart id="own" type="bar" data={各月.map((月) => ({ label: 月.名, 收入: 月.收入 * 倍数, 成本: 7 }))} />
  <TextField id="times" label="倍数" variant="number" value={倍数} onChange={设倍数} />
  <Chart id="keys" type="bar" xKey="month" data={years} series={[{ dataKey: '2026', name: 'This year' }]} />
  <Chart id="ring" type="doughnut" unit="$" labels={['A', 'B']} values={[1, 3]} />
  <Chart id="none" type="bar" data={[]} />
</Column>
```
"#;

/// Pictures: an address of the source is loaded. One that is put together from what someone typed is not.
const PLACES: &str = r#"```nola-ui
const places = [
  { id: 'fuji', name: 'Fuji', photo: 'https://pictures.example/fuji.jpg?size=large' },
  { id: 'etna', name: 'Etna', photo: 'https://pictures.example/etna.jpg' },
];
const [found, setFound] = useState('');
const [open, setOpen] = useState(0);
<Column>
  <Image id="big" src={places[open].photo} alt={places[open].name} caption="Seen from the lake" ratio="16:9" />
  <Row>{places.map((place, i) => (
    <Card key={place.id}><img id="small" src={place.photo} alt={place.name}><Button id="open" onClick={() => setOpen(i)}>{place.name}</Button></Card>
  ))}</Row>
  <Row id="line"><Image id="thumb" src="https://pictures.example/etna.jpg" /><Column id="words"><Text>Etna</Text></Column></Row>
  <TextField id="find" label="Find" value={found} onChange={setFound} />
  <Image id="typed" src={`https://pictures.example/find?q=${found}`} alt="Found" />
  <Image id="echo" src={found} />
  <Image id="odd" src="javascript:alert(1)" alt="Odd" />
  <Image id="own" src="https://me:secret@pictures.example/a.png" alt="Own" />
  <Image id="router" src="http://192.168.1.1/restart" alt="Router" />
  <Image id="here" src="http://localhost:8080/a.png" alt="Here" />
  <Slider id="months" label="Months" value={6} min={1} max={12} onChange={setOpen} />
  <Slider id="part" label="Part" value={0.25} min={0} max={1} onChange={setOpen} />
  <Slider id="rate" label="Rate" value={4.5} min={0.5} max={20} onChange={setOpen} />
</Column>
```
"#;

struct Page { http: reqwest::blocking::Client, base: String, id: String, surface: Value }

impl Page {
    fn post(&self, path: &str, body: &Value) -> Value {
        let url = format!("{}/api/chat/conversations/{}/{path}", self.base, self.id);
        self.http.post(url).header("Origin", &self.base).timeout(Duration::from_secs(60)).json(body).send().unwrap().json().unwrap()
    }
    fn node(&self, id: &str) -> Option<&Value> { self.surface["nodes"].get(id) }
    fn prop(&self, id: &str, name: &str) -> Value { self.node(id).unwrap_or_else(|| panic!("no node {id} in {:#}", self.surface))["props"][name].clone() }
    fn text(&self, id: &str) -> Value { self.prop(id, "text") }
    fn edit(id: &str, value: Value) -> Value { json!({"type": "set", "instance_id": id, "binding": "value", "value": value}) }
    fn input(&self, edits: &Value, action: &Value) -> Value {
        json!({"identity": self.surface["identity"], "expected_surface_revision": self.surface["revision"], "edits": edits, "action": action, "draft_generation": 1})
    }
    fn preview(&self, edits: Value) -> Value { self.post("ui-surface-preview", &self.input(&edits, &Value::Null))["preview"]["snapshot"].clone() }
    fn click_with(&mut self, id: &str, edits: Value) -> Value {
        let action = self.node(id).unwrap_or_else(|| panic!("no node {id} in {:#}", self.surface))["actions"]["action"].clone();
        let result = self.post("ui-interactions", &self.input(&edits, &action));
        assert_eq!(result["status"], "committed", "{id}: {result:#}");
        self.surface = result["snapshot"].clone();
        result
    }
    fn click(&mut self, id: &str) -> Value { self.click_with(id, json!([])) }
}

#[test]
fn real_interfaces_written_like_react_work_in_core() {
    let (tmp, clicked, asked) = (tempfile::tempdir().unwrap(), Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
    std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&repo).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let models = format!("http://{}/v1", listener.local_addr().unwrap());
    let (go_on, requests) = (clicked.clone(), asked.clone());
    std::thread::spawn(move || for stream in listener.incoming() {
        let (Ok(mut stream), go_on, requests) = (stream, go_on.clone(), requests.clone()) else { continue };
        std::thread::spawn(move || {
            let (mut reader, mut length) = (std::io::BufReader::new(stream.try_clone().unwrap()), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = n.trim().parse().unwrap(); }
                if line == "\r\n" { break; }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            // A model that writes exactly what Nola showed it.
            let shown = body.contains("show the example").then(|| {
                let request: Value = serde_json::from_str(&body).unwrap();
                let rules = request["messages"][0]["content"].as_str().unwrap().split_once("```nola-ui id=").unwrap().1;
                format!("```nola-ui id={}```\n", rules.split_once("```").unwrap().0)
            });
            let parts: &[&str] = if let Some(text) = &shown { &[text] } else if body.contains("show the quiz") { &[QUIZ] } else if body.contains("show the list") { &[TODOS] }
                else if body.contains("show the places") { &[PLACES] } else if body.contains("show the charts") { &[CHARTS] } else if body.contains("show the counter") { &COUNTER } else { return };
            requests.fetch_add(1, Ordering::SeqCst);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            for (i, part) in parts.iter().enumerate() {
                let until = Instant::now() + Duration::from_secs(20);
                while i > 0 && !go_on.load(Ordering::SeqCst) && Instant::now() < until { std::thread::sleep(Duration::from_millis(10)); }
                let pieces: Vec<String> = part.chars().collect::<Vec<_>>().chunks(24).map(|p| p.iter().collect()).collect();
                for (n, piece) in pieces.iter().enumerate() {
                    if n + 1 == pieces.len() { std::thread::sleep(Duration::from_millis(60)); }
                    let _ = write!(stream, "data: {}\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": {"content": piece}}]}));
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(4));
                }
            }
            let _ = write!(stream, "data: {}\n\ndata: [DONE]\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}));
        });
    });
    let (_web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let post = |path: &str, body: Value| http.post(format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
    assert!(post("/api/models/config", json!({"connection_id": "m", "endpoint": models, "protocol": "chat_completions", "model": "scripted", "api_key": "x"})).status().is_success());

    // Sends a message and gives the page as it is when the reply has ended. `midway` sees every part.
    let ask = |text: &str, midway: &mut dyn FnMut(&mut Page)| -> (Page, String) {
        let made: Value = post("/api/chat/conversations", json!({"title": "ui", "workspace_root": repo})).json().unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        let reply = post(&format!("/api/chat/conversations/{id}/messages"), json!({"content": text, "expert_dispatch": "main_agent"}));
        let (mut page, mut prose) = (Page { http: http.clone(), base: base.clone(), id, surface: Value::Null }, String::new());
        for line in std::io::BufReader::new(reply).lines() {
            let Some(event) = line.unwrap().strip_prefix("data: ").and_then(|data| serde_json::from_str::<Value>(data).ok()) else { continue };
            match event["type"].as_str() {
                Some("text_delta") => prose.push_str(event["text"].as_str().or_else(|| event["delta"].as_str()).unwrap()),
                Some("ui_surface") if event["snapshot"]["revision"].as_u64() > page.surface["revision"].as_u64() => {
                    page.surface = event["snapshot"].clone();
                    midway(&mut page);
                }
                _ => {}
            }
        }
        assert!(page.surface.is_object(), "{text}: no interface arrived. {prose}");
        (page, prose)
    };

    // A quiz inside a component, with its imports, constants, a helper and both kinds of click.
    let (mut quiz, prose) = ask("show the quiz", &mut |_| {});
    assert_eq!(prose, "Here is a quiz.\n\nGood luck.\n");
    assert_eq!((quiz.text("progress"), quiz.text("question")), (json!("Question 1 of 2"), json!("What is the capital of France?")));
    assert_eq!(quiz.prop("bar", "max"), json!(2));
    let titles: Vec<&str> = quiz.surface["nodes"].as_object().unwrap().values().filter_map(|n| n["props"]["text"].as_str()).collect();
    for shown in ["Paris quiz", "Lyon", "Paris", "Nice", "Back", "Next"] { assert!(titles.contains(&shown), "{shown} is missing: {titles:?}"); }
    assert!(quiz.node("verdict").is_none() && quiz.node("finish").is_none());
    assert_eq!((quiz.prop("back", "disabled"), quiz.prop("next", "disabled")), (json!(true), json!(true)));
    let answer = quiz.click("option__idx_1");
    assert!(answer["actionId"].is_null() && answer["uiAction"].is_null() && answer["receipt"]["queued_submission_id"].is_null(), "{answer:#}");
    assert_eq!((quiz.prop("verdict", "title"), quiz.text("verdict")), (json!("Right"), json!("It's Paris.")));
    assert_eq!((quiz.prop("option__idx_1", "variant"), quiz.prop("option__idx_0", "variant")), (json!("primary"), json!("default")));
    assert_eq!((quiz.prop("option__idx_0", "disabled"), quiz.prop("next", "disabled")), (json!(true), json!(false)));
    quiz.click("next");
    assert_eq!((quiz.text("progress"), quiz.text("question")), (json!("Question 2 of 2"), json!("Which river crosses it? It's long.")));
    assert!(quiz.node("verdict").is_none() && quiz.node("next").is_none() && quiz.node("option__idx_2").is_none());
    quiz.click("option__idx_1");
    assert_eq!(quiz.prop("verdict", "title"), json!("Not quite"));
    for _ in 0..30 { quiz.click("back"); quiz.click_with("next", json!([])); }
    let sent = quiz.click("finish");
    assert_eq!((&sent["actionId"], &sent["uiAction"]["summary"]), (&json!("sendMessage"), &json!("I scored 1 of 2")));
    assert_eq!(sent["uiAction"]["dataModel"], json!({"step": 1, "answers": {"capital": 1, "river": 1}}), "constants are not sent");
    // Sixty clicks later the version that the message showed can still be read.
    let shown = quiz.post("ui-surface-revision", &json!({"identity": quiz.surface["identity"], "revision": 1}));
    let rows: Value = http.get(format!("{base}/api/chat/conversations/{}/messages", quiz.id)).send().unwrap().json().unwrap();
    assert_eq!(rows["messages"].as_array().unwrap().len(), 2, "clicks are not messages: {rows:#}");
    assert!(shown.get("error").is_none(), "{shown:#}");
    // It stands between the two sentences, in the page and in the chat as a phone opens it.
    let reply = &rows["messages"][1];
    let before = reply["uiSurfaces"][0]["place"]["text_end_utf16"].as_u64().unwrap() as usize;
    assert_eq!(reply["content"].as_str().unwrap().split_at(before), ("Here is a quiz.\n\n", "Good luck.\n"), "{reply:#}");
    let store = nola_store::Store::open(&home.join("nola.db")).unwrap();
    let suite = nola_modules::ModulesSuite::new(store.clone(), repo.clone(), Some(home.clone()));
    let window = nola_app::daemon::dispatch_command(&store, &suite, "load_conversation_projection_window_v1", &json!({"conversation_id": quiz.id, "limit": 10})).unwrap();
    let parts = window["projection"]["messages"][1]["parts"].as_array().unwrap();
    assert_eq!(parts.iter().map(|part| part["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["text", "ui_surface", "text"], "{parts:#?}");
    assert_eq!(parts[1]["surface"]["identity"], quiz.surface["identity"]);

    // Lists that change, a field that appears, a function of the source, a picker with numbers.
    let (mut todos, _) = ask("show the list", &mut |_| {});
    assert_eq!(todos.text("left"), json!("one left, 3.30 in total"));
    assert_eq!((todos.prop("done__1", "value"), todos.prop("done__2", "value")), (json!(false), json!(true)));
    assert_eq!((todos.prop("tabs", "tab_titles"), todos.text("day__idx_1")), (json!(["Monday", "Tuesday"]), json!("TUESDAY")));
    assert_eq!((todos.prop("size", "value"), todos.prop("size", "options")[2].clone()), (json!(["2"]), json!({"label": "3 people", "value": "3"})));
    assert_eq!(todos.text("portions"), json!("0.2 kg"));
    let shown = todos.preview(json!([Page::edit("done__1", json!(true)), Page::edit("size", json!("3"))]));
    assert_eq!((&shown["nodes"]["left"]["props"]["text"], &shown["nodes"]["portions"]["props"]["text"]), (&json!("nothing left, 3.30 in total"), &json!("0.3 kg")));
    // Switched on and off again is not a change.
    let same = todos.preview(json!([Page::edit("done__1", json!(false))]));
    assert_eq!(same["nodes"]["done__1"]["props"]["value"], json!(false));
    // The new field is only there because of the other edit, whichever comes first.
    let edits = json!([Page::edit("draft", json!(" Read ")), Page::edit("open", json!(true))]);
    let shown = todos.preview(edits.clone());
    assert_eq!((&shown["nodes"]["draft"]["props"]["value"], &shown["nodes"]["add"]["props"]["disabled"]), (&json!(" Read "), &json!(false)));
    todos.click_with("add", edits);
    assert_eq!((todos.prop("done__3", "label"), todos.text("left"), todos.prop("draft", "value")), (json!("Read"), json!("2 left, 3.30 in total"), json!("")));
    for id in ["remove__2", "remove__1", "remove__3"] { todos.click(id); }
    assert_eq!((todos.text("empty"), todos.text("left")), (json!("All done."), json!("nothing left, 0.00 in total")));

    // Clicks while the rest is still arriving are kept, and the rest is built on them.
    let (mut early, mut steady) = (0, None);
    let (mut counter, prose) = ask("show the counter", &mut |page| {
        if early > 0 || page.node("double").is_none() { return; }
        // Three at once from the same view: each one counts.
        let (view, action) = (page.input(&json!([]), &Value::Null), page.node("more").unwrap()["actions"]["action"].clone());
        for _ in 0..3 {
            let mut input = view.clone();
            input["action"] = action.clone();
            let result = page.post("ui-interactions", &input);
            assert_eq!(result["status"], "committed", "{result:#}");
            page.surface = result["snapshot"].clone();
            early += 1;
        }
        // And someone who keeps clicking while row after row is written.
        let mut page = Page { http: page.http.clone(), base: page.base.clone(), id: page.id.clone(), surface: page.surface.clone() };
        steady = Some(std::thread::spawn(move || { for _ in 0..50 { page.click("more"); } page }));
        clicked.store(true, Ordering::SeqCst);
    });
    let last = steady.unwrap().join().unwrap();
    if last.surface["revision"].as_u64() > counter.surface["revision"].as_u64() { counter = last; }
    assert_eq!((early, prose.trim()), (3, "That was it."));
    assert_eq!((counter.text("count"), counter.text("double")), (json!(63), json!(126)), "{:#}", counter.surface);
    assert_eq!(counter.prop("chart", "series")[2], json!({"label": "x3", "value": 189}));
    let rows: Value = http.get(format!("{base}/api/chat/conversations/{}/messages", counter.id)).send().unwrap().json().unwrap();
    let kept = &rows["messages"].as_array().unwrap().last().unwrap()["uiSurfaces"][0];
    assert_eq!(kept["nodes"]["count"]["props"]["text"], json!(63), "{rows:#}");
    assert_eq!(asked.load(Ordering::SeqCst), 3, "only the messages asked the model");

    // Half an address is never loaded, and every picture has its words and its room from the start.
    let mut shown = std::collections::BTreeSet::new();
    let (mut places, _) = ask("show the places", &mut |page| for node in page.surface["nodes"].as_object().unwrap().values().filter(|node| node["component"] == "Image") {
        assert!(node["props"]["ratio"].is_number() && node["props"]["alt"].is_string(), "{node:#}");
        shown.extend(node["props"]["src"].as_str().map(str::to_string));
    });
    assert_eq!(shown.into_iter().collect::<Vec<_>>(), ["https://pictures.example/etna.jpg", "https://pictures.example/fuji.jpg?size=large"]);
    assert_eq!((places.prop("big", "alt"), places.prop("big", "ratio"), places.prop("big", "fit")), (json!("Fuji"), json!(1.777777777778), json!("cover")));
    assert_eq!((places.prop("thumb", "width"), places.prop("thumb", "ratio"), places.prop("words", "share")), (json!(96), json!(1), json!(1)));
    assert_eq!(places.prop("small__etna", "src"), json!("https://pictures.example/etna.jpg"));
    let typed = places.preview(json!([Page::edit("find", json!("https://elsewhere.example/?secret"))]));
    for id in ["typed", "echo", "odd", "own", "router", "here"] { assert!(typed["nodes"][id]["props"].get("src").is_none(), "{id}: {:#}", typed["nodes"][id]); }
    // Months move by one, a part of one by a hundredth, and a range from a half on by a tenth.
    assert_eq!(["months", "part", "rate"].map(|id| places.prop(id, "steps")), [json!(11), json!(100), json!(195)]);
    places.click("open__etna");
    assert_eq!(places.prop("big", "src"), json!("https://pictures.example/etna.jpg"));
    let words = nola_modules::a2ui_text::as_markdown(&serde_json::from_value(places.surface.clone()).unwrap());
    assert!(words.starts_with("[Etna](https://pictures.example/etna.jpg) Seen from the lake"), "{words}");

    // Every client draws the same numbers between the same ticks, and a color is never an address.
    let (charts, _) = ask("show the charts", &mut |_| {});
    let plot = |page: &Page, id: &str| page.prop(id, "plot");
    assert_eq!(plot(&charts, "one"), json!({"names": ["Q1", "Q2", "Q3"], "colors": [1, 5, 1], "ticks": [-2.5, 0, 2.5, 5, 7.5], "suffix": "k", "series": [{"name": "", "color": 1, "values": [3, -2, 7]}]}));
    assert_eq!(plot(&charts, "rows"), json!({"names": ["Jan", "Feb"], "ticks": [0, 50, 100, 150, 200], "suffix": " km",
        "series": [{"name": "2025", "color": 1, "values": [120, 90]}, {"name": "2026", "color": 2, "values": [180, 120]}]}));
    assert_eq!(plot(&charts, "nested")["series"], json!([{"name": "Sales", "color": 1, "values": [10, 25]}, {"name": "Costs", "color": "#aabbcc", "values": [8, 9]}]));
    assert_eq!((&plot(&charts, "keys")["names"], &plot(&charts, "keys")["series"]), (&json!(["Jan", "Feb"]), &json!([{"name": "This year", "color": 1, "values": [180, 120]}])));
    assert_eq!((charts.prop("ring", "chartType"), plot(&charts, "ring")["colors"].clone()), (json!("donut"), json!([1, 2])));
    assert_eq!(plot(&charts, "none"), Value::Null);
    assert_eq!((&plot(&charts, "own")["names"], &plot(&charts, "own")["series"]), (&json!(["一月", "二月"]),
        &json!([{"name": "成本", "color": 1, "values": [7, 7]}, {"name": "收入", "color": 2, "values": [20, 24]}])));
    assert_eq!(charts.preview(json!([Page::edit("times", json!("3"))]))["nodes"]["own"]["props"]["plot"]["series"][1]["values"], json!([30, 36]));
    assert_eq!(charts.preview(json!([Page::edit("rate", json!("5"))]))["nodes"]["rows"]["props"]["plot"]["ticks"], json!([0, 100, 200, 300]));
    let words = nola_modules::a2ui_text::as_markdown(&serde_json::from_value(charts.surface.clone()).unwrap());
    assert!(words.contains("|  | 2025 | 2026 |") && words.contains("Jan | 120 km | 180 km") && words.contains("-2k") && words.contains("$3"), "{words}");

    // The example that every model is given works as it stands there.
    let (mut bill, _) = ask("show the example", &mut |_| {});
    // The reply is nothing but the interface. Its source must not come back with the chat.
    let rows: Value = http.get(format!("{base}/api/chat/conversations/{}/messages", bill.id)).send().unwrap().json().unwrap();
    assert_eq!(rows["messages"][1]["content"], "", "{rows:#}");
    assert!(rows["messages"][1]["uiSurfaces"][0].is_object(), "{rows:#}");
    let listed: Value = http.get(format!("{base}/api/chat/conversations")).send().unwrap().json().unwrap();
    assert!(listed.to_string().contains("Split the bill Total: 80"), "the list of chats says what the interface shows: {listed:#}");
    let named = |page: &Page, kind: &str| page.surface["nodes"].as_object().unwrap().iter().find(|(_, n)| n["component"] == kind).unwrap().0.clone();
    let each = named(&bill, "Metric");
    assert_eq!(bill.prop(&each, "value"), json!("40.00"), "{:#}", bill.surface);
    let edits = json!([Page::edit(&named(&bill, "TextField"), json!("90")), Page::edit(&named(&bill, "Slider"), json!(3))]);
    let sent = bill.click_with(&named(&bill, "Button"), edits);
    assert_eq!((bill.prop(&each, "value"), &sent["uiAction"]["summary"]), (json!("30.00"), &json!("Suggest a tip")));
}

/// Phones and the Mac run their turns themselves. A click that sends a message waits in the queue of Core until the turn has begun.
#[test]
fn real_interface_click_that_sends_a_message_is_sent_once() {
    use nola_app::core_agent_turn::CoreAgentTurnPump;
    let app = super::shared_state::App::new();
    let (models, seen) = super::shared_state::curious_model();
    app.models_at(&models, [32_000, 64_000]);
    let (store, suite, root) = (app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone());
    let call = |command: &str, args: Value| app.native(command, args);
    let chat = "phone-chat";
    let owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: "phone".into(), conversation_id: chat.into(), participant_id: "assistant".into(), context_id: "conversation".into(),
        originating_run_id: "run".into(), message_id: "answer".into(), part_id: String::new(),
    };
    let source = r#"const [note, setNote] = useState('milk');
<Card title="List"><TextField id="note" label="Note" value={note} onChange={setNote} /><Button id="save" onClick={() => send('Save it')}>Save</Button></Card>"#;
    let spec = nola_modules::intelligent_ui::compile_inline_jsx_to_a2ui_spec("list", source, true).unwrap();
    nola_modules::a2ui::render_ui_surface_for_owner(&store, owner, &spec).unwrap().unwrap();
    let click = |id: &str| {
        let now = call("list_ui_surfaces", json!({"conversation_id": chat}))[0].clone();
        call("submit_ui_interaction", json!({"input": {"submission_id": id, "interaction": {"identity": now["identity"],
            "expected_surface_revision": now["revision"], "edits": [], "action": now["nodes"]["save"]["actions"].as_object().unwrap().values().next()}}}))
    };
    let waiting = || call("peek_agent_command", json!({"session_id": chat}));
    let claim = || call("claim_next_agent_command", json!({"session_id": chat, "lease_owner": "phone"}));
    // Runs the turn to its end and gives what it ended with.
    let run = |id: &str, text: &str| {
        let pump = CoreAgentTurnPump::start(store.clone(), suite.clone(), root.clone(), &json!({
            "conversation_id": chat, "run_id": id, "user_message_id": format!("ui:{id}:user"), "prompt": text, "persist_user_message": true,
            "publish_live_journal": true, "mobile_safe_builtins": true, "route": {"mode": "local_host", "model": "device"}})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "the turn does not end");
            let event = pump.poll(50);
            match event["kind"].as_str().unwrap_or_default() {
                "local_model_request" => {
                    // The chat shows the message alone. The model also gets what was filled in.
                    assert!(event.to_string().contains("[UI Action Context]") && event.to_string().contains("milk"), "{event:#}");
                    pump.respond(&json!({"request_id": event["request_id"], "kind": "completed", "content": "Saved.", "stop_reason": "stop"}));
                }
                "turn_completed" | "turn_failed" => return event,
                _ => {}
            }
        }
    };
    let asked = || store.transcript_events(chat, 0, i64::MAX).unwrap().into_iter().filter(|e| e.kind == "user_message").collect::<Vec<_>>();

    for (id, count) in [("click-1", 1), ("click-2", 2)] {
        assert_eq!(click(id)["queued_submission_id"], id);
        let taken = claim();
        assert_eq!((&taken["command_id"], &taken["submission_text"]), (&json!(id), &json!("Save it")));
        let ended = run(id, "Save it");
        assert_eq!(ended["kind"], "turn_completed", "{ended:#}");
        assert_eq!(waiting(), Value::Null, "the click would be sent again");
        assert_eq!(asked().len(), count);
        assert_eq!(asked()[count - 1].payload["content"], "Save it");
    }
    // What a phone left behind before this was so is gone when the phone asks for the next one.
    let left = json!([{"command_id": "click-1", "kind": "user_input", "user_message_id": "ui:click-1:user", "submission_text": "Save it"}]);
    store.set_kv(&format!("agent_cmd_queue:{chat}"), &left).unwrap();
    assert_eq!((waiting(), claim()), (Value::Null, Value::Null));
    click("click-3");
    assert_eq!(claim()["command_id"], "click-3");
    // A turn that is not the one of the click leaves both alone.
    assert_eq!(run("click-9", "Save it")["kind"], "turn_failed");
    assert_eq!((waiting()["command_id"].clone(), asked().len()), (json!("click-3"), 2));

    // The same click in the app on the Mac, which starts a program for the turn.
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", chat, "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
        .env("HOME", app._root.path()).current_dir(&root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    writeln!(process.stdin.take().unwrap(), "{}", json!({"prompt": "Save it", "queued_user_command_id": "click-3", "submission_id": "click-3",
        "user_message_id": "ui:click-3:user", "assistant_message_id": "click-3:assistant", "connection_id": "shared", "model_id": "model-a"})).unwrap();
    let ended = process.wait_with_output().unwrap();
    assert!(ended.status.success(), "{}{}", String::from_utf8_lossy(&ended.stdout), String::from_utf8_lossy(&ended.stderr));
    let told = seen.lock().unwrap()[0]["messages"].to_string();
    assert!(told.contains("[UI Action Context]") && told.contains("milk"), "{told}");
    assert_eq!(waiting(), Value::Null);
    let shown = store.transcript_events(chat, 0, i64::MAX).unwrap().into_iter().rfind(|e| e.kind == "chat_user").unwrap();
    assert_eq!(shown.payload["content"], "Save it");
}
