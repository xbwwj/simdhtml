"""parsel-compatible selector API."""

from __future__ import annotations

import re
from html.entities import html5
from typing import Any, Iterable, Iterator, Mapping, Pattern

from ._simdsel import Node as _Node
from ._simdsel import __version__

__all__ = [
    "CannotDropElementWithoutParent",
    "CannotRemoveElementWithoutRoot",
    "Selector",
    "SelectorList",
    "__version__",
]


class CannotRemoveElementWithoutRoot(Exception):
    pass


class CannotDropElementWithoutParent(CannotRemoveElementWithoutRoot):
    pass


_DEFAULT_NAMESPACES = {
    "re": "http://exslt.org/regular-expressions",
    "set": "http://exslt.org/sets",
}

_ENTITY_RE = re.compile(
    r"&((?P<named>[a-z0-9]+)|#(?P<dec>[0-9]+)|#x(?P<hex>[a-f0-9]+))(?P<semicolon>;?)",
    re.IGNORECASE,
)


def _shorten(text: str, width: int, suffix: str = "...") -> str:
    if len(text) <= width:
        return text
    if width > len(suffix):
        return text[: width - len(suffix)] + suffix
    if width >= 0:
        return suffix[len(suffix) - width :]
    raise ValueError("width must be equal or greater than 0")


def _iflatten(values: Iterable[Any]) -> Iterator[Any]:
    for value in values:
        if hasattr(value, "__iter__") and not isinstance(value, (str, bytes)):
            yield from _iflatten(value)
        else:
            yield value


def _replace_entities(text: str) -> str:
    """w3lib's ``replace_entities(..., keep=["lt", "amp"])``."""
    if "&" not in text:
        return text

    def convert(match: re.Match[str]) -> str:
        groups = match.groupdict()
        number = None
        if groups.get("dec"):
            number = int(groups["dec"], 10)
        elif groups.get("hex"):
            number = int(groups["hex"], 16)
        else:
            name = groups["named"]
            if name.lower() in ("lt", "amp"):
                return match.group(0)
            replacement = html5.get(name + groups["semicolon"])
            if replacement is not None:
                return replacement
        if number is not None:
            if number == 0 or 0xD800 <= number <= 0xDFFF:
                return "\ufffd"
            try:
                if 0x80 <= number <= 0x9F:
                    return bytes((number,)).decode("cp1252")
                return chr(number)
            except (ValueError, OverflowError):
                pass
        return "" if groups.get("semicolon") else match.group(0)

    return _ENTITY_RE.sub(convert, text)


def _extract_regex(
    regex: str | Pattern[str],
    text: str,
    replace_entities: bool = True,
) -> list[str]:
    if isinstance(regex, str):
        regex = re.compile(regex, re.UNICODE)
    if "extract" in regex.groupindex:
        found = regex.search(text)
        if found is None:
            strings: list[Any] = []
        else:
            value = found.group("extract")
            strings = [] if value is None else [value]
    else:
        strings = list(_iflatten(regex.findall(text)))
    if not replace_entities:
        return strings
    return [_replace_entities(value) for value in strings]


class SelectorList(list):
    """A list of selectors.

    This is parsel's ``SelectorList``: a real ``list`` subclass. Queries apply
    to every item and flatten the results into a new list of the same class.
    Slicing returns the same class; ``+`` returns a plain ``list``.
    """

    def __getitem__(self, pos: Any) -> Any:
        value = super().__getitem__(pos)
        if isinstance(pos, slice):
            return self.__class__(value)
        return value

    def __getstate__(self) -> None:
        raise TypeError("can't pickle SelectorList objects")

    def css(self, query: str) -> SelectorList:
        """Applies ``query`` to every item and flattens the results."""
        return self.__class__(_iflatten([item.css(query) for item in self]))

    def xpath(
        self,
        query: str,
        namespaces: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> SelectorList:
        """Applies ``query`` to every item and flattens the results."""
        return self.__class__(
            _iflatten(
                [item.xpath(query, namespaces=namespaces, **kwargs) for item in self]
            )
        )

    def re(
        self,
        regex: str | Pattern[str],
        replace_entities: bool = True,
    ) -> list[str]:
        """Applies ``regex`` to every item and returns the matches."""
        return list(
            _iflatten(
                [item.re(regex, replace_entities=replace_entities) for item in self]
            )
        )

    def re_first(
        self,
        regex: str | Pattern[str],
        default: str | None = None,
        replace_entities: bool = True,
    ) -> str | None:
        """The first regex match across items, or ``default``."""
        for value in _iflatten(
            item.re(regex, replace_entities=replace_entities) for item in self
        ):
            return value
        return default

    def getall(self) -> list[str]:
        """The serialized values of all items."""
        return [item.get() for item in self]

    extract = getall

    def get(self, default: str | None = None) -> str | None:
        """The first item's value, or ``default`` when the list is empty."""
        return self[0].get() if self else default

    extract_first = get

    @property
    def text(self) -> list[str]:
        """The text content of every item."""
        return [item.text for item in self]

    @property
    def attrib(self) -> dict[str, str]:
        """The attributes of the first item."""
        return self[0].attrib if self else {}

    def drop(self) -> None:
        """Removes every matched element and its subtree from the document."""
        for item in self:
            item.drop()


class Selector:
    """A parsel-shaped selector over one HTML document or one result.

    Create a document selector with ``Selector(text=...)`` or
    ``Selector(body=...)``, then chain :meth:`css` and :meth:`xpath`::

        >>> from simdsel.parsel import Selector
        >>> sel = Selector(text="<p>hi</p>")
        >>> sel.css("p::text").get()
        'hi'

    Args:
        text (str): Already decoded HTML.
        type (str): ``"html"`` (default) or ``"text"``.
        body (bytes): HTML bytes; the charset is sniffed unless ``encoding``
            is given.
        encoding (str): Charset label for ``body=`` or ``text=``.
        namespaces (dict): XPath prefix map (stored, not resolved).
        root: Not supported; an lxml node cannot be shared.
        base_url (str): Stored as metadata and inherited by derived selectors.
        _expr (str): The query that produced this selector, for ``repr``.
        huge_tree (bool): Accepted for parsel compatibility; ignored.
        mode (str): ``"none"`` (default, fast flat parse) or ``"spec"``
            (HTML-spec tree construction).

    Raises:
        ValueError: If no input is given, or ``type`` / ``mode`` / ``encoding``
            is invalid.
        NotImplementedError: For ``type="xml"`` / ``"json"`` or ``root=``.
    """

    __slots__ = ("_node", "_expr", "_namespaces", "base_url", "type", "__weakref__")

    selectorlist_cls = SelectorList
    _default_namespaces = _DEFAULT_NAMESPACES

    def __init__(
        self,
        text: str | None = None,
        type: str | None = None,
        body: Any = None,
        encoding: str | None = None,
        namespaces: Mapping[str, str] | None = None,
        root: Any = None,
        base_url: str | None = None,
        _expr: str | None = None,
        huge_tree: bool | None = None,
        mode: str | None = None,
    ) -> None:
        if root is not None:
            raise NotImplementedError(
                "simdsel is not lxml: root= (an lxml node) is not supported"
            )
        if type not in (None, "html", "text", "xml", "json"):
            raise ValueError(f"Invalid type: {type}")
        if type in ("xml", "json"):
            raise NotImplementedError(
                f"simdsel only parses HTML: type={type!r} is not supported"
            )

        merged = dict(self._default_namespaces)
        if namespaces is not None:
            merged.update(namespaces)
        self._namespaces = tuple(merged.items())
        self._expr = _expr
        self.base_url = base_url

        if type == "text":
            if text is None or text == "":
                raise ValueError("Selector needs text, body, or root arguments")
            if not isinstance(text, str):
                raise TypeError(
                    f"text argument should be of type str, got {text.__class__}"
                )
            self._node = _Node.scalar(text)
            self.type = "text"
            return

        if text is not None:
            if not isinstance(text, str):
                raise TypeError(
                    f"text argument should be of type str, got {text.__class__}"
                )
            self._node = _Node.parse_text(text, mode=mode, encoding=encoding)
            self.type = "html"
            return

        if body is not None:
            if not isinstance(body, (bytes, bytearray, memoryview)):
                raise TypeError(
                    "body argument should be of type bytes or bytearray, "
                    f"got {body.__class__}"
                )
            data = bytes(body)
            if not data:
                raise ValueError("Selector needs text, body, or root arguments")
            self._node = _Node.parse(data, mode=mode, encoding=encoding)
            self.type = "html"
            return

        raise ValueError("Selector needs text, body, or root arguments")

    @classmethod
    def _from_node(cls, node: _Node, expr: str | None, template: Selector) -> Selector:
        selector = cls.__new__(cls)
        selector._node = node
        selector._expr = expr
        selector._namespaces = template._namespaces
        selector.base_url = template.base_url
        selector.type = template.type
        return selector

    @classmethod
    def _from_parsed(cls, node: _Node) -> Selector:
        selector = cls.__new__(cls)
        selector._node = node
        selector._expr = None
        selector._namespaces = tuple(cls._default_namespaces.items())
        selector.base_url = None
        selector.type = "html"
        return selector

    @classmethod
    def parse_many(cls, bodies: Iterable[bytes]) -> list[Selector]:
        """Parses a list of byte buffers into document selectors."""
        return [
            cls._from_parsed(_Node.parse(bytes(body), None, None)) for body in bodies
        ]

    @property
    def namespaces(self) -> dict[str, str]:
        """Namespace prefixes reported to ``xpath()`` (parsel's EXSLT defaults).

        Prefixes are stored but not resolved: match by local name instead.
        """
        return dict(self._namespaces)

    def register_namespace(self, prefix: str, uri: str) -> None:
        """Adds a namespace prefix for this selector (stored, not resolved)."""
        merged = dict(self._namespaces)
        merged[prefix] = uri
        self._namespaces = tuple(merged.items())

    @property
    def root(self) -> None:
        """Not supported: simdsel has no lxml node."""
        raise NotImplementedError(
            "simdsel is not lxml: there is no .root node"
        )

    def css(self, query: str) -> SelectorList:
        """Compiles and evaluates a CSS selector inside the current items.

        The current item itself is not matched; use ``:scope`` to include it.
        ``::text`` and ``::attr(name)`` select text and attribute values.

        Args:
            query (str): A CSS selector.

        Returns:
            SelectorList: One selector per match, in document order.

        Raises:
            ValueError: If ``query`` does not parse.
        """
        return self.selectorlist_cls(
            self._from_node(node, query, self) for node in self._node.css(query)
        )

    def xpath(
        self,
        query: str,
        namespaces: Mapping[str, str] | None = None,
        **kwargs: Any,
    ) -> SelectorList:
        """Evaluates an XPath 1.0 expression.

        Node-sets become element or text selectors; scalars become string
        selectors. Namespace prefixes are accepted but not resolved, and
        variables are not supported.

        Args:
            query (str): An XPath 1.0 expression.
            namespaces (dict): Accepted for parsel compatibility.
            **kwargs: XPath variables; passing any raises.

        Returns:
            SelectorList: One selector per node or scalar.

        Raises:
            ValueError: If ``query`` does not parse or evaluate.
            NotImplementedError: If variables are passed.
        """
        if kwargs:
            raise NotImplementedError(
                "XPath variables ($name) are not supported"
            )
        return self.selectorlist_cls(
            self._from_node(node, query, self) for node in self._node.xpath(query)
        )

    def get(self) -> str:
        """The serialized value of this selector.

        For an element this is the original source slice, not a
        re-serialization.
        """
        return self._node.html

    def getall(self) -> list[str]:
        """The serialized value in a one-element list."""
        return [self._node.html]

    extract = get
    extract_first = get

    @property
    def text(self) -> str:
        """The text content of this selector."""
        return self._node.text

    @property
    def attrib(self) -> dict[str, str]:
        """The attributes of this element.

        Raises:
            AttributeError: If this selector is a string.
        """
        kind = self._node.kind
        if kind == "document":
            child = self._node.first_child
            return dict(child.attrs) if child is not None else {}
        if kind != "element":
            raise AttributeError("'str' object has no attribute 'attrib'")
        return dict(self._node.attrs)

    def re(
        self,
        regex: str | Pattern[str],
        replace_entities: bool = True,
    ) -> list[str]:
        """Applies a Python ``re`` pattern to :meth:`get`."""
        return _extract_regex(regex, self.get(), replace_entities)

    def re_first(
        self,
        regex: str | Pattern[str],
        default: str | None = None,
        replace_entities: bool = True,
    ) -> str | None:
        """Returns the first match of :meth:`re`, or ``default``."""
        matches = self.re(regex, replace_entities=replace_entities)
        return matches[0] if matches else default

    def drop(self) -> None:
        """Removes this element and its subtree from the document.

        Raises:
            CannotRemoveElementWithoutRoot: If this is a string /
                pseudo-element.
            CannotDropElementWithoutParent: If this is the root element or has
                already been dropped.
        """
        status = self._node.drop()
        if status == "pseudo":
            raise CannotRemoveElementWithoutRoot(
                "The node you're trying to drop has no root, "
                "are you trying to drop a pseudo-element?"
            )
        if status == "root":
            raise CannotDropElementWithoutParent(
                "The node you're trying to drop has no parent, "
                "are you trying to drop a root element?"
            )

    def __getstate__(self) -> None:
        raise TypeError("can't pickle Selector objects")

    def __bool__(self) -> bool:
        return bool(self.get())

    def __str__(self) -> str:
        return self.get()

    def __repr__(self) -> str:
        data = repr(_shorten(self.get(), 40))
        return f"<{type(self).__name__} query={self._expr!r} data={data}>"
