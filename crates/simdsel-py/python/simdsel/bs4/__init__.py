"""A BeautifulSoup-shaped mutable facade over the Rust logical tree.

The first vertical slice covers parsing, navigation, ``select`` / ``find_all``,
attribute mutation, ``append`` / ``insert`` / ``extract`` / ``decompose`` and
source-level serialization.  Non-standard soupsieve selectors and bs4's exact
formatter are not implemented yet.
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


def _attr_name(key: str) -> str:
    return key[:-1] if key.endswith("_") and key != "_" else key


def _classes(value) -> list[str]:
    if isinstance(value, (list, tuple, set)):
        return [str(item) for item in value]
    return str(value).split()


def _escape(value: str) -> str:
    return value.replace("\\", "\\\\").replace('"', '\\"')


def _css(name=None, attrs=None, class_=None, id=None) -> str | None:
    parts: list[str] = []
    if isinstance(name, str):
        if name not in ("", "*"):
            parts.append(name)
    elif name is not None and name is not True:
        return None
    if id is not None:
        parts.append("#" + _escape(str(id)))
    if class_ is not None:
        for value in _classes(class_):
            parts.append("." + _escape(value))
    if attrs:
        for key, value in attrs.items():
            if value is True:
                parts.append("[" + _escape(key) + "]")
            elif value is None:
                continue
            elif isinstance(value, str):
                parts.append('[' + _escape(key) + '="' + _escape(value) + '"]')
            else:
                return None
    return "".join(parts) or "*"


class AttributeList(list):
    """A multi-valued attribute value that writes back to the tree."""

    def __init__(self, tag: "Tag", key: str, values):
        super().__init__(values)
        self._tag = tag
        self._key = key

    def _sync(self):
        self._tag._node.set_attr(self._key, " ".join(str(item) for item in self))

    def append(self, value):
        super().append(value)
        self._sync()

    def extend(self, values):
        super().extend(values)
        self._sync()

    def insert(self, index, value):
        super().insert(index, value)
        self._sync()

    def remove(self, value):
        super().remove(value)
        self._sync()

    def pop(self, index=-1):
        value = super().pop(index)
        self._sync()
        return value

    def clear(self):
        super().clear()
        self._sync()

    def __setitem__(self, index, value):
        super().__setitem__(index, value)
        self._sync()

    def __delitem__(self, index):
        super().__delitem__(index)
        self._sync()

    def __iadd__(self, values):
        result = super().__iadd__(values)
        self._sync()
        return result


class TagAttrs(dict):
    """A dict view that writes assignments back to the Rust tree."""

    def __init__(self, tag: "Tag"):
        self._tag = tag
        super().__init__()
        for key, value in tag._node.attrs:
            super().__setitem__(key, self._value(key, value))

    def _value(self, key, value):
        if key in MULTI_VALUED:
            return AttributeList(self._tag, key, value.split())
        return value

    def __getitem__(self, key):
        value = super().__getitem__(key)
        if key in MULTI_VALUED and not isinstance(value, AttributeList):
            value = AttributeList(self._tag, key, _classes(value))
            super().__setitem__(key, value)
        return value

    def __setitem__(self, key, value):
        if isinstance(value, (list, tuple, set)):
            value = " ".join(str(item) for item in value)
        else:
            value = str(value)
        self._tag._node.set_attr(key, value)
        super().__setitem__(key, self._value(key, value))

    def __delitem__(self, key):
        self._tag._node.del_attr(key)
        super().__delitem__(key)

    def update(self, *args, **kwargs):
        for key, value in dict(*args, **kwargs).items():
            self[key] = value

    def pop(self, key, *default):
        if key in self:
            value = super().pop(key)
            self._tag._node.del_attr(key)
            return value
        if default:
            return default[0]
        raise KeyError(key)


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
    def previous_sibling(self):
        node = self._node.prev_sibling
        return None if node is None else _wrap(node)

    @property
    def string(self):
        return self

    def __repr__(self) -> str:
        return f"NavigableString({str(self)!r})"


def _wrap(node: Node):
    kind = node.kind
    if kind == "text":
        return NavigableString(node)
    if kind == "document":
        return BeautifulSoup._from_node(node)
    return Tag(node)


class Tag:
    """A BeautifulSoup Tag backed by a stable Rust node key."""

    def __init__(self, node: Node):
        self._node = node

    @property
    def name(self) -> str | None:
        return self._node.name

    @name.setter
    def name(self, value: str) -> None:
        self._node.set_name(value)

    @property
    def attrs(self) -> TagAttrs:
        return TagAttrs(self)

    @attrs.setter
    def attrs(self, value) -> None:
        for key, _ in self._node.attrs:
            self._node.del_attr(key)
        for key, item in dict(value).items():
            if isinstance(item, (list, tuple, set)):
                item = " ".join(str(part) for part in item)
            self._node.set_attr(key, str(item))

    @property
    def text(self) -> str:
        return self._node.text

    @property
    def string(self):
        children = self._node.children()
        if len(children) == 1 and children[0].kind == "text":
            return NavigableString(children[0])
        return None

    @string.setter
    def string(self, value) -> None:
        if value is None:
            self._node.clear()
        elif isinstance(value, Tag):
            self._node.clear()
            self._node.append(value._node)
        else:
            self._node.set_string(str(value))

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

    @property
    def previous_sibling(self):
        node = self._node.prev_sibling
        return None if node is None else _wrap(node)

    def __getattr__(self, name: str):
        if name.startswith("_"):
            raise AttributeError(name)
        node = self._node.select_one(name)
        if node is None:
            raise AttributeError(
                f"{type(self).__name__!r} object has no attribute {name!r}"
            )
        return _wrap(node)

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
            merged = dict(attrs or {})
            merged.update(kwargs)
            attrs = merged
        query = _css(name, attrs, class_, id)
        if query is None:
            return self._fallback_find_all(name, attrs, class_, id, recursive, limit)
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
            if not tag._matches(name, attrs, class_, id):
                continue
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

    def append(self, child) -> None:
        if isinstance(child, Tag):
            self._node.append(child._node)
        else:
            text = self._node.new_text(str(child))
            self._node.append(text)

    def insert(self, index: int, child) -> None:
        node = child._node if isinstance(child, Tag) else self._node.new_text(str(child))
        children = self._node.children()
        if index <= 0:
            if children:
                children[0].insert_before(node)
            else:
                self._node.append(node)
        elif index >= len(children):
            self._node.append(node)
        else:
            children[index - 1].insert_after(node)

    def insert_before(self, child) -> None:
        node = child._node if isinstance(child, Tag) else self._node.new_text(str(child))
        self._node.insert_before(node)

    def insert_after(self, child) -> None:
        node = child._node if isinstance(child, Tag) else self._node.new_text(str(child))
        self._node.insert_after(node)

    def replace_with(self, child) -> None:
        node = child._node if isinstance(child, Tag) else self._node.new_text(str(child))
        self._node.replace_with(node)

    def decompose(self) -> None:
        self._node.decompose()

    def extract(self):
        self._node.extract()
        return self

    def clear(self) -> None:
        self._node.clear()

    def get(self, key: str, default=None):
        return self.attrs.get(key, default)

    def has_attr(self, key: str) -> bool:
        return key in self.attrs

    def new_tag(self, name: str, **attrs) -> "Tag":
        tag = Tag(self._node.new_element(name))
        for key, value in attrs.items():
            tag[_attr_name(key)] = value
        return tag

    def new_string(self, text: str) -> NavigableString:
        return NavigableString(self._node.new_text(text))

    def __getitem__(self, key: str):
        return self.attrs[key]

    def __setitem__(self, key: str, value) -> None:
        self.attrs[key] = value

    def __delitem__(self, key: str) -> None:
        del self.attrs[key]

    def __str__(self) -> str:
        return self._node.html

    def __repr__(self) -> str:
        return f"<{self.name} {dict(self.attrs)!r}>"

    def __eq__(self, other) -> bool:
        if not isinstance(other, Tag):
            return NotImplemented
        return (
            self.name == other.name
            and dict(self.attrs) == dict(other.attrs)
            and self._node.html == other._node.html
        )


class BeautifulSoup(Tag):
    """The document root; mirrors the common bs4 surface."""

    def __init__(self, markup="", features="lxml", mode="none", **kwargs):
        if isinstance(markup, bytes):
            markup = markup.decode("utf-8", "replace")
        super().__init__(Node.parse(str(markup), mode))
        self.builder = features

    @classmethod
    def _from_node(cls, node: Node) -> "BeautifulSoup":
        soup = cls.__new__(cls)
        Tag.__init__(soup, node)
        soup.builder = "lxml"
        return soup

    @property
    def name(self):
        return "[document]"

    @name.setter
    def name(self, value):
        pass

    @property
    def attrs(self):
        return {}

    @property
    def parent(self):
        return None

    def new_tag(self, name: str, **attrs) -> Tag:
        tag = Tag(self._node.new_element(name))
        for key, value in attrs.items():
            tag[_attr_name(key)] = value
        return tag

    def __repr__(self) -> str:
        return f"<BeautifulSoup {self._node.html[:40]!r}>"


__all__ = ["BeautifulSoup", "Tag", "NavigableString", "AttributeList"]
