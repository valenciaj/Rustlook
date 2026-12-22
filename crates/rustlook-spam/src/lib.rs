// SPDX-License-Identifier: GPL-3.0-or-later
//! Junk mail filter that learns from what the user marks.
//!
//! It is a Robinson-style Bayesian classifier with Fisher combination
//! (the one in SpamBayes and Bogofilter): each word gives a spam probability and
//! the clearest ones are combined with a chi-square. The result goes from 0
//! (good mail) to 1 (spam); in between, unsure.

use std::collections::{BTreeSet, HashMap};

/// What is looked at in a message.
#[derive(Debug, Clone, Default)]
pub struct Input<'a> {
    pub subject: &'a str,
    pub from: Option<&'a str>,
    pub text: Option<&'a str>,
    pub html: Option<&'a str>,
}

/// Times a word appeared in spam and in good mail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub spam: u32,
    pub ham: u32,
}

/// Messages learned of each class.
pub type Totals = Count;

/// Maximum words read per message (huge messages add nothing more).
const MAX_WORDS: usize = 3000;
/// Clearest words that count towards the decision.
const MAX_DISCRIMINATORS: usize = 150;
/// Strength of the prior probability (0.5) against few occurrences.
const STRENGTH: f64 = 0.45;
const PRIOR: f64 = 0.5;
/// A word only counts if it is at least this far from 0.5.
const MIN_DEV: f64 = 0.1;

/// Distinct words of a message, prefixed according to where they come from.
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

/// Words of 3 to 24 characters, in lowercase. Anything that is a long number is reduced to
/// its shape ("num:6") so loose figures are not learned.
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

/// Domains of the links (`http://domain/...`).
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

/// Spam probability of a word (Robinson): pulls towards 0.5 if rarely seen.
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

/// Probability that a chi-square with `v` (even) degrees exceeds `x2`.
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

/// Score from 0 (good) to 1 (spam). With nothing learned it returns 0.5.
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
