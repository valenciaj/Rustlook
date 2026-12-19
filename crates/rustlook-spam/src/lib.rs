// SPDX-License-Identifier: GPL-3.0-or-later
//! Filtro de correo no deseado que aprende de lo que el usuario marca.
//!
//! Es un clasificador bayesiano «a lo Robinson» con combinación de Fisher
//! (la de SpamBayes y Bogofilter): cada palabra da una probabilidad de spam y
//! las más claras se combinan con una chi-cuadrado. El resultado va de 0
//! (correo bueno) a 1 (spam); en medio, dudoso.

use std::collections::{BTreeSet, HashMap};

/// Lo que se mira de un mensaje.
#[derive(Debug, Clone, Default)]
pub struct Input<'a> {
    pub subject: &'a str,
    pub from: Option<&'a str>,
    pub text: Option<&'a str>,
    pub html: Option<&'a str>,
}

/// Veces que una palabra salió en spam y en correo bueno.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub spam: u32,
    pub ham: u32,
}

/// Mensajes aprendidos de cada clase.
pub type Totals = Count;

/// Máximo de palabras que se leen por mensaje (los mensajes enormes no aportan más).
const MAX_WORDS: usize = 3000;
/// Palabras más claras que cuentan para la decisión.
const MAX_DISCRIMINATORS: usize = 150;
/// Fuerza de la probabilidad a priori (0,5) frente a pocas apariciones.
const STRENGTH: f64 = 0.45;
const PRIOR: f64 = 0.5;
/// Una palabra solo cuenta si se aleja al menos esto de 0,5.
const MIN_DEV: f64 = 0.1;

/// Palabras distintas de un mensaje, con prefijo según de dónde salen.
pub fn tokens(m: &Input) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for w in words(m.subject).take(100) {
        out.insert(format!("subject:{w}"));
    }
    if let Some(from) = m.from {
        let from = from.trim().to_lowercase();
        out.insert(format!("from:{from}"));
        if let Some((_, domain)) = from.rsplit_once('@') {
            out.insert(format!("from-domain:{domain}"));
        }
    }
    let text_owned;
    let body = match (m.text, m.html) {
        (Some(t), _) if !t.trim().is_empty() => t,
        (_, Some(h)) => {
            text_owned = strip_html(h);
            &text_owned
        }
        _ => "",
    };
    if let Some(h) = m.html {
        out.insert("has:html".into());
        for d in link_domains(h) {
            out.insert(format!("url:{d}"));
        }
        if h.to_ascii_lowercase().contains("<img") {
            out.insert("has:img".into());
        }
    }
    for d in link_domains(body) {
        out.insert(format!("url:{d}"));
    }
    for w in words(body).take(MAX_WORDS) {
        out.insert(w);
    }
    if body.trim().is_empty() {
        out.insert("body:empty".into());
    }
    out
}

/// Palabras de 3 a 24 caracteres, en minúsculas. Lo que es todo número largo
/// se reduce a su forma («num:6») para no aprender cifras sueltas.
fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '€' | '!' | '\'' | '-')))
        .map(|w| w.trim_matches(|c| matches!(c, '\'' | '-')))
        .filter(|w| (3..=24).contains(&w.chars().count()))
        .map(|w| {
            if w.chars().all(|c| c.is_ascii_digit()) {
                format!("num:{}", w.len())
            } else {
                w.to_lowercase()
            }
        })
}

fn strip_html(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    let mut in_tag = false;
    for c in h.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
}

/// Dominios de los enlaces (`http://dominio/...`).
fn link_domains(s: &str) -> Vec<String> {
    let lower = s.to_ascii_lowercase();
    let mut out = Vec::new();
    for scheme in ["http://", "https://"] {
        let mut rest = lower.as_str();
        while let Some(i) = rest.find(scheme) {
            rest = &rest[i + scheme.len()..];
            let host: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                .collect();
            if host.contains('.') {
                out.push(host);
            }
        }
    }
    out
}

/// Probabilidad de spam de una palabra (Robinson): tira hacia 0,5 si se ha visto poco.
fn word_prob(c: Count, t: Totals) -> f64 {
    let spam_ratio = c.spam as f64 / t.spam.max(1) as f64;
    let ham_ratio = c.ham as f64 / t.ham.max(1) as f64;
    let n = (c.spam + c.ham) as f64;
    if spam_ratio + ham_ratio == 0.0 {
        return PRIOR;
    }
    let p = spam_ratio / (spam_ratio + ham_ratio);
    (STRENGTH * PRIOR + n * p) / (STRENGTH + n)
}

/// Probabilidad de que una chi-cuadrado con `v` grados (par) supere `x2`.
fn chi2q(x2: f64, v: usize) -> f64 {
    let m = x2 / 2.0;
    let mut term = (-m).exp();
    let mut sum = term;
    for i in 1..v / 2 {
        term *= m / i as f64;
        sum += term;
    }
    sum.min(1.0)
}

/// Puntuación de 0 (bueno) a 1 (spam). Sin nada aprendido devuelve 0,5.
pub fn score(tokens: &BTreeSet<String>, totals: Totals, counts: &HashMap<String, Count>) -> f64 {
    let mut probs: Vec<f64> = tokens
        .iter()
        .filter_map(|t| counts.get(t))
        .map(|c| word_prob(*c, totals))
        .filter(|p| (p - 0.5).abs() >= MIN_DEV)
        .collect();
    if probs.is_empty() {
        return 0.5;
    }
    probs.sort_by(|a, b| (b - 0.5).abs().total_cmp(&(a - 0.5).abs()));
    probs.truncate(MAX_DISCRIMINATORS);
    let n = probs.len();
    let (mut ln_ham, mut ln_spam) = (0.0, 0.0);
    for p in &probs {
        let p = p.clamp(1e-6, 1.0 - 1e-6);
        ln_ham += p.ln();
        ln_spam += (1.0 - p).ln();
    }
    let spam = 1.0 - chi2q(-2.0 * ln_spam, 2 * n);
    let ham = 1.0 - chi2q(-2.0 * ln_ham, 2 * n);
    ((spam - ham + 1.0) / 2.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests;
