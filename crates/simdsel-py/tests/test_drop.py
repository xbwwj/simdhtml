import parsel
import pytest

from simdsel.parsel import (
    CannotDropElementWithoutParent,
    CannotRemoveElementWithoutRoot,
    Selector,
)

H = "<html><body><ul><li>1</li><li>2</li><li>3</li></ul><p>a<b>b</b>c</p></body></html>"


def both(html=H):
    return Selector(text=html), parsel.Selector(text=html)


@pytest.mark.parametrize("which", [0, 1, 2])
def test_drop_single(which):
    a, b = both()
    a.css("li")[which].drop()
    b.css("li")[which].drop()
    assert a.css("li::text").getall() == b.css("li::text").getall()
    assert a.get() == b.get()


def test_drop_list():
    a, b = both()
    a.css("li").drop()
    b.css("li").drop()
    assert a.css("li").getall() == b.css("li").getall() == []
    assert a.get() == b.get()


def test_drop_keeps_tail_text():
    html = "<html><body>Text before.<span>Text in.</span> Text after.</body></html>"
    a, b = both(html)
    a.css("span").drop()
    b.css("span").drop()
    assert a.get() == b.get()


def test_drop_structural_pseudos():
    for query in (
        "li:nth-child(2)::text",
        "li:first-child::text",
        "li:last-child::text",
        "div:empty",
        "div:has(span)",
        "div + div::text",
        "div ~ div::text",
    ):
        a, b = both("<html><body><div id=a><span>x</span></div><div id=b>B</div><div id=c>C</div></body></html>")
        a.css("#a span").drop()
        b.css("#a span").drop()
        a_result = a.css(query)
        b_result = b.css(query)
        assert len(a_result) == len(b_result), query
        if query.endswith("::text"):
            assert a_result.getall() == b_result.getall(), query


def test_drop_root_and_pseudo_errors():
    a, b = both()
    for selector, pseudo_error, root_error in (
        (a, CannotRemoveElementWithoutRoot, CannotDropElementWithoutParent),
        (
            b,
            parsel.selector.CannotRemoveElementWithoutRoot,
            parsel.selector.CannotDropElementWithoutParent,
        ),
    ):
        with pytest.raises(pseudo_error):
            selector.css("li::text")[0].drop()
        with pytest.raises(root_error):
            selector.drop()
        with pytest.raises(root_error):
            selector.css("html").drop()
    assert a.get() == b.get()


def test_drop_body():
    a, b = both()
    a.css("body").drop()
    b.css("body").drop()
    assert a.get() == b.get()


def test_dropped_selector_still_queries_its_subtree():
    a, b = both("<html><body><div id=a><span>x</span><b>y</b></div><div id=b>B</div></body></html>")
    da, db = a.css("#a"), b.css("#a")
    da.drop()
    db.drop()
    assert da.css("span::text").getall() == db.css("span::text").getall() == ["x"]
    assert a.css("#a").getall() == b.css("#a").getall() == []


def test_drop_child_of_dropped_parent():
    a, b = both("<html><body><div id=a><span>x</span><b>y</b></div></body></html>")
    a.css("#a").drop()
    a.css("#a span").drop()
    b.css("#a").drop()
    b.css("#a span").drop()
    assert a.get() == b.get()
