// SPDX-License-Identifier: AGPL-3.0-only
//! Formulas as text, for places that cannot draw them: the terminal and one-line previews.

use std::borrow::Cow;
use std::iter::Peekable;

/// Text with its formulas written as `tex_text` writes them. A price such as `$5` stays a price.
pub fn formulas_as_text(source: &str) -> Cow<'_, str> {
    if !source.contains(['$', '\\']) { return source.into(); }
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find(['$', '\\']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match formula_at(rest, out.chars().next_back()) {
            Some((tex, len)) => { out.push_str(&tex_text(tex).replace('\n', " ")); rest = &rest[len..]; }
            None => { let (first, after) = rest.split_at(1); out.push_str(first); rest = after; }
        }
    }
    out.push_str(rest);
    out.into()
}

/// The formula at the start of the text, and how many bytes it takes with its marks.
fn formula_at(text: &str, previous: Option<char>) -> Option<(&str, usize)> {
    for (open, close) in [("$$", "$$"), ("\\(", "\\)"), ("\\[", "\\]")] {
        let Some(body) = text.strip_prefix(open) else { continue };
        let end = body.find(close)?;
        return Some((body[..end].trim(), open.len() + end + close.len())).filter(|(tex, _)| !tex.is_empty());
    }
    let body = text.strip_prefix('$')?;
    if previous.is_some_and(|c| c == '\\' || c.is_ascii_alphanumeric()) || body.starts_with(char::is_whitespace) { return None; }
    let line = body.split('\n').next()?;
    let end = line.match_indices('$').map(|(at, _)| at).find(|at| !line[..*at].ends_with('\\'))?;
    let tex = &line[..end];
    let price = line[end + 1..].starts_with(|c: char| c.is_ascii_digit() || c == '$');
    (!tex.is_empty() && !tex.ends_with(char::is_whitespace) && !price).then_some((tex, end + 2))
}

/// Readable text for common TeX. Unknown commands keep their name.
pub fn tex_text(tex: &str) -> String {
    let tex = tex.trim();
    let mut out = String::with_capacity(tex.len());
    let mut chars = tex.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut name = String::new();
                while let Some(c) = chars.next_if(char::is_ascii_alphabetic) { name.push(c); }
                if name.is_empty() {
                    match chars.next() { Some('\\') => out.push('\n'), Some(',' | ';' | ':' | ' ' | '!') => out.push(' '), Some(c) => out.push(c), None => {} }
                    continue;
                }
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let (top, bottom) = (tex_group(&mut chars), tex_group(&mut chars));
                        out.push_str(&format!("{}/{}", tex_wrapped(&top), tex_wrapped(&bottom)));
                    }
                    "sqrt" => out.push_str(&format!("√{}", tex_wrapped(&tex_group(&mut chars)))),
                    "text" | "mathrm" | "mathbf" | "mathit" | "mathbb" | "mathcal" | "operatorname" | "textbf" | "boxed" => out.push_str(&tex_group(&mut chars)),
                    "begin" | "end" => { tex_group(&mut chars); }
                    "left" | "right" | "big" | "Big" | "bigl" | "bigr" | "displaystyle" | "limits" => {}
                    "quad" | "qquad" => out.push_str("  "),
                    _ => match TEX.iter().find(|(command, _)| *command == name) { Some((_, symbol)) => out.push_str(symbol), None => out.push_str(&name) },
                }
            }
            '^' | '_' => {
                let group = tex_group(&mut chars);
                let table = if c == '^' { SUPERSCRIPT } else { SUBSCRIPT };
                let small: Option<String> = group.chars().map(|c| table.iter().find(|(from, _)| *from == c).map(|(_, to)| *to)).collect();
                match small { Some(small) => out.push_str(&small), None => { out.push(c); out.push_str(&tex_wrapped(&group)); } }
            }
            '{' | '}' | '&' => {}
            _ => out.push(c),
        }
    }
    out.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
}

fn tex_group(chars: &mut Peekable<std::str::Chars<'_>>) -> String {
    while chars.next_if(|c| *c == ' ').is_some() {}
    match chars.next() {
        Some('{') => {
            let (mut depth, mut group) = (1, String::new());
            for c in chars.by_ref() {
                match c { '{' => depth += 1, '}' => depth -= 1, _ => {} }
                if depth == 0 { break; }
                group.push(c);
            }
            tex_text(&group)
        }
        Some('\\') => {
            let mut name = String::from("\\");
            while let Some(c) = chars.next_if(char::is_ascii_alphabetic) { name.push(c); }
            tex_text(&name)
        }
        Some(c) => c.to_string(),
        None => String::new(),
    }
}

fn tex_wrapped(group: &str) -> String {
    if group.chars().all(char::is_alphanumeric) { group.to_string() } else { format!("({group})") }
}

const TEX: &[(&str, &str)] = &[
    ("alpha", "α"), ("beta", "β"), ("gamma", "γ"), ("delta", "δ"), ("epsilon", "ε"), ("varepsilon", "ε"), ("zeta", "ζ"), ("eta", "η"),
    ("theta", "θ"), ("lambda", "λ"), ("mu", "μ"), ("nu", "ν"), ("xi", "ξ"), ("pi", "π"), ("rho", "ρ"), ("sigma", "σ"), ("tau", "τ"),
    ("phi", "φ"), ("varphi", "φ"), ("chi", "χ"), ("psi", "ψ"), ("omega", "ω"), ("Gamma", "Γ"), ("Delta", "Δ"), ("Theta", "Θ"),
    ("Lambda", "Λ"), ("Sigma", "Σ"), ("Phi", "Φ"), ("Psi", "Ψ"), ("Omega", "Ω"), ("Pi", "Π"), ("sum", "∑"), ("prod", "∏"), ("int", "∫"),
    ("partial", "∂"), ("nabla", "∇"), ("infty", "∞"), ("times", "×"), ("cdot", "·"), ("div", "÷"), ("pm", "±"), ("mp", "∓"),
    ("le", "≤"), ("leq", "≤"), ("ge", "≥"), ("geq", "≥"), ("neq", "≠"), ("ne", "≠"), ("approx", "≈"), ("equiv", "≡"), ("sim", "∼"),
    ("propto", "∝"), ("in", "∈"), ("notin", "∉"), ("subset", "⊂"), ("subseteq", "⊆"), ("cup", "∪"), ("cap", "∩"), ("emptyset", "∅"),
    ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("land", "∧"), ("lor", "∨"), ("to", "→"), ("rightarrow", "→"), ("leftarrow", "←"),
    ("Rightarrow", "⇒"), ("Leftrightarrow", "⇔"), ("implies", "⇒"), ("iff", "⇔"), ("mapsto", "↦"), ("ldots", "…"), ("cdots", "⋯"),
    ("dots", "…"), ("langle", "⟨"), ("rangle", "⟩"), ("mid", "|"), ("circ", "∘"), ("star", "⋆"), ("angle", "∠"), ("perp", "⊥"),
];
const SUPERSCRIPT: &[(char, char)] = &[
    ('0', '⁰'), ('1', '¹'), ('2', '²'), ('3', '³'), ('4', '⁴'), ('5', '⁵'), ('6', '⁶'), ('7', '⁷'), ('8', '⁸'), ('9', '⁹'),
    ('+', '⁺'), ('-', '⁻'), ('=', '⁼'), ('(', '⁽'), (')', '⁾'), ('n', 'ⁿ'), ('i', 'ⁱ'), ('T', 'ᵀ'), ('x', 'ˣ'), ('k', 'ᵏ'),
];
const SUBSCRIPT: &[(char, char)] = &[
    ('0', '₀'), ('1', '₁'), ('2', '₂'), ('3', '₃'), ('4', '₄'), ('5', '₅'), ('6', '₆'), ('7', '₇'), ('8', '₈'), ('9', '₉'),
    ('+', '₊'), ('-', '₋'), ('=', '₌'), ('(', '₍'), (')', '₎'), ('i', 'ᵢ'), ('j', 'ⱼ'), ('n', 'ₙ'), ('k', 'ₖ'), ('t', 'ₜ'), ('x', 'ₓ'),
];
