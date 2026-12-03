import parsel
import pytest
from simdsel.parsel import Selector

HTML = (
    "<html lang='en'><head><title>T</title></head><body>"
    "<div id='a' class='x y'><p>one</p><p class='y'>two</p><a href='/l1'>l1</a></div>"
    "<div id='b'><span>s1</span><span>s2</span><p>three</p><a href='http://e/x'>l2</a></div>"
    "<table><tr><td>1</td><td>2</td></tr></table>"
    "<h1>heading</h1><h2>sub</h2><p class='content'><span>c</span></p>"
    "</body></html>"
)

EXPRESSIONS = [
    "//p",
    "//p[2]",
    "//div/p[1]",
    "//p/text()",
    "//a/@href",
    "//div[@id='b']/span",
    "//div[contains(@class,'y')]",
    "//p[last()]",
    "//*[@id]",
    "//div//a",
    "/html/body/div[1]",
    "//span[position()>1]",
    "//div | //span",
    "//p[.='two']",
    "//div/following-sibling::div",
    "//span[2]/preceding-sibling::span",
    "count(//p)",
    "//td[2]",
    "//p[@class]",
    "//div[@id='a']/p/text()",
    "//*[@class]/@class",
    "//table//tr[1]//text()",
    "//div[not(@id='a')]",
    "//span[position()=last()]",
    "//a[starts-with(@href,'http')]",
    "//h1",
    "//h2/following-sibling::p[1]",
    "//*[@class='content']//p",
    "string(.)",
    "count(//p)",
    "boolean(//p)",
    "substring-after(//a/@href, '=')",
    "string-length(//p[1])",
    "translate(//p[1], 'on', 'ON')",
    "sum(//td)",
    "round(-2.5)",
    "id('a')",
    "namespace-uri(//p[1])",
]


def canon(values):
    out = []
    for value in values:
        if isinstance(value, str) and value.startswith("<"):
            out.append(parsel.Selector(text=value).get())
        else:
            out.append(value)
    return out


def call(selector, query):
    try:
        return ("ok", canon(selector.xpath(query).getall()))
    except Exception as error:
        return ("err", f"{type(error).__name__}: {str(error).splitlines()[0]}")


@pytest.mark.parametrize("query", EXPRESSIONS)
def test_parsel_xpath(query):
    ours = call(Selector(text=HTML), query)
    theirs = call(parsel.Selector(text=HTML), query)
    assert ours == theirs, query


@pytest.mark.parametrize(
    "html,expr,texts",
    [
        ('<b class="x">1<p class="y">2</b>3', "//b", ["1", "2"]),
        ("<b><i>x</b>y", "//i", ["x", "y"]),
    ],
)
def test_xpath_reused_tag_tokens(html, expr, texts):
    sel = Selector(text=html, mode="spec")
    assert [node.text for node in sel.xpath(expr)] == texts
    assert sel.xpath(f"count({expr})").get() == f"{float(len(texts))}"


# --- broad differential matrix against parsel (lxml) ------------------------
#
# The engine is being reworked into a mask-based evaluator, so the oracle has to
# cover the shapes whose semantics are easy to break: per-context `position()`,
# reverse axes, predicates holding other paths, and node-set comparisons.

MATRIX_DOCS = [
    HTML,
    # Deeply nested, so descendant contexts overlap (the case that used to
    # materialise the same nodes once per ancestor).
    "<html><body>" + "".join("<div class='d'>" for _ in range(20))
    + "".join(f"<p>{i}</p><span>s{i}</span>" for i in range(3))
    + "</div>" * 20 + "</body></html>",
    # Sibling-heavy list.
    "<html><body><ul id='u'>"
    + "".join(f"<li id='i{i}' class='c{i % 3}'><a href='/{i}'>{i}</a></li>" for i in range(8))
    + "</ul></body></html>",
    # Nested tables.
    "<html><body><table id='t1'><tr><td>1</td><td><table><tr><td>2</td></tr>"
    "<tr><td>3</td></tr></table></td></tr></table></body></html>",
    # Attribute shapes: empty, boolean, quoted, duplicated names in children.
    "<html><body><div id='d' data-k='v' hidden class='a  b'><input type='text' value='x'>"
    "<span data-k='w'></span><em></em></div></body></html>",
    # Comments split text runs, and are nodes of their own; the doctype is not.
    "<!DOCTYPE html><html><body><p>a<!--c-->b</p><div><!--x--></div>"
    "<p><?pi?>d</p></body></html>",
    # Comments outside the root element are children of the document node.
    "<!--before--><html><body><p>x</p></body></html><!--after-->",
]

MATRIX_EXPRS = [
    # axes
    "//p", "//div/p", "//div//p", "//div/*", "//div/*[1]", "//div/*[last()]",
    "//self::div", "//p/self::p", "//div/p/parent::div", "//td/parent::tr",
    "//td/ancestor::table", "//td/ancestor::*", "//td/ancestor::*[1]",
    "//td/ancestor::*[last()]", "//div/descendant::p", "//div/descendant-or-self::*",
    "//li/following-sibling::li", "//li/following-sibling::li[1]",
    "//li[3]/preceding-sibling::li", "//li[3]/preceding-sibling::*[1]",
    "//a/@href", "//div/@*", "//div/attribute::id", "//@id", "//@*",
    # positional predicates, per context and chained
    "//p[1]", "//p[2]", "//div/p[1]", "//div/p[2]", "//div//p[1]",
    "//*[1]", "//*[last()]", "//li[1]", "//li[last()]", "//li[position()=2]",
    "//li[position()>2]", "//li[position() mod 2 = 1]", "//li[last()-1]",
    "//li[2][1]", "//li[1][2]", "//tr/td[2]", "//table//tr[1]",
    "//div[p][1]", "//div[p][last()]",
    # predicates holding paths (existential)
    "//div[p]", "//div[span]", "//div[.//a]", "//div[not(p)]", "//div[not(.//span)]",
    "//div[p][span]", "//div[p[@class='y']]/p", "//div[count(p)>1]/p",
    "//div[count(*)=3]/*", "//ul[li/@id='i3']/li[4]",
    # attribute predicates
    "//div[@id]", "//div[@id='b']", "//*[@class='x y']", "//div[contains(@class,'y')]",
    "//div[@id!='a']", "//div[@id!='b']", "//*[@data-k!='v']", "//*[@data-k='v']",
    "//li[@id='i3']", "//li[@id!='i3']", "//div[@id='a' or @id='b']",
    "//p[@class='y']", "//p[@class!='y']", "//*[@hidden]", "//em[not(@id)]",
    "//div[not(@id)]", "//div[@id and @class]", "//div[@id or @data-k]",
    "//div[@id and not(@class)]", "//a[contains(@href,'/l')]", "//a[starts-with(@href,'http')]",
    "//div[contains(@class,'c')]", "//*[starts-with(@data-k,'')]", "//div[@class[not(@x)]]",
    "//div[starts-with(@id,'a')]", "//*[starts-with(@id,'i')]", "//div[@data-k='v']",
    "//*[@hidden]", "//input[@type='text']/@value", "//span[@data-k]/@data-k",
    # text and value predicates
    "//p[text()]", "//p/text()", "//p[.='two']", "//p[contains(.,'tw')]",
    # comments are nodes; text runs stop at them
    "//comment()", "//p/comment()", "//comment()[1]", "count(//comment())",
    "//node()", "//p/node()", "count(//node())", "/node()", "/comment()",
    "string(//comment())", "string(//p)", "//p/text()[2]",
    "//comment()/following-sibling::node()", "//comment()/parent::*",
    "//p[normalize-space(.)='two']", "//td[.>1]", "//td[.='2']",
    # unions and filtered primaries
    "//div | //span", "//div/p | //div/span", "(//div)[1]", "(//div)[last()]",
    "(//li)[2]/a", "(//p | //span)[3]",
    # node-set comparisons (existential)
    "//p = 'two'", "//div/@id = 'a'", "//p[1] = //p[2]", "//li/@id = //li[4]/@id",
    "//p != 'one'", "boolean(//p = 'three')",
    # scalar functions over node-sets
    "count(//p)", "count(//div//p)", "string(//p)", "string(//p[2])",
    "number(//td)", "sum(//td)", "boolean(//p)", "not(//p)",
    "name(//div)", "local-name(//div)", "string-length(//p[1])",
    "normalize-space(//p[1])", "concat(//p[1], '-', //p[2])",
    "substring(//p[1], 2)", "substring(//p[1], 2, 2)",
    "substring-before(//a/@href, '/')", "substring-after(//a/@href, '//')",
    "translate(//p[1], 'one', 'ONE')", "floor(2.7)", "ceiling(2.1)", "round(-2.5)",
    "count(//p) + 1", "count(//p) div 2", "count(//p) mod 2",
    # relative paths from a scoped node
    "./p", ".//p", "../div", "./p[1]", ".//li[2]/a/@href",
]


def _matrix():
    for doc in MATRIX_DOCS:
        for expr in MATRIX_EXPRS:
            yield doc, expr


@pytest.mark.parametrize("html,expr", list(_matrix()))
def test_xpath_matches_parsel(html, expr):
    ours = call(Selector(text=html), expr)
    theirs = call(parsel.Selector(text=html), expr)
    assert ours == theirs, f"{expr}\n  ours:   {ours}\n  parsel: {theirs}"
