"""A small, read-only BeautifulSoup-shaped facade.

Parsing, navigation, ``select`` / ``find_all`` and source-level serialization
are backed by the Rust selector.  Attribute and tree mutation are not
implemented; ``decompose`` / ``extract`` only drop the node from the document,
matching the deletion-only subset implemented by the parsel backend.

This is a compatibility subset, not a drop-in replacement for BeautifulSoup:
soupsieve extensions, bs4's formatter and full tree mutation are out of scope.
"""

from __future__ import annotations

from .._simdsel import Node

# bs4 turns these attributes into whitespace-split lists.
MULTI_VALUED = {
    "class",
    "rel",
    "rev",
    "accept-charset",
    "headers",
    "accesskey",
    "dropzone",
}


def _attr_value(key: str, value: str):
    if key in MULTI_VALUED:
        return value.split()
    return value


def _classes(value) -> list[str]:
    if isinstance(value, (list, tuple, set)):
        return [str(item) for item in value]
    return str(value).split()


def _escape(value: str) -> str:
    return value.replace("\\", "\\\\").replace('"', '\\"')


def _css(name=None, attrs=None, class_=None, id=None) -> str | None:
    """Compiles the unambiguous part of bs4's filter language to CSS.

    Returns ``None`` when the filter needs the Python traversal fallback
    (callables, regexes, lists, ...).
    """
    parts: list[str] = []
    if isinstance(name, str):
        if name not in ("", "*"):
            parts.append(name)
    elif name is not None and name is not True:
        return None

    if id is not None:
        parts.append("#" + _escape(str(id)))

    if class_ is not None:
        classes = class_ if isinstance(class_, (list, tuple, set)) else [class_]
        for value in classes:
            if not isinstance(value, str):
                return None
            parts.append("." + _escape(value))

    if attrs:
        for key, value in attrs.items():
            if not isinstance(key, str):
                return None
            if value is True:
                parts.append("[" + _escape(key) + "]")
            elif value is None:
                continue
            elif isinstance(value, str):
                parts.append(
                    '[' + _escape(key) + '="' + _escape(value) + '"]'
                )
            else:
                return None

    return "".join(parts) or "*"


class TagAttrs(dict):
    """A read-only attribute mapping.

    ``dict`` is used so existing bs4 code can call ``get``, ``items`` and
    ``in`` unchanged.  Mutation raises instead of being silently lost.
    """

    def _read_only(self, *args, **kwargs):
        raise NotImplementedError("simdsel.bs4 is read-only")

    __setitem__ = _read_only
    __delitem__ = _read_only
    clear = _read_only
    pop = _read_only
    popitem = _read_only
    setdefault = _read_only
    update = _read_only


class NavigableString(str):
    """A text node; subclasses ``str`` exactly like bs4."""

    def __new__(cls, node: Node):
        obj = str.__new__(cls, node.text)
        obj._node = node
        return obj

    @property
    def parent(self):
        node = self._node.parent
        return None if node is None else _wrap(node)

    @property
    def next_sibling(self):
        node = self._node.next_sibling
        return None if node is None else _wrap(node)

    @property
    def string(self):
        return self

    def __repr__(self) -> str:
        return f"NavigableString({str(self)!r})"


class Comment(NavigableString):
    def __repr__(self) -> str:
        return f"Comment({str(self)!r})"


def _wrap(node: Node):
    if node.kind == "text":
        return NavigableString(node)
    if node.kind == "comment":
        return Comment(node)
    return Tag(node)


class Tag:
    """A read-only BeautifulSoup Tag backed by a Rust node handle."""

    def __init__(self, node: Node):
        self._node = node

    @property
    def name(self) -> str | None:
        return self._node.name

    @property
    def attrs(self) -> TagAttrs:
        return TagAttrs(
            (key, _attr_value(key, value)) for key, value in self._node.attrs
        )

    @property
    def text(self) -> str:
        return self._node.text

    @property
    def string(self):
        children = self.children
        if len(children) != 1:
            return None
        child = children[0]
        if isinstance(child, NavigableString):
            return child
        if isinstance(child, Tag):
            return child.string
        return None

    def __getattr__(self, name: str):
        # bs4's `soup.div.p` shortcut: the first descendant tag named `name`.
        if name.startswith("_"):
            raise AttributeError(name)
        node = self._node.css_one(name)
        if node is None:
            raise AttributeError(
                f"{type(self).__name__!r} object has no attribute {name!r}"
            )
        return _wrap(node)

    @property
    def children(self):
        return [_wrap(node) for node in self._node.children()]

    @property
    def contents(self):
        return self.children

    @property
    def parent(self):
        node = self._node.parent
        return None if node is None else _wrap(node)

    @property
    def next_sibling(self):
        node = self._node.next_sibling
        return None if node is None else _wrap(node)

    def get_text(self, separator: str = "", strip: bool = False) -> str:
        if not separator and not strip:
            return self._node.text
        pieces: list[str] = []

        def walk(node: Node):
            for child in node.children():
                if child.kind == "text":
                    value = child.text
                    pieces.append(value.strip() if strip else value)
                elif child.kind == "element":
                    walk(child)

        walk(self._node)
        return separator.join(pieces)

    def select(self, query: str) -> list[Tag]:
        return [_wrap(node) for node in self._node.css(query)]

    def select_one(self, query: str) -> Tag | None:
        node = self._node.css_one(query)
        return None if node is None else _wrap(node)

    def find_all(
        self,
        name=None,
        attrs=None,
        class_=None,
        id=None,
        recursive: bool = True,
        limit: int | None = None,
        **kwargs,
    ) -> list[Tag]:
        if kwargs:
            # bs4 accepts arbitrary attribute keyword arguments.
            merged = dict(attrs or {})
            merged.update(kwargs)
            attrs = merged
        if limit is not None and limit < 0:
            limit = None
        query = _css(name, attrs, class_, id)
        if query is None:
            return self._fallback_find_all(
                name, attrs, class_, id, recursive, limit
            )
        if not recursive:
            return self._filter_children(name, attrs, class_, id, limit)
        nodes = self._node.css(query)
        if limit is not None:
            nodes = nodes[:limit]
        return [_wrap(node) for node in nodes]

    def find(self, *args, **kwargs):
        found = self.find_all(*args, **kwargs)
        return found[0] if found else None

    def __call__(self, *args, **kwargs):
        return self.find(*args, **kwargs)

    def _filter_children(self, name, attrs, class_, id, limit):
        out: list[Tag] = []
        for child in self._node.children():
            if child.kind != "element":
                continue
            tag = Tag(child)
            if tag._matches(name, attrs, class_, id):
                out.append(tag)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def _fallback_find_all(self, name, attrs, class_, id, recursive, limit):
        out: list[Tag] = []
        stack = list(self._node.children())
        while stack:
            node = stack.pop(0)
            if node.kind == "element":
                tag = Tag(node)
                if tag._matches(name, attrs, class_, id):
                    out.append(tag)
                    if limit is not None and len(out) >= limit:
                        break
            if recursive:
                stack[0:0] = list(node.children())
        return out

    def _matches(self, name, attrs, class_, id) -> bool:
        if name is not None and name is not True:
            if isinstance(name, str):
                if self.name != name:
                    return False
            elif isinstance(name, (list, tuple, set, frozenset)):
                if self.name not in name:
                    return False
            elif hasattr(name, "search"):
                if not name.search(self.name or ""):
                    return False
            elif callable(name):
                if not name(self):
                    return False
            else:
                return False
        current = self.attrs
        if id is not None and current.get("id") != id:
            return False
        if class_ is not None:
            wanted = _classes(class_)
            have = _classes(current.get("class", []))
            if not all(value in have for value in wanted):
                return False
        if attrs:
            for key, value in attrs.items():
                if not isinstance(key, str):
                    return False
                present = key in current
                if value is True:
                    if not present:
                        return False
                elif value is None:
                    if present:
                        return False
                elif not present or current[key] != value:
                    return False
        return True

    def __len__(self) -> int:
        return len(self._node.children())

    def __iter__(self):
        return iter(self.contents)

    def __contains__(self, value) -> bool:
        return value in self.contents

    def __bool__(self) -> bool:
        return True

    def decompose(self) -> None:
        if self._node.drop() is not None:
            raise ValueError("cannot decompose a node without a parent")

    def extract(self):
        if self._node.drop() is not None:
            raise ValueError("cannot extract a root node")
        return self

    def get(self, key: str, default=None):
        return self.attrs.get(key, default)

    def has_attr(self, key: str) -> bool:
        return key in self.attrs

    def __getitem__(self, key: str):
        return self.attrs[key]

    def __setitem__(self, key: str, value) -> None:
        raise NotImplementedError("simdsel.bs4 is read-only")

    def __delitem__(self, key: str) -> None:
        raise NotImplementedError("simdsel.bs4 is read-only")

    def __str__(self) -> str:
        return self._node.html

    def __repr__(self) -> str:
        return f"<{self.name} {dict(self.attrs)!r}>" if self.attrs else f"<{self.name}>"

    def __eq__(self, other) -> bool:
        if not isinstance(other, Tag):
            return NotImplemented
        return (
            self.name == other.name
            and dict(self.attrs) == dict(other.attrs)
            and self._node.html == other._node.html
        )


class BeautifulSoup(Tag):
    """The document root; the API mirrors the common bs4 surface."""

    def __init__(self, markup="", features="lxml", mode="spec", **kwargs):
        if isinstance(markup, bytes):
            markup = markup.decode("utf-8", "replace")
        node = Node.parse_text(str(markup), mode=mode)
        super().__init__(node)
        self.builder = features

    @property
    def name(self):
        return "[document]"

    @property
    def attrs(self):
        return TagAttrs()

    @property
    def parent(self):
        return None

    def __repr__(self) -> str:
        return f"<BeautifulSoup {self._node.html[:40]!r}>"


__all__ = ["BeautifulSoup", "Comment", "NavigableString", "Tag", "TagAttrs"]
