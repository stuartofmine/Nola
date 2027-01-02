// SPDX-License-Identifier: AGPL-3.0-only
//! Charts. In whatever form a model writes the data, each client gets the same names, series, colors and ticks,
//! and only draws them.

use serde_json::{json, Map, Value};

use crate::a2ui::{coerce_f64, num_to_json};

const NAMES: &[&str] = &["label", "name", "title", "category", "x", "key"];
const NUMBERS: &[&str] = &["value", "y", "count", "amount"];
/// The clients have this many colors for data, in the same order.
const COLORS: usize = 6;

#[derive(Default)]
struct Series { name: String, color: Option<Value>, points: Vec<Point> }
#[derive(Default)]
struct Point { name: String, number: Option<f64>, color: Option<Value> }

/// Adds `plot`: `names`, `series` (`name`, `color`, `values`), `colors` of single points, `ticks` of the value axis,
/// and what stands before (`prefix`) and behind (`suffix`) each number.
/// Without a number to show there is none.
pub(crate) fn settle(props: &mut Map<String, Value>) {
    let kind = match props.get("chartType").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "line" | "area" | "spline" => "line", "pie" => "pie", "donut" | "doughnut" | "ring" => "donut", _ => "bar",
    };
    props.insert("chartType".into(), json!(kind));
    props.remove("plot");
    let mut series = read(props);
    series.retain(|one| one.points.iter().any(|point| point.number.is_some()));
    if series.is_empty() { return; }
    let round = kind == "pie" || kind == "donut";
    if round { series.truncate(1); }

    let length = series.iter().map(|one| one.points.len()).max().unwrap_or(0);
    let given = list(props, "labels");
    let names: Vec<String> = (0..length).map(|at| {
        given.get(at).map(words).filter(|name| !name.is_empty())
            .or_else(|| series.iter().find_map(|one| one.points.get(at).map(|point| point.name.clone()).filter(|name| !name.is_empty())))
            .unwrap_or_else(|| (at + 1).to_string())
    }).collect();
    let mut plot = Map::from_iter([("names".to_string(), json!(names))]);
    if series.len() == 1 && (round || series[0].points.iter().any(|point| point.color.is_some())) {
        let own = series[0].color.clone().unwrap_or(json!(1));
        plot.insert("colors".into(), series[0].points.iter().enumerate()
            .map(|(at, point)| point.color.clone().unwrap_or_else(|| if round { json!(at % COLORS + 1) } else { own.clone() })).collect());
    }
    if !round {
        plot.insert("ticks".into(), ticks(series.iter().flat_map(|one| one.points.iter().filter_map(|point| point.number))));
    }
    plot.insert("series".into(), series.into_iter().enumerate().map(|(at, one)| {
        let mut values: Vec<Value> = one.points.iter().map(|point| point.number.map_or(Value::Null, num_to_json)).collect();
        values.resize(length, Value::Null);
        json!({"name": one.name, "color": one.color.unwrap_or_else(|| json!(at % COLORS + 1)), "values": values})
    }).collect());
    let (prefix, suffix) = around(props.get("unit").and_then(Value::as_str).unwrap_or("").trim());
    if !prefix.is_empty() { plot.insert("prefix".into(), json!(prefix)); }
    if !suffix.is_empty() { plot.insert("suffix".into(), json!(suffix)); }
    props.insert("plot".into(), Value::Object(plot));
}

/// `$5`, `5%`, `5万`, but `5 km`.
fn around(unit: &str) -> (String, String) {
    if unit.ends_with(['$', '€', '£', '¥', '￥', '₹', '₩', '₽', '₺', '₫', '฿']) { return (unit.into(), String::new()); }
    let word = unit.chars().take_while(|c| c.is_alphabetic() && (*c as u32) < 0x2e80).count() > 1;
    (String::new(), if word { format!(" {unit}") } else { unit.into() })
}

/// A number of a chart with its unit, as every client writes it.
pub(crate) fn amount(plot: &Value, number: f64) -> String {
    let part = |key: &str| plot.get(key).and_then(Value::as_str).unwrap_or("");
    format!("{}{}{}{}", if number < 0.0 { "-" } else { "" }, part("prefix"), number.abs(), part("suffix"))
}

fn list<'a>(props: &'a Map<String, Value>, key: &str) -> &'a [Value] { props.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice) }

fn words(value: &Value) -> String {
    match value { Value::String(text) => text.trim().to_string(), Value::Number(_) | Value::Bool(_) => value.to_string(), _ => String::new() }
}

fn first(fields: &Map<String, Value>, keys: &[&str]) -> String {
    keys.iter().filter_map(|key| fields.get(*key)).map(words).find(|text| !text.is_empty()).unwrap_or_default()
}

/// One of the colors for data, or a color in hexadecimal. Nothing else reaches a style sheet.
fn color(value: Option<&Value>) -> Option<Value> {
    let text = value?.as_str()?.trim().to_ascii_lowercase();
    let hex = text.strip_prefix('#').filter(|digits| digits.chars().all(|c| c.is_ascii_hexdigit()));
    Some(match text.as_str() {
        "accent" | "info" | "primary" | "blue" | "indigo" => json!(1),
        "success" | "green" | "teal" => json!(2),
        "warning" | "amber" | "orange" | "yellow" => json!(3),
        "purple" | "violet" | "plum" | "lavender" => json!(4),
        "danger" | "error" | "red" | "rose" | "pink" => json!(5),
        "neutral" | "gray" | "grey" | "slate" => json!(6),
        _ => match hex? {
            short if short.len() == 3 => json!(format!("#{}", short.chars().flat_map(|c| [c, c]).collect::<String>())),
            long if long.len() == 6 || long.len() == 8 => json!(format!("#{}", &long[..6])),
            _ => return None,
        },
    })
}

fn point(value: &Value) -> Point {
    match value {
        Value::Object(fields) => Point { name: first(fields, NAMES), number: NUMBERS.iter().find_map(|key| fields.get(*key).and_then(coerce_f64)), color: color(fields.get("color")) },
        Value::Array(pair) if pair.len() == 2 => Point { name: words(&pair[0]), number: coerce_f64(&pair[1]), color: None },
        Value::Bool(_) => Point::default(),
        number => Point { number: coerce_f64(number), ..Point::default() },
    }
}

fn read(props: &Map<String, Value>) -> Vec<Series> {
    let own = |fields: &Map<String, Value>, points| Series { name: first(fields, &["name", "label", "title", "key", "dataKey"]), color: color(fields.get("color")), points };
    let (series, rows) = (list(props, "series"), list(props, "data"));
    let objects = || series.iter().filter_map(Value::as_object);
    // [{ name, data: [...] }]
    let nested = |fields: &Map<String, Value>| ["data", "points", "values"].iter().find_map(|key| fields.get(*key).and_then(Value::as_array).cloned());
    if objects().any(|fields| nested(fields).is_some()) {
        return objects().map(|fields| own(fields, nested(fields).unwrap_or_default().iter().map(point).collect())).collect();
    }
    // [{ dataKey: "sales" }] beside data={[{ month, sales }]}
    let key_of = |fields: &Map<String, Value>| ["dataKey", "key"].iter().find_map(|key| fields.get(*key).and_then(Value::as_str).map(str::to_string));
    if !rows.is_empty() && objects().any(|fields| key_of(fields).is_some()) {
        return objects().filter_map(|fields| Some((fields, key_of(fields)?))).map(|(fields, key)| own(fields, column(props, rows, &key))).collect();
    }
    let rows = if series.is_empty() { rows } else { series };
    if rows.iter().any(|row| row.as_object().is_none_or(|fields| NUMBERS.iter().any(|key| fields.get(*key).and_then(coerce_f64).is_some()))) {
        return vec![Series { points: rows.iter().map(point).collect(), ..Series::default() }];
    }
    // [{ month, 2025: 3, 2026: 4 }]: each number beside the name is a series of its own.
    let keys: Vec<String> = match props.get("yKey") {
        Some(Value::String(key)) if !key.trim().is_empty() => vec![key.trim().into()],
        Some(Value::Array(keys)) if !keys.is_empty() => keys.iter().map(words).collect(),
        _ => {
            let name = name_key(props, rows);
            let mut keys: Vec<String> = Vec::new();
            for (key, value) in rows.iter().filter_map(Value::as_object).flatten() {
                if Some(key) != name.as_ref() && !["id", "color"].contains(&key.as_str()) && (value.is_number() || value.as_str().is_some_and(|text| text.trim().parse::<f64>().is_ok())) && !keys.contains(key) { keys.push(key.clone()); }
            }
            keys
        }
    };
    keys.into_iter().map(|key| Series { points: column(props, rows, &key), name: key, color: None }).collect()
}

/// Which field holds the names: the one that is given, a usual one, or the first with words in it.
fn name_key(props: &Map<String, Value>, rows: &[Value]) -> Option<String> {
    let row = rows.iter().find_map(Value::as_object)?;
    props.get("xKey").and_then(Value::as_str).map(str::trim).filter(|key| row.contains_key(*key)).map(str::to_string)
        .or_else(|| NAMES.iter().find(|key| row.contains_key(**key)).map(|key| key.to_string()))
        .or_else(|| ["year", "month", "date", "day", "time"].iter().find(|key| row.contains_key(**key)).map(|key| key.to_string()))
        .or_else(|| row.iter().find(|(_, value)| value.as_str().is_some_and(|text| text.trim().parse::<f64>().is_err())).map(|(key, _)| key.clone()))
}

fn column(props: &Map<String, Value>, rows: &[Value], key: &str) -> Vec<Point> {
    let name = name_key(props, rows);
    rows.iter().map(|row| Point { name: name.as_ref().and_then(|name| row.get(name)).map(words).unwrap_or_default(), number: row.get(key).and_then(coerce_f64), color: None }).collect()
}

/// Round numbers from below the least value to above the greatest. Zero is always among them, or small changes look large.
fn ticks(numbers: impl Iterator<Item = f64>) -> Value {
    let (least, most) = numbers.fold((0f64, 0f64), |(least, most), n| (least.min(n), most.max(n)));
    let most = if least == most { least + 1.0 } else { most };
    let raw = (most - least) * 1.05 / 4.0;
    let size = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|nice| raw / size <= *nice + 1e-9).unwrap_or(10.0) * size;
    let (low, high) = ((least / step).floor() as i64, (most / step - 1e-9).ceil() as i64);
    (low..=high).map(|at| num_to_json(at as f64 * step)).collect()
}
