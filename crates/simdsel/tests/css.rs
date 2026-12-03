use simdsel::prelude::*;

const HTML: &str = r#"\
<html>
<head>
  <title>T</title>
</head>
<body>
<div id="list">
  <div class="item" data-id="1"><h2 class="title">First &amp; best</h2><a class="link" href="/one">one</a><span class="price">$10</span></div>
  <div class="item" data-id="2"><h2 class="title">Second</h2><a class="link" href="/two">two</a><span class="price">$20</span></div>
</div>
</body></html>"#;

fn root(input: &str) -> Document<'_> {
    Document::parse_text(input).expect("valid HTML")
}

#[test]
fn css_root() {
    let root = root(HTML);

    assert_eq!(root.css(".item").unwrap().len(), 2);
    assert_eq!(
        root.css(".item .title::text").unwrap().getall(),
        vec!["First & best", "Second"]
    );
    assert_eq!(
        root.css(".item a.link::attr(href)").unwrap().getall(),
        vec!["/one", "/two"]
    );
    assert_eq!(
        root.css("[data-id='2'] .price::text").unwrap().get(),
        Some("$20".into())
    );
    assert_eq!(
        root.css(".item:nth-child(2) .title::text").unwrap().get(),
        Some("Second".into())
    );
}

#[test]
fn css_attr_not_equals() {
    // `[a!=v]` is `not(@a) or @a != v`, so a missing attribute matches too.
    let root = root(HTML);
    let hits = root.css("[data-id!='1']").unwrap();
    let html = hits.getall();
    assert!(html.iter().any(|html| html.contains("data-id=\"2\"")));
    assert!(html.iter().any(|html| html.contains("<title>T</title>")));
    // An empty expected value keeps requiring the attribute, as in cssselect.
    assert_eq!(root.css("[data-id!='']").unwrap().len(), 2);
}

#[test]
fn css_chained() {
    let root = root(HTML);

    let items = root.css(".item").unwrap();

    assert_eq!(items.len(), 2);
    assert_eq!(
        items.css(".title::text").unwrap().getall(),
        vec!["First & best", "Second"]
    );
    assert_eq!(
        items.css("a::attr(href)").unwrap().getall(),
        vec!["/one", "/two"]
    );
}

#[test]
fn missing_attrs() {
    let root = root(HTML);

    let item = root.css(".item").unwrap();
    assert_eq!(item.text(), Some("First & bestone$10".into()));

    let attrs = item.attrib().unwrap();
    assert!(attrs.iter().any(|(k, v)| k == "data-id" && v == "1"));
    assert_eq!(root.css(".missing").unwrap().get(), None);
}

#[test]
fn projection_gat_modes() {
    let root = root(HTML);

    assert_eq!(root.css_as::<Count>(".item").unwrap(), 2);
    assert_eq!(
        root.css_as::<Texts>(".item .title::text").unwrap(),
        vec!["First & best", "Second"]
    );
    assert_eq!(
        root.css_as::<Html>(".item .title").unwrap()[0],
        "<h2 class=\"title\">First &amp; best</h2>"
    );
    assert_eq!(root.css(".item").unwrap().len(), 2);
    assert_eq!(root.css_count(".item").unwrap(), 2);
}

#[test]
fn selector_owns_its_document() {
    // Owned bytes: the selector stays valid after the buffer that produced it
    // is gone, which is what a crawl step needs.
    fn build(body: Vec<u8>) -> Document<'static> {
        Document::parse_owned(body).expect("parse")
    }
    let owned = build(b"<div class=item><a href=/x>hi</a></div>".to_vec());
    assert_eq!(
        owned.css(".item a::attr(href)").unwrap().get(),
        Some("/x".into())
    );

    let html = String::from("<p class=x>hi</p>");
    let doc = Document::parse(html.as_bytes()).expect("parse");
    assert_eq!(doc.css("p::text").unwrap().get(), Some("hi".into()));

    // `parse` sniffs the encoding, `parse_text` treats the input as UTF-8.
    let bytes = b"<meta charset=windows-1252><p class=x>caf\xE9</p>";
    assert_eq!(
        Document::parse(bytes)
            .unwrap()
            .css("p::text")
            .unwrap()
            .get(),
        Some("caf\u{e9}".into())
    );
}

#[test]
fn split_shares_the_document() {
    let items = Document::parse_text(HTML)
        .unwrap()
        .css(".item")
        .unwrap()
        .split();

    assert_eq!(items.len(), 2);
    assert_eq!(
        items[1].css(".title::text").unwrap().get(),
        Some("Second".into())
    );
    assert_eq!(
        items[0].css("a::attr(href)").unwrap().get(),
        Some("/one".into())
    );
}

#[test]
fn owned_entries_are_lifetime_free() {
    // The selectors take the buffer over, so they can outlive the caller that
    // produced it (this is what a fetch-then-extract function returns).
    fn fetch_bytes(body: Vec<u8>) -> Document<'static> {
        Document::parse_owned(body).expect("parse")
    }
    fn fetch_text(html: String) -> Document<'static> {
        Document::parse_text_owned(html).expect("parse")
    }

    // `parse_owned` sniffs, so a declared legacy charset is honoured.
    let sniffed = fetch_bytes(b"<meta charset=windows-1252><p class=x>caf\xE9</p>".to_vec());
    assert_eq!(
        sniffed.css("p::text").unwrap().get(),
        Some("caf\u{e9}".into())
    );

    // `parse_text_owned` takes the text as UTF-8 as it is: the `<meta>` is
    // document data, not an encoding hint (sniffing valid UTF-8 as
    // windows-1252 would give "caf\u{c3}\u{a9}").
    let decoded = fetch_text("<meta charset=windows-1252><p class=x>café</p>".to_string());
    assert_eq!(decoded.css("p::text").unwrap().get(), Some("café".into()));

    // Options still apply to owned input.
    let spec = Document::parse_owned_with(
        b"<p>x".to_vec(),
        ParseOptions {
            repair: RepairMode::Spec,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(spec.css("html").unwrap().len(), 1);
}

#[test]
fn compiled_selector_and_node_handle() {
    let doc = Document::parse_text("<div><p>a</p><p>b</p></div>").unwrap();
    let selector = Selector::parse("p").unwrap();

    assert_eq!(selector.select(&doc).unwrap().len(), 2);

    let first = doc.css("p").unwrap().first().unwrap();
    assert_eq!(first.text(), "a");
    assert_eq!(first.parent().unwrap().name().as_deref(), Some("div"));
    assert_eq!(first.selection().css("b").unwrap().len(), 0);
}
