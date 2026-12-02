import pytest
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


def test_mutation_is_read_only():
    soup = BeautifulSoup(H)
    tag = soup.find("div", id="a")
    with pytest.raises(NotImplementedError):
        tag["data-x"] = "1"
    with pytest.raises(NotImplementedError):
        tag.attrs["data-x"] = "1"
