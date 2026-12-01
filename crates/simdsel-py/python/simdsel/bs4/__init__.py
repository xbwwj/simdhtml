"""A small, BeautifulSoup-shaped mutable facade.

This is the first vertical slice of the bs4 compatibility layer: parsing,
navigation, ``select`` / ``find_all`` and ``decompose`` / ``extract`` are
backed by the Rust tape.  Attribute and structural mutation are not implemented
yet; those need the logical-tree/snapshot backend described in the design notes.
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


def _escape_attr(value: str) -> str:
    return value.replace("\\", "\\\\").replace('"', '\\"')


def _css(
    name=None,
    attrs=None,
    class_=None,
    id=None,
) -> str | None:
    """Compiles the simple, unambiguous part of bs4's filter language to CSS.

    Returns ``None`` when the filter needs the Python traversal fallback
    (callables, regexes, ``True`` for attributes, ...).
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
            if value is True:
                parts.append("[" + _escape_attr(key) + "]")
            elif value is None:
                continue
            elif isinstance(value, str):
                parts.append(
                    '[' + _escape_attr(key) + '="' + _escape_attr(value) + '"]'
                )
            else:
                return None

    return "".join(parts) or "*"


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


def _wrap(node: Node):
    if node.kind == "text":
        return NavigableString(node)
    return Tag(node)


class Tag:
    """A mutable-ish BeautifulSoup Tag backed by a Rust node handle."""

    def __init__(self, node: Node):
        self._node = node

    @property
    def name(self) -> str | None:
        return self._node.name

    @property
    def attrs(self) -> dict[str, str | list[str]]:
        return {key: _attr_value(key, value) for key, value in self._node.attrs}

    @property
    def text(self) -> str:
        return self._node.text

    @property
    def string(self):
        children = self._node.children()
        if len(children) == 1 and children[0].kind == "text":
            return NavigableString(children[0])
        return None

    def __getattr__(self, name: str):
        # bs4's `soup.div.p` shortcut: the first descendant tag named `name`.
        if name.startswith("_"):
            raise AttributeError(name)
        node = self._node.select_one(name)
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
                else:
                    walk(child)

        walk(self._node)
        return separator.join(pieces)

    def select(self, query: str) -> list[Tag]:
        return [_wrap(node) for node in self._node.select(query)]

    def select_one(self, query: str) -> Tag | None:
        node = self._node.select_one(query)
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
        query = _css(name, attrs, class_, id)
        if query is None:
            return self._fallback_find_all(
                name, attrs, class_, id, recursive, limit
            )
        if not recursive:
            return self._filter_children(name, attrs, class_, id, limit)
        nodes = self._node.select(query)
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
            if name is not None and name is not True and tag.name != name:
                continue
            current = tag.attrs
            if id is not None and current.get("id") != id:
                continue
            if class_ is not None:
                wanted = _classes(class_)
                have = _classes(current.get("class", []))
                if not all(value in have for value in wanted):
                    continue
            if attrs and any(
                key not in current or (value is not True and current[key] != value)
                for key, value in attrs.items()
            ):
                continue
            out.append(tag)
            if limit is not None and len(out) >= limit:
                break
        return out

    def _fallback_find_all(self, name, attrs, class_, id, recursive, limit):
        # Only the common Python-filter cases: a string name or a callable.
        out: list[Tag] = []
        stack = list(self._node.children()) if recursive else list(self._node.children())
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
            if callable(name):
                if not name(self.name):
                    return False
            elif self.name != name:
                return False
        current = self.attrs
        if id is not None and current.get("id") != id:
            return False
        if class_ is not None:
            wanted = _classes(class_)
            have = _classes(current.get("class", []))
            if not all(value in have for value in wanted):
                return False
        if attrs and any(
            key not in current or (value is not True and current[key] != value)
            for key, value in attrs.items()
        ):
            return False
        return True

    def decompose(self) -> None:
        self._node.decompose()

    def extract(self):
        self._node.extract()
        return self

    def get(self, key: str, default=None):
        return self.attrs.get(key, default)

    def has_attr(self, key: str) -> bool:
        return key in self.attrs

    def __getitem__(self, key: str):
        return self.attrs[key]

    def __setitem__(self, key: str, value) -> None:
        raise NotImplementedError(
            "attribute mutation needs the mutable-tree backend"
        )

    def __delitem__(self, key: str) -> None:
        raise NotImplementedError(
            "attribute mutation needs the mutable-tree backend"
        )

    def __str__(self) -> str:
        return self._node.html

    def __repr__(self) -> str:
        return f"<{self.name} {self.attrs!r}>" if self.attrs else f"<{self.name}>"

    def __eq__(self, other) -> bool:
        if not isinstance(other, Tag):
            return NotImplemented
        return (
            self.name == other.name
            and self.attrs == other.attrs
            and self._node.html == other._node.html
        )


class BeautifulSoup(Tag):
    """The document root; the API mirrors the common bs4 surface."""

    def __init__(self, markup="", features="lxml", mode="none", **kwargs):
        if isinstance(markup, bytes):
            markup = markup.decode("utf-8", "replace")
        node = Node.parse(str(markup), mode)
        super().__init__(node)
        self.builder = features

    @property
    def name(self):
        return "[document]"

    @property
    def attrs(self):
        return {}

    def __repr__(self) -> str:
        return f"<BeautifulSoup {self._node.html[:40]!r}>"


__all__ = ["BeautifulSoup", "Tag", "NavigableString"]
