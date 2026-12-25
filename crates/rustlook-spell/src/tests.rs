// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

/// The dictionaries that ship with the Windows and macOS builds.
fn bundled() -> Vec<Available> {
    find(&[Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")])
}

fn speller(codes: &[&str]) -> Speller {
    let all = bundled();
    let load = |c: &&str| Arc::new(load(all.iter().find(|a| a.code == **c).unwrap()).unwrap());
    Speller::new(codes.iter().map(load).collect(), [])
}

fn texts(text: &str) -> Vec<String> {
    words(text).into_iter().map(|w| w.text).collect()
}

#[test]
fn spanish() {
    let mut s = speller(&["es_ES"]);
    let text = "Hola, Lucía:\n¿Vienes a la reunion del jueves? Haver si acavamos pronto.";
    let errors = s.errors(text);
    let found: Vec<&str> = errors.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(found, ["reunion", "Haver", "acavamos"]);
    // Positions are in characters, although there are accents before.
    let w = &errors[0];
    let slice: String = text.chars().skip(w.start).take(w.end - w.start).collect();
    assert_eq!(slice, "reunion");
    assert!(s.suggest("reunion", 5).contains(&"reunión".to_string()));
    assert!(s.suggest("acavamos", 5).contains(&"acabamos".to_string()));
}

#[test]
fn several_languages_at_once() {
    let mut es = speller(&["es_ES"]);
    assert!(!es.is_correct("meeting"));
    let mut both = speller(&["es_ES", "en_US"]);
    assert_eq!(both.languages().collect::<Vec<_>>(), ["es_ES", "en_US"]);
    assert!(both.is_correct("meeting") && both.is_correct("reunión"));
    assert!(both.is_correct("don’t") && both.is_correct("Don't"));
    assert!(!both.is_correct("meetinng"));
    assert!(both.suggest("meetinng", 3).len() <= 3);
}

#[test]
fn own_words() {
    let mut s = speller(&["es_ES"]);
    assert!(!s.is_correct("Rustlook"));
    s.accept("Rustlook");
    assert!(s.is_correct("Rustlook") && s.is_correct("rustlook"));
    // Without dictionaries nothing is marked.
    assert!(Speller::default().errors("asdf qwer").is_empty());
}

#[test]
fn skips_what_is_not_prose() {
    assert_eq!(
        texts("Mira https://a.example/x, ana@example.com, informe.pdf, /etc/hosts y la NASA 3D."),
        ["Mira", "la"]
    );
    assert_eq!(texts("fin.Otra y/o 'hola' bien-hecho"), ["fin", "Otra", "hola", "bien", "hecho"]);
    assert_eq!(texts("東京 สวัสดี hola"), ["hola"]);
}

#[test]
fn skips_quote_and_signature() {
    let text = "Vale\n\n-- \nAna Prz\n\nEl 1/2, Bob Smth escribió:\n> holaa\n> adios\nGracias\n";
    assert_eq!(texts(text), ["Vale", "Gracias"]);
    let w = words(text).pop().unwrap();
    assert_eq!(text.chars().skip(w.start).take(7).collect::<String>(), "Gracias");
}

#[test]
fn finds_and_picks() {
    let all = bundled();
    assert_eq!(all.iter().map(|a| a.code.as_str()).collect::<Vec<_>>(), ["en_US", "es_ES"]);
    let s = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(pick(&all, &[], &s(&["es_ES.UTF-8", "es", "C"])), ["es_ES"]);
    assert_eq!(pick(&all, &[], &s(&["es-MX"])), ["es_ES"]);
    assert_eq!(pick(&all, &[], &s(&["en_GB", "en"])), ["en_US"]);
    assert_eq!(pick(&all, &[], &s(&["fr_FR", "es"])), ["es_ES"]);
    assert!(pick(&all, &[], &s(&["C"])).is_empty());
    assert_eq!(pick(&all, &s(&["en_US", "fr_FR"]), &s(&["es"])), ["en_US"]);
    assert_eq!(language_name("es_ES", &all), "Español");
    assert_eq!(language_name("tlh", &all), "tlh");
    let british = Available { code: "en_GB".into(), ..all[0].clone() };
    assert_eq!(language_name("en_GB", &[all[0].clone(), british]), "English (GB)");
}

#[test]
fn old_encodings() {
    let dir = tempfile::tempdir().unwrap();
    let hunspell = dir.path().join("hunspell");
    std::fs::create_dir(&hunspell).unwrap();
    std::fs::write(hunspell.join("xx_XX.aff"), "SET ISO8859-1\n").unwrap();
    std::fs::write(hunspell.join("xx_XX.dic"), b"1\nma\xf1ana\n").unwrap();
    std::fs::write(hunspell.join("hyph_xx.dic"), "x").unwrap();
    let all = find(&[dir.path().into()]);
    assert_eq!(all.len(), 1);
    let mut s = Speller::new(vec![Arc::new(load(&all[0]).unwrap())], []);
    assert!(s.is_correct("mañana") && !s.is_correct("manana"));
}
