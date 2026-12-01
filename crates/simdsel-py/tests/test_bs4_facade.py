from bs4 import BeautifulSoup as Bs4Soup
from simdsel.bs4 import BeautifulSoup, NavigableString, Tag

H = (
    "<html><body>"
    "<div class='item x' id='a' data-k='v'>"
    "<p class='t'>one <b>bold</b></p><span>s1</span><span>s2</span>"
    "</div>"
    "<div class='item' id='b'><p>two</p></div>"
    "</body></html>"
)


def test_select_and_find_all():
    soup = BeautifulSoup(H)
    reference = Bs4Soup(H, "lxml").select("div.item")
    assert [tag.name for tag in soup.select("div.item")] == [
        tag.name for tag in reference
    ]
    assert [tag.get_text() for tag in soup.select("div.item")] == [
        tag.get_text() for tag in reference
    ]
    assert [tag.get_text() for tag in soup.find_all("div", class_="item")] == [
        "one bolds1s2",
        "two",
    ]
    assert soup.find("div", id="a").attrs["class"] == ["item", "x"]


def test_navigation_and_string():
    soup = BeautifulSoup(H)
    p = soup.div.p
    assert isinstance(p, Tag)
    assert p.parent.name == "div"
    assert p.name == "p"
    assert soup.div.next_sibling.name == "div"
    assert soup.find("div", id="b").p.string == "two"
    assert isinstance(soup.find("div", id="b").p.string, NavigableString)
    assert soup.div.string is None


def test_decompose():
    soup = BeautifulSoup(H)
    soup.find("div", id="a").decompose()
    assert soup.select("div#a") == []
    assert soup.find("div", id="b").get_text() == "two"
    assert "id=\"a\"" not in str(soup)


def test_attr_mutation_and_query():
    soup = BeautifulSoup("<div id=x><p>a</p></div>")
    div = soup.find("div")
    div["data-y"] = "1"
    div["class"] = "a b"
    div["class"].append("c")
    del div["data-y"]
    assert dict(div.attrs) == {"id": "x", "class": ["a", "b", "c"]}
    assert soup.select("[data-y]") == []
    assert [tag.get_text() for tag in soup.select(".a.c")] == ["a"]
    div.name = "section"
    assert soup.select("section.a")[0].get_text() == "a"


def test_text_and_string_mutation():
    soup = BeautifulSoup("<div><p>a</p><span>b</span></div>")
    div = soup.find("div")
    div.p.string = "changed"
    assert div.p.get_text() == "changed"
    div.string = "only"
    assert div.get_text() == "only"
    assert str(div) == "<div>only</div>"


def test_append_insert_extract_replace_clear():
    soup = BeautifulSoup("<div id=x><p>a</p></div>")
    div = soup.find("div")
    span = soup.new_tag("span", class_="s")
    span.string = "new"
    div.append(span)
    assert [tag.get_text() for tag in soup.select("span.s")] == ["new"]

    b = soup.new_tag("b")
    b.string = "B"
    span.insert_before(b)
    assert str(span.previous_sibling) == "<b>B</b>"

    b.replace_with(soup.new_string("R"))
    assert "R" in str(soup)
    assert soup.select("b") == []

    p = div.p
    p.extract()
    assert div.find("p") is None
    div.append(p)
    assert div.p.get_text() == "a"

    div.clear()
    assert str(div) == '<div id="x"></div>'
    div.string = "z"
    assert str(div) == '<div id="x">z</div>'


def test_decompose_is_reusable_after_extract():
    soup = BeautifulSoup("<div><p>a</p></div>")
    p = soup.p
    p.extract()
    assert p.parent is None
    p.decompose()
    assert soup.select("p") == []


def test_string_identity_and_navigation():
    soup = BeautifulSoup("<div id=x><p>a</p><span>s</span></div>")
    assert soup.find("p") is soup.find("p")
    assert soup.p.parent is soup.div
    assert soup.p.parent.parent is soup.body
    assert soup.p.next_sibling is soup.span
    assert soup.span.previous_sibling is soup.p
    assert [tag.name for tag in soup.p.parents] == ["div", "body", "html", "[document]"]
    assert [str(x) for x in soup.div.strings] == ["a", "s"]


def test_find_filters():
    import re

    soup = BeautifulSoup(
        "<div><p class='a'>one</p><p class='b'>two</p><span>three</span></div>"
    )
    assert [x.get_text() for x in soup.find_all(["p", "span"])] == [
        "one",
        "two",
        "three",
    ]
    assert [x.get_text() for x in soup.find_all(re.compile("^s"))] == ["three"]
    assert [x.get_text() for x in soup.find_all(lambda tag: tag.name == "p")] == [
        "one",
        "two",
    ]
    assert [x.get_text() for x in soup.find_all("p", attrs={"class": "b"})] == ["two"]
    assert [x.get_text() for x in soup.find_all("p", string=re.compile("tw"))] == [
        "two"
    ]
    assert soup.p.find_next_sibling("p").get_text() == "two"
    assert soup.span.find_previous_sibling("p").get_text() == "two"
    assert soup.p.find_parent("div") is soup.div
    assert [x.name for x in soup.p.find_all_next("p")] == ["p"]
    assert [x.name for x in soup.span.find_all_previous("p")] == ["p", "p"]


def test_wrap_unwrap_smooth_prettify():
    soup = BeautifulSoup("<div><p>a</p><span>s</span></div>")
    wrapper = soup.new_tag("section")
    soup.p.wrap(wrapper)
    assert soup.section.p.get_text() == "a"
    wrapper.unwrap()
    assert str(soup.div).startswith("<div><p>a</p><span>s</span></div>")

    soup.div.append(" one")
    soup.div.append(" two")
    soup.div.smooth()
    strings = [str(x) for x in soup.div.strings]
    assert " one two" in strings

    pretty = soup.prettify()
    assert "\n   <p>\n    a\n   </p>" in pretty


def test_comment_like_nodes():
    from simdsel.bs4 import (
        CData,
        Comment,
        Doctype,
        ProcessingInstruction,
    )

    soup = BeautifulSoup(
        "<!DOCTYPE html><div><!-- hi --><![CDATA[x]]><?pi?></div>"
    )
    assert isinstance(soup.contents[0], Doctype)
    assert str(soup.contents[0]) == "html"
    assert isinstance(soup.div.contents[0], Comment)
    assert str(soup.div.contents[0]) == " hi "
    assert isinstance(soup.div.contents[1], CData)
    assert str(soup.div.contents[1]) == "x"
    assert isinstance(soup.div.contents[2], ProcessingInstruction)
    assert str(soup.div.contents[2]) == "pi?"
    assert "<![CDATA[x]]>" in str(soup)
    assert "<?pi?>" in str(soup)


def test_string_only_find_and_text_types():
    from simdsel.bs4 import Comment, NavigableString

    soup = BeautifulSoup(
        "<div><p>a</p><!--c--><![CDATA[x]]><script>s</script></div>"
    )
    found = soup.find_all(string="a")
    assert len(found) == 1 and isinstance(found[0], NavigableString)
    assert [str(x) for x in soup.find_all(string=True)] == ["a", "c", "x", "s"]
    assert soup.div.get_text() == "ax"
    assert soup.div.get_text(types=Comment) == "c"
    assert soup.div.get_text(types=(Comment,)) == "c"


def test_attrs_proxy_helpers_and_copy():
    import copy

    soup = BeautifulSoup("<div id=x><p>a</p></div>")
    div = soup.div
    div.attrs.setdefault("data-a", "1")
    assert div["data-a"] == "1"
    assert div.get_attribute_list("id") == ["x"]
    div["class"] = ["a", "b"]
    div["class"].remove("a")
    assert div["class"] == ["b"]

    clone = copy.copy(div)
    assert clone is not div and clone.parent is None
    clone.p.string = "changed"
    assert soup.div.p.get_text() == "a"


def test_parse_only_strainer():
    from simdsel.bs4 import SoupStrainer

    html = "<div><a><b>x</b></a><a>y</a><p>p</p></div>"
    soup = BeautifulSoup(html, parse_only=SoupStrainer("a"))
    assert [tag.name for tag in soup.find_all()] == ["a", "b", "a"]
    assert str(soup) == "<a><b>x</b></a><a>y</a>"

    text = BeautifulSoup(html, parse_only=SoupStrainer(string="x"))
    assert str(text) == "x"
