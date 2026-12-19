use super::*;

/// Un modelo en memoria, como el que guarda la base de datos.
#[derive(Default)]
struct Model {
    totals: Totals,
    counts: HashMap<String, Count>,
}

impl Model {
    fn learn(&mut self, m: &Input, spam: bool) {
        for t in tokens(m) {
            let c = self.counts.entry(t).or_default();
            if spam { c.spam += 1 } else { c.ham += 1 }
        }
        if spam { self.totals.spam += 1 } else { self.totals.ham += 1 }
    }
    fn score(&self, m: &Input) -> f64 {
        score(&tokens(m), self.totals, &self.counts)
    }
}

fn msg<'a>(subject: &'a str, from: &'a str, text: &'a str) -> Input<'a> {
    Input { subject, from: Some(from), text: Some(text), html: None }
}

const SPAM: &[(&str, &str, &str)] = &[
    (
        "¡Gana dinero rápido!",
        "promo@ofertas.biz",
        "Gana 5000€ al mes desde casa. Haz clic aquí: http://dinero-facil.biz/oferta",
    ),
    (
        "Oferta exclusiva viagra",
        "ventas@farma-barata.ru",
        "Compra viagra barata sin receta. Oferta exclusiva http://farma-barata.ru",
    ),
    (
        "Has ganado un premio",
        "premios@loteria.biz",
        "Enhorabuena, has ganado un iPhone. Reclama tu premio gratis http://loteria.biz",
    ),
    (
        "Préstamo inmediato",
        "info@credito-ya.biz",
        "Préstamo inmediato sin aval. Dinero en 24 horas. Haz clic http://credito-ya.biz",
    ),
    (
        "Últimas plazas: dinero gratis",
        "promo@ofertas.biz",
        "Dinero gratis, oferta exclusiva, haz clic ya http://dinero-facil.biz",
    ),
    (
        "Tu cuenta será bloqueada",
        "seguridad@banco-falso.ru",
        "Verifica tu cuenta ahora o será bloqueada. Haz clic http://banco-falso.ru/login",
    ),
];

const HAM: &[(&str, &str, &str)] = &[
    (
        "Reunión del lunes",
        "luis@empresa.es",
        "Hola, ¿nos vemos el lunes a las diez para revisar el presupuesto del proyecto?",
    ),
    (
        "Acta de la reunión",
        "marta@empresa.es",
        "Te paso el acta de la reunión de ayer con los acuerdos del proyecto.",
    ),
    (
        "Cena del viernes",
        "ana@familia.es",
        "¿Te apuntas a cenar el viernes en casa de los abuelos? Lleva postre.",
    ),
    (
        "Factura de diciembre",
        "facturas@luz.es",
        "Adjuntamos la factura de diciembre de tu contrato de luz.",
    ),
    (
        "Revisión del presupuesto",
        "luis@empresa.es",
        "He revisado el presupuesto; mañana lo comentamos en la reunión.",
    ),
    (
        "Fotos de la excursión",
        "ana@familia.es",
        "Te mando las fotos de la excursión del domingo con los niños.",
    ),
];

#[test]
fn learns_and_separates() {
    let mut m = Model::default();
    assert_eq!(m.score(&msg("hola", "x@y.z", "hola")), 0.5);
    for (s, f, t) in SPAM {
        m.learn(&msg(s, f, t), true);
    }
    for (s, f, t) in HAM {
        m.learn(&msg(s, f, t), false);
    }
    let spam = m.score(&msg(
        "Oferta: gana dinero",
        "otro@ofertas.biz",
        "Dinero gratis desde casa, haz clic http://dinero-facil.biz/ya",
    ));
    let ham = m.score(&msg(
        "Proyecto",
        "luis@empresa.es",
        "¿Revisamos el presupuesto del proyecto en la reunión del lunes?",
    ));
    assert!(spam > 0.9, "spam {spam}");
    assert!(ham < 0.1, "ham {ham}");
}

#[test]
fn tokens_cover_headers_links_and_html() {
    let t = tokens(&Input {
        subject: "Hola Mundo",
        from: Some("Ana@Example.COM"),
        text: None,
        html: Some("<p>Mira <a href=\"https://tienda.example.net/x\">esto</a></p><img src=x>"),
    });
    for want in [
        "subject:hola",
        "subject:mundo",
        "from:ana@example.com",
        "from-domain:example.com",
        "url:tienda.example.net",
        "has:html",
        "has:img",
        "mira",
        "esto",
    ] {
        assert!(t.contains(want), "{want} en {t:?}");
    }
    assert!(!t.iter().any(|w| w.contains("href")));
    let t = tokens(&msg("", "a@b.c", "llama al 600123456 ya"));
    assert!(t.contains("num:9"));
}

#[test]
fn chi2q_limits() {
    assert!((chi2q(0.0, 4) - 1.0).abs() < 1e-12);
    assert!(chi2q(200.0, 4) < 1e-12);
}
