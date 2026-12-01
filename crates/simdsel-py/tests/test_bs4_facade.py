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
    assert str(soup) == "<div>only</div>"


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
    assert str(soup) == '<div id="x"></div>'
    div.string = "z"
    assert str(soup) == '<div id="x">z</div>'


def test_decompose_is_reusable_after_extract():
    soup = BeautifulSoup("<div><p>a</p></div>")
    p = soup.p
    p.extract()
    assert p.parent is None
    p.decompose()
    assert soup.select("p") == []
