//! Integration tests for the public CSS selection API.
//!
//! Covers selector matching and result extraction through `Document` and
//! `Selection`. Compatibility with Parsel is tested in the Python suite;
//! selector-engine internals are tested alongside their implementation.

use simdsel::prelude::*;

const HTML: &str = r#"
<div class="item" data-id="1"><h2 class="title">First &amp; best</h2><a class="link" href="/one">one</a><span class="price">$10</span></div>
<div class="item" data-id="2"><h2 class="title">Second</h2><a class="link" href="/two">two</a><span class="price">$20</span></div>
"#;

/// Parses HTML using the default fast parsing mode.
fn parse_fast(html: &str) -> Document<'_> {
    Document::parse_str(html).expect("valid HTML")
}

/// Parses HTML with browser-style tree repair enabled.
fn parse_spec(html: &str) -> Document<'_> {
    Document::parse_str_with(html, RepairMode::Spec).expect("valid HTML")
}

/// Returns the number of elements matching a CSS selector.
fn count(html: &str, query: &str) -> usize {
    parse_spec(html).css(query).unwrap().len()
}

#[test]
fn document_queries() {
    let doc = parse_fast(HTML);

    assert_eq!(doc.css(".item").unwrap().len(), 2);
    assert_eq!(
        doc.css("[data-id='2'] .price::text").unwrap().get(),
        Some("$20".into())
    );
    assert_eq!(
        doc.css(".item:nth-child(2) .title::text").unwrap().get(),
        Some("Second".into())
    );
    assert_eq!(doc.css(".missing").unwrap().get(), None);
}

#[test]
fn selection_queries() {
    let doc = parse_fast(HTML);
    let items = doc.css(".item").unwrap();

    assert_eq!(items.len(), 2);
    assert_eq!(
        items.css(".title::text").unwrap().getall(),
        vec!["First & best", "Second"]
    );
    assert_eq!(
        items.css("a::attr(href)").unwrap().getall(),
        vec!["/one", "/two"]
    );

    assert_eq!(items.text(), Some("First & bestone$10".into()));

    let attrs = items.attrib().unwrap();
    assert!(attrs.iter().any(|(k, v)| k == "data-id" && v == "1"));

    let scoped = items.css(":scope > .title").unwrap();
    assert_eq!(scoped.len(), 2);
}

#[test]
fn selection_split() {
    let items = parse_fast(HTML).css(".item").unwrap().split();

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
fn compiled_selector_and_node_handle() {
    let doc = parse_fast("<div><p>a</p><p>b</p></div>");
    let selector = Selector::parse("p").unwrap();
    assert_eq!(selector.select(&doc).unwrap().len(), 2);
    assert_eq!(
        "p".parse::<Selector>().unwrap().select(&doc).unwrap().len(),
        2
    );

    let first = doc.css("p").unwrap().first().unwrap();
    assert_eq!(first.text(), "a");
    assert_eq!(first.parent().unwrap().name().as_deref(), Some("div"));
    assert_eq!(first.selection().css("b").unwrap().len(), 0);
}

#[test]
fn simple_selectors_and_combinators() {
    let html = "<div><p>x</p><p><span>y</span></p></div>";

    assert_eq!(count(html, "p"), 2);
    assert_eq!(count(html, "div > p"), 2);
    assert_eq!(count(html, "p .none"), 0);
    assert_eq!(count(html, "div span"), 1);
    assert_eq!(count(html, "p + p"), 1);
    assert_eq!(count(html, "p ~ p"), 1);
}

#[test]
fn attribute_and_class_selectors() {
    let html = r#"
        <div>
            <a id="x" href="/" class="foo bar" data-v="A B"></a>
            <span class="foo"></span>
            <span></span>
        </div>
    "#;

    assert_eq!(count(html, "a#x"), 1);
    assert_eq!(count(html, ".foo"), 2);
    assert_eq!(count(html, ".foo.bar"), 1);
    assert_eq!(count(html, "[href]"), 1);
    assert_eq!(count(html, "[href^='/']"), 1);
    assert_eq!(count(html, "[data-v~='B']"), 1);
    assert_eq!(count(html, "[data-v='a b' i]"), 1);
}

#[test]
fn attribute_not_equals() {
    let doc = parse_fast(HTML);

    // [a!=v] matches elements where the attribute is absent or differs from v.
    let hits = doc.css("[data-id!='1']").unwrap();
    let html = hits.getall();

    assert!(html.iter().any(|html| html.contains("data-id=\"2\"")));
    assert!(html.iter().any(|html| !html.contains("data-id=")));

    // An empty expected value still requires the attribute to exist.
    assert_eq!(doc.css("[data-id!='']").unwrap().len(), 2);
}

#[test]
fn structural_pseudo_classes() {
    let html = "<ul><li>1</li><li>2</li><li>3</li></ul>";

    assert_eq!(count(html, "li:first-child"), 1);
    assert_eq!(count(html, "li:last-child"), 1);
    assert_eq!(count(html, "li:nth-child(2)"), 1);
    assert_eq!(count(html, "li:nth-last-child(1)"), 1);
    assert_eq!(count(html, "li:not(:first-child)"), 2);
}

#[test]
fn type_position_pseudo_classes() {
    let html = "<div><p>a</p><span>x</span><p>b</p><p>c</p></div>";

    assert_eq!(count(html, "p:nth-of-type(2)"), 1);
    assert_eq!(count(html, "p:last-of-type"), 1);
    assert_eq!(count(html, "p:nth-last-of-type(2)"), 1);
    assert_eq!(count(html, "span:nth-child(2)"), 1);
    assert_eq!(count(html, "p:last-child"), 1);
    assert_eq!(count(html, "*:nth-of-type(2)"), 1);
}

#[test]
fn has_relative_selectors() {
    let html = r#"
        <div>
            <a class="x"></a>
        </div>
        <ul>
            <li>1</li>
            <li>2</li>
            <li>3</li>
        </ul>
    "#;

    assert_eq!(count(html, "div:has(> a.x)"), 1);
    assert_eq!(count(html, "li:has(+ li)"), 2);
}

#[test]
fn scope_and_contains() {
    let html = "<div><span class='title'>hello scope</span><p>x</p></div>";

    let doc = parse_spec(html);
    let boxes = doc.css("div").unwrap();

    let title = boxes.css(":scope > .title").unwrap();
    assert_eq!(title.len(), 1);
    assert_eq!(title.text().as_deref(), Some("hello scope"));

    assert_eq!(doc.css("div:contains('hello')").unwrap().len(), 1);
}

#[test]
fn projection_modes() {
    let doc = parse_fast(HTML);

    assert_eq!(doc.css_as::<Count>(".item").unwrap(), 2);

    assert_eq!(
        doc.css_as::<Texts>(".item .title::text").unwrap(),
        vec!["First & best", "Second"]
    );

    assert_eq!(
        doc.css_as::<Html>(".item .title").unwrap()[0],
        "<h2 class=\"title\">First &amp; best</h2>"
    );

    assert_eq!(doc.css(".item").unwrap().len(), 2);
    assert_eq!(doc.css_count(".item").unwrap(), 2);
}

#[test]
fn document_ownership_and_encoding() {
    fn parse_owned(body: Vec<u8>) -> Document<'static> {
        Document::parse_owned(body).expect("parse")
    }

    fn parse_string(html: String) -> Document<'static> {
        Document::parse_string(html).expect("parse")
    }

    // Owned bytes remain valid after the input buffer is transferred.
    let owned = parse_owned(b"<p>hi</p>".to_vec());
    assert_eq!(owned.css("p::text").unwrap().get(), Some("hi".into()));

    // Borrowed input remains valid for the document lifetime.
    let html = String::from("<p>hi</p>");
    let borrowed = Document::parse(html.as_bytes()).expect("parse");
    assert_eq!(borrowed.css("p::text").unwrap().get(), Some("hi".into()));

    // Byte parsing sniffs the declared encoding.
    let sniffed = parse_owned(b"<meta charset='windows-1252'><p>caf\xE9</p>".to_vec());
    assert_eq!(sniffed.css("p::text").unwrap().get(), Some("café".into()));

    // Text parsing treats the input as UTF-8 rather than sniffing its bytes.
    let decoded = parse_string("<meta charset='windows-1252'><p>café</p>".to_string());
    assert_eq!(decoded.css("p::text").unwrap().get(), Some("café".into()));

    // Parsing options also apply to owned input.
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
fn node_queries_match_selection_queries() {
    let doc = parse_spec(HTML);
    let item = doc.css(".item").unwrap().first().unwrap();

    assert_eq!(
        item.css(".title::text").unwrap().get(),
        Some("First & best".into())
    );
    assert_eq!(
        item.css_as::<Texts>(".title::text").unwrap(),
        vec!["First & best"]
    );
    assert_eq!(item.css_count(".link").unwrap(), 1);
    assert_eq!(item.xpath(".//a/@href").unwrap().get(), Some("/one".into()));

    // Element roots do not match themselves; text nodes have no descendants.
    assert_eq!(item.css("div").unwrap().len(), 0);
    let text = item.css(".title::text").unwrap().first().unwrap();
    assert_eq!(text.css("*").unwrap().len(), 0);
    assert_eq!(text.xpath(".//a").unwrap().len(), 0);
}

#[test]
fn dropped_nodes_are_invisible_to_css_and_xpath() {
    let doc = parse_spec(HTML);
    let items = doc.css(".item").unwrap();
    let dropped = items.first().unwrap();
    dropped.drop().unwrap();
    assert!(dropped.is_detached());

    assert_eq!(doc.css(".item").unwrap().len(), 1);
    assert_eq!(doc.css_count(".item").unwrap(), 1);
    assert_eq!(doc.css_count(".item .link::text").unwrap(), 1);
    assert_eq!(dropped.css_count(".link").unwrap(), 1);
    assert_eq!(doc.xpath("//div").unwrap().len(), 1);
    assert_eq!(
        doc.css(".item").unwrap().xpath(".//a/@href").unwrap().get(),
        Some("/two".into())
    );

    // A query scoped inside a dropped subtree still sees that subtree.
    let scope = Selection::from_node(dropped);
    assert_eq!(scope.css(".link").unwrap().len(), 1);
    assert_eq!(
        scope.xpath(".//a/@href").unwrap().get(),
        Some("/one".into())
    );
}
