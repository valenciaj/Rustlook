use super::*;
use PhishingLevel::{Caution, Danger};
use PhishingReason as R;

const HOST: &str = "imap.gmail.com";

fn known() -> (Vec<String>, Vec<(String, Vec<String>)>) {
    (
        vec!["ana@example.com".into()],
        vec![
            ("Luis Gómez".into(), vec!["luis@empresa.es".into(), "luis@casa.example.org".into()]),
            ("Marta".into(), vec!["marta@empresa.es".into()]),
        ],
    )
}

fn run(m: Input) -> Option<PhishingReport> {
    let (own, contacts) = known();
    check(&m, &Known { own: &own, contacts: &contacts, imap_host: HOST })
}

fn from(name: &str, email: &str) -> Option<PhishingReport> {
    run(Input { from_name: Some(name), from_email: Some(email), ..Default::default() })
}

fn html(body: &str) -> Option<PhishingReport> {
    run(Input { from_email: Some("news@tienda.com"), html: Some(body), ..Default::default() })
}

fn with_headers(headers: &str, body: Option<&str>) -> Option<PhishingReport> {
    let raw = format!("{headers}\r\nFrom: Banco <aviso@banco.com>\r\nSubject: x\r\n\r\nhola");
    run(Input {
        from_name: Some("Banco"),
        from_email: Some("aviso@banco.com"),
        raw: Some(raw.as_bytes()),
        html: body,
        text: None,
    })
}

fn misleading(shown: &str, actual: &str) -> R {
    R::MisleadingLink { shown: shown.into(), actual: actual.into() }
}

#[test]
fn ordinary_mail_is_silent() {
    assert_eq!(from("Luis Gómez", "luis@empresa.es"), None);
    assert_eq!(from("Luis Gómez", "LUIS@casa.example.org"), None);
    assert_eq!(from("luis@empresa.es", "luis@empresa.es"), None);
    assert_eq!(from("luis@vieja.com", "luis@empresa.es"), None, "a contact's odd name");
    assert_eq!(from("Marta", "otra@example.net"), None, "one word is not enough");
    assert_eq!(from("Tienda (soporte)", "hola@tienda.com"), None);
    assert_eq!(run(Input::default()), None);
    assert_eq!(html("<p>Hola</p><a href='https://click.track.net/1'>Ver oferta</a>"), None);
    assert_eq!(html("<a href='https://www.tienda.com/a'>tienda.com/a</a>"), None);
    assert_eq!(html("<a href='https://files.example.net/1'>informe.pdf</a>"), None);
    assert_eq!(html("<a href='https://files.example.net/1'>LEEME.md</a>"), None);
    assert_eq!(html("<a href='mailto:x@tienda.com'>otra@banco.com</a>"), None);
}

#[test]
fn names_that_lie() {
    let r = from("soporte@banco.com", "x@malo.net").unwrap();
    assert_eq!(r.level, Danger);
    let lie =
        R::NameShowsOtherAddress { shown: "soporte@banco.com".into(), actual: "x@malo.net".into() };
    assert_eq!(r.reasons, [lie]);
    // The same company with another subdomain, no.
    assert_eq!(from("soporte@banco.com", "x@mail.banco.com"), None);
    let list = from("soporte@banco.com via Lista", "lista@listas.org").unwrap();
    assert_eq!(list.level, Caution);

    let r = from("Gómez,  Luis", "luis@malo.net");
    assert_eq!(r, None, "surname first is not matched");
    let r = from("LUIS GÓMEZ", "luis@malo.net").unwrap();
    assert_eq!(r.level, Caution);
    let other =
        R::ContactOtherAddress { name: "Luis Gómez".into(), actual: "luis@malo.net".into() };
    assert_eq!(r.reasons, [other]);
}

#[test]
fn lookalike_domains() {
    let imitates = |r: Option<PhishingReport>| match r.map(|r| (r.level, r.reasons)) {
        Some((Danger, v)) => match &v[..] {
            [R::LookalikeSender { imitates, .. } | R::LookalikeLink { imitates, .. }] => {
                imitates.clone()
            }
            v => panic!("{v:?}"),
        },
        r => panic!("{r:?}"),
    };
    assert_eq!(imitates(from("x", "x@examp1e.com")), "example.com");
    assert_eq!(imitates(from("x", "x@ernpresa.es")), "empresa.es");
    // Cyrillic а, raw and in punycode.
    assert_eq!(imitates(from("x", "x@pаypal.com")), "paypal.com");
    assert_eq!(imitates(html("<a href='https://xn--pypal-4ve.com/'>Entrar</a>")), "paypal.com");
    // Real names with their own letters.
    assert_eq!(from("x", "x@españa.es"), None);
    assert_eq!(from("x", "x@почта.рф"), None);
}

#[test]
fn links_that_lie() {
    let r = html("<a href='https://malo.net/x'>https://www.<b>banco</b>.com/entrar</a>").unwrap();
    assert_eq!(
        (r.level, &r.reasons[..]),
        (Caution, &[misleading("www.banco.com", "malo.net")][..])
    );
    // Ways to hide it: entities, invisible characters, <base>, comments, odd case.
    for tricky in [
        "<a href='https://malo&#46;net/x'>banco&#46;com</a>",
        "<a href='https://malo.net/x'>ban\u{200b}co.com</a>",
        "<base href='https://malo.net/'><a href='x'>banco.com</a>",
        "<A title='>' HREF = https://malo.net/x >ban<!-- > -->co.com</A>",
        "<style><!-- <a href='https://banco.com'></style><a href='//malo.net'>banco.com</a>\
         <base href='https://malo.net/'><a href='https://malo.net'>banco.com",
    ] {
        let r = html(tricky).unwrap_or_else(|| panic!("{tricky}"));
        assert_eq!(r.reasons, [misleading("banco.com", "malo.net")], "{tricky}");
    }
    let r = html("<a href='https://banco.com@malo.net/'>Entrar</a>").unwrap();
    assert_eq!((r.level, &r.reasons[..]), (Danger, &[misleading("banco.com", "malo.net")][..]));
}

#[test]
fn links_rewritten_by_the_provider() {
    let safe = "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2F";
    assert_eq!(html(&format!("<a href='{safe}banco.com%2F&amp;data=1'>banco.com</a>")), None);
    let r = html(&format!("<a href='{safe}malo.net%2F&amp;data=1'>banco.com</a>")).unwrap();
    assert_eq!(r.reasons, [misleading("banco.com", "malo.net")]);
    let r = html("<a href='https://www.google.com/url?q=https://malo.net/'>banco.com</a>").unwrap();
    assert_eq!(r.reasons, [misleading("banco.com", "malo.net")]);
    assert_eq!(html("<a href='https://urldefense.com/v3/__https://x__;!!'>banco.com</a>"), None);
}

#[test]
fn ip_addresses_and_password_forms() {
    let ip = |h: &str| R::LinkToIp { host: h.into() };
    assert_eq!(html("<a href='http://8.8.4.4/x'>Ver</a>").unwrap().reasons, [ip("8.8.4.4")]);
    assert_eq!(html("<a href='http://134743044/'>Ver</a>").unwrap().reasons, [ip("8.8.4.4")]);
    assert_eq!(html("<a href='http://192.168.1.1/'>Router</a>"), None);
    let text = Input { text: Some("entra en (http://8.8.4.4/x)."), ..Default::default() };
    assert_eq!(run(text).unwrap().reasons, [ip("8.8.4.4")]);
    let r = html("<form><input type=PassWord></form>").unwrap();
    assert_eq!((r.level, &r.reasons[..]), (Danger, &[R::PasswordForm][..]));
}

#[test]
fn server_checks() {
    let unverified = R::SenderNotVerified { domain: "banco.com".into() };
    let fail = "Authentication-Results: mx.google.com;\r\n spf=pass smtp.mailfrom=x@malo.net;\r\n \
                dmarc=fail (p=REJECT sp=REJECT dis=NONE) header.from=banco.com";
    let r = with_headers(fail, None).unwrap();
    assert_eq!((r.level, &r.reasons[..]), (Danger, std::slice::from_ref(&unverified)));
    // On a list, or if the domain does not ask for anything, it is only a caution.
    let r = with_headers(&format!("{fail}\r\nList-Id: <l.example.org>"), None).unwrap();
    assert_eq!(r.level, Caution);
    let r = with_headers("Authentication-Results: mx.x.es; spf=fail; dkim=none", None).unwrap();
    assert_eq!((r.level, r.reasons), (Caution, vec![unverified]));

    for fine in [
        "X-Nothing: 1",
        "Authentication-Results: mx.google.com; dkim=fail; dkim=pass; spf=fail; dmarc=pass",
        "Authentication-Results: mx.google.com; spf=fail (dmarc=fail); dkim=pass",
        "Authentication-Results: mx.google.com; dmarc=fail; arc=pass (i=1)",
        "Authentication-Results: mx.x.es; none",
        // The lower one is not from our server.
        "Authentication-Results: mx.google.com; dmarc=pass\r\n\
         Authentication-Results: otro.net; dmarc=fail (p=reject)",
    ] {
        assert_eq!(with_headers(fine, None), None, "{fine}");
    }
}

#[test]
fn a_verified_sender_may_track_clicks_to_its_own_site() {
    let body = Some("<a href='https://click.track.net/1'>www.banco.com</a>");
    let ok = "Authentication-Results: mx.google.com; dmarc=pass header.from=banco.com";
    assert_eq!(with_headers(ok, body), None);
    // Written by the sender, not by the user's server: it proves nothing.
    let forged = "Authentication-Results: mx.malo.net; dmarc=pass header.from=banco.com";
    assert_eq!(with_headers(forged, body).unwrap().level, Caution);
    // Together with a sender that cannot be verified, it is serious.
    let bad = "Authentication-Results: mx.google.com; dmarc=fail (p=NONE)\r\n\
               Reply-To: <banco@gratis.net>";
    let r = with_headers(bad, body).unwrap();
    assert_eq!(r.level, Danger);
    assert_eq!(r.reasons.last(), Some(&R::ReplyElsewhere { address: "banco@gratis.net".into() }));
    // On its own, replying elsewhere is normal.
    assert_eq!(with_headers("Reply-To: <banco@gratis.net>", None), None);
}

#[test]
fn hostile_input_is_bounded() {
    let many: String =
        (0..2000).map(|i| format!("<a href='https://malo{i}.net'>banco.com</a>")).collect();
    assert_eq!(html(&many).unwrap().reasons.len(), MAX_REASONS);
    let long = format!("<a href='https://{}.malo.net'>banco.com</a>", "a.".repeat(80) + "a");
    let r = html(&long).unwrap();
    assert!(matches!(&r.reasons[0], R::MisleadingLink { actual, .. } if actual.ends_with('…')));
}

#[test]
fn links_outside_the_senders_site() {
    let leaves = |from: &str, link: &str| leaves_site(from, &link.parse().unwrap());
    assert!(!leaves("news@mail.Example.com", "https://www.example.com/x"));
    assert!(!leaves("ana@intranet", "http://intranet/x"));
    assert!(leaves("ana@example.com", "https://example.org/"));
    assert!(leaves("ana@example.com", "http://203.0.113.7/"));
    assert!(leaves("ana@one.github.io", "https://two.github.io/"));
    assert!(!leaves("ana@example.com", "mailto:luis@example.org"));
    assert!(!leaves("", "https://example.org/"));
}
