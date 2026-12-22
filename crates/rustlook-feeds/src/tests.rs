use super::*;

const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>Blog &amp; noticias</title>
  <link>https://blog.example.com/</link>
  <description>Lo último</description>
  <item>
    <title>Primera</title>
    <link>https://blog.example.com/1</link>
    <guid isPermaLink="false">abc-1</guid>
    <pubDate>Fri, 18 Dec 2026 10:00:00 +0100</pubDate>
    <author>ana@example.com (Ana)</author>
    <description><![CDATA[<p>Hola <b>mundo</b><script>alert(1)</script></p>]]></description>
  </item>
  <item>
    <title>Sin guid</title>
    <link>/2</link>
    <description>Texto &lt;i&gt;con&lt;/i&gt; HTML escapado</description>
  </item>
</channel></rss>"#;

const ATOM: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title type="html">Mi &lt;b&gt;Atom&lt;/b&gt;</title>
  <link href="https://atom.example.org/"/>
  <link rel="self" href="https://atom.example.org/feed.xml"/>
  <id>urn:uuid:1</id>
  <updated>2026-12-18T09:00:00Z</updated>
  <entry>
    <title>Entrada</title>
    <link rel="alternate" href="https://atom.example.org/e1"/>
    <id>tag:atom.example.org,2026:e1</id>
    <updated>2026-12-18T09:00:00Z</updated>
    <author><name>Luis</name></author>
    <content type="html">&lt;p&gt;Cuerpo &lt;img src="x.png" onerror="alert(1)"&gt;&lt;/p&gt;</content>
  </entry>
</feed>"#;

#[test]
fn rss2() {
    let f = parse(RSS.as_bytes(), "https://blog.example.com/feed").unwrap();
    assert_eq!(f.title, "Blog & noticias");
    assert_eq!(f.site_url.as_deref(), Some("https://blog.example.com/"));
    assert_eq!(f.items.len(), 2);
    let a = &f.items[0];
    assert_eq!(a.guid, "abc-1");
    assert_eq!(a.title, "Primera");
    assert_eq!(a.link.as_deref(), Some("https://blog.example.com/1"));
    assert_eq!(a.published.unwrap().to_rfc3339(), "2026-12-18T09:00:00+00:00");
    assert!(a.content.contains("<b>mundo</b>"));
    assert!(!a.content.contains("script"), "{}", a.content);
    let b = &f.items[1];
    assert!(!b.guid.is_empty());
    assert_eq!(b.link.as_deref(), Some("https://blog.example.com/2"));
    // Reading again gives the same identifiers (otherwise they would be duplicated).
    let again = parse(RSS.as_bytes(), "https://blog.example.com/feed").unwrap();
    assert_eq!(again.items[1].guid, b.guid);
}

#[test]
fn atom() {
    let f = parse(ATOM.as_bytes(), "https://atom.example.org/feed.xml").unwrap();
    assert_eq!(f.title, "Mi Atom");
    assert_eq!(f.site_url.as_deref(), Some("https://atom.example.org/"));
    let e = &f.items[0];
    assert_eq!(e.guid, "tag:atom.example.org,2026:e1");
    assert_eq!(e.author.as_deref(), Some("Luis"));
    assert_eq!(e.link.as_deref(), Some("https://atom.example.org/e1"));
    assert!(e.content.contains("Cuerpo"));
    assert!(!e.content.contains("onerror"), "{}", e.content);
}

#[test]
fn rss1_and_errors() {
    let rdf = r#"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/">
  <channel rdf:about="https://r.example/"><title>RDF</title><link>https://r.example/</link></channel>
  <item rdf:about="https://r.example/a"><title>A</title><link>https://r.example/a</link></item>
</rdf:RDF>"#;
    let f = parse(rdf.as_bytes(), "https://r.example/rss").unwrap();
    assert_eq!((f.title.as_str(), f.items.len()), ("RDF", 1));
    assert!(looks_like_feed(rdf.as_bytes()));
    assert!(looks_like_feed(RSS.as_bytes()));
    assert!(!looks_like_feed(b"<!DOCTYPE html><html><head></head></html>"));
    assert!(parse(b"<html><body>hola</body></html>", "https://x/").is_err());
}

#[test]
fn discovers_feeds_in_pages() {
    let html = r#"<html><head>
      <link rel="stylesheet" href="/s.css">
      <link rel="alternate" type="application/rss+xml" title="RSS" href="/feed.xml">
      <LINK REL='alternate' TYPE='application/atom+xml' HREF='https://otro.example/atom?a=1&amp;b=2'>
      <link rel="alternate" hreflang="en" href="/en/">
      <link rel="alternate" type="application/rss+xml" href="/feed.xml">
    </head></html>"#;
    assert_eq!(
        discover(html, "https://blog.example.com/post/1"),
        vec!["https://blog.example.com/feed.xml", "https://otro.example/atom?a=1&b=2"]
    );
}

#[test]
fn opml_roundtrip() {
    let src = r#"<?xml version="1.0"?>
<opml version="1.0"><head><title>Suscripciones</title></head><body>
  <outline text="Suelto" xmlUrl="https://a.example/rss" htmlUrl="https://a.example/"/>
  <outline text="Tecnología">
    <outline title="B &amp; C" type="rss" xmlUrl="https://b.example/atom"/>
    <outline text="Sub"><outline text="D" xmlUrl="https://d.example/rss"/></outline>
  </outline>
</body></opml>"#;
    let feeds = parse_opml(src).unwrap();
    assert_eq!(feeds.len(), 3);
    assert_eq!(feeds[0].folder, None);
    assert_eq!(feeds[0].html_url.as_deref(), Some("https://a.example/"));
    assert_eq!(
        (feeds[1].title.as_str(), feeds[1].folder.as_deref()),
        ("B & C", Some("Tecnología"))
    );
    assert_eq!(feeds[2].folder.as_deref(), Some("Sub"));
    let out = write_opml("Rustlook", &feeds);
    assert!(out.contains("B &amp; C"));
    let mut back = parse_opml(&out).unwrap();
    let mut orig = feeds.clone();
    back.sort_by(|a, b| a.xml_url.cmp(&b.xml_url));
    orig.sort_by(|a, b| a.xml_url.cmp(&b.xml_url));
    assert_eq!(back, orig);
    assert!(parse_opml("<html/>").is_err());
}
