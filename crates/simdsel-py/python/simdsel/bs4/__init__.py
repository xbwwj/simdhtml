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
            if not isinstance(key, str):
                return None
            if value is True:
                parts.append("[" + _escape(key) + "]")
            elif value is None:
                continue
            elif isinstance(value, str):
                if key in MULTI_VALUED and " " not in value:
                    parts.append("[" + _escape(key) + '~="' + _escape(value) + '"]')
                else:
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

    def setdefault(self, key, default=None):
        if key not in self:
            self[key] = default
        return self[key]

    def clear(self):
        for key in list(self):
            del self[key]


class NavigableString(str):
    """A text node; subclasses ``str`` exactly like bs4."""

    def __new__(cls, node: Node, soup=None):
        obj = str.__new__(cls, node.text)
        obj._node = node
        obj._soup = soup
        return obj

    @property
    def parent(self):
        node = self._node.parent
        return None if node is None else _wrap(node, self._soup)

    @property
    def next_sibling(self):
        node = self._node.next_sibling
        return None if node is None else _wrap(node, self._soup)

    @property
    def previous_sibling(self):
        node = self._node.prev_sibling
        return None if node is None else _wrap(node, self._soup)

    @property
    def string(self):
        return self

    def get_text(self, separator="", strip=False, types=None) -> str:
        value = str(self)
        return value.strip() if strip else value

    def extract(self):
        self._node.extract()
        return self

    def decompose(self) -> None:
        self._node.decompose()

    def replace_with(self, replace_with):
        node = _node_of(replace_with, self._node)
        self._node.replace_with(node)
        return self

    def insert_before(self, child) -> None:
        self._node.insert_before(_node_of(child, self._node))

    def insert_after(self, child) -> None:
        self._node.insert_after(_node_of(child, self._node))

    def wrap(self, wrap_inside: "Tag") -> "Tag":
        self._node.replace_with(wrap_inside._node)
        wrap_inside._node.append(self._node)
        return wrap_inside

    def decode(self, *args, **kwargs) -> str:
        return str(self)

    def encode(self, encoding="utf-8", *args, **kwargs) -> bytes:
        return str(self).encode(encoding)

    def prettify(self, encoding=None, formatter="minimal"):
        text = str(self)
        return text.encode(encoding) if encoding else text

    def smooth(self) -> None:
        pass

    def __copy__(self):
        return _wrap(self._node.clone_node(True), self._soup)

    def __deepcopy__(self, memo=None):
        return _wrap(self._node.clone_node(True), self._soup)

    def __repr__(self) -> str:
        return str.__repr__(self)


class PreformattedString(NavigableString):
    """Marker for strings that are never smoothed or entity-escaped."""


class Comment(PreformattedString):
    pass


class CData(PreformattedString):
    pass


class ProcessingInstruction(PreformattedString):
    pass


class Declaration(PreformattedString):
    pass


class Doctype(PreformattedString):
    pass


class Script(NavigableString):
    pass


class Stylesheet(NavigableString):
    pass


class TemplateString(NavigableString):
    pass


def _insert_child_at(parent: Node, index: int, child: Node) -> None:
    siblings = parent.children()
    if index <= 0:
        if siblings:
            siblings[0].insert_before(child)
        else:
            parent.append(child)
    elif index >= len(siblings):
        parent.append(child)
    else:
        siblings[index - 1].insert_after(child)


def _node_of(value, owner: Node | None = None) -> Node:
    if isinstance(value, (Tag, NavigableString)):
        return value._node
    if owner is not None and isinstance(value, str):
        return owner.new_text(value)
    return value


def _wrap(node: Node, soup: "BeautifulSoup" | None = None):
    if soup is not None:
        cached = soup._cache.get(node.node_id)
        if cached is not None:
            return cached
    kind = node.kind
    if kind == "text":
        parent = node.parent
        if parent is not None and parent.name == "script":
            obj = Script(node, soup)
        elif parent is not None and parent.name == "style":
            obj = Stylesheet(node, soup)
        else:
            obj = NavigableString(node, soup)
    elif kind == "comment":
        obj = Comment(node, soup)
    elif kind == "cdata":
        obj = CData(node, soup)
    elif kind == "processing-instruction":
        obj = ProcessingInstruction(node, soup)
    elif kind == "declaration":
        obj = Declaration(node, soup)
    elif kind == "doctype":
        obj = Doctype(node, soup)
    elif kind == "document":
        obj = soup or BeautifulSoup._from_node(node)
    else:
        obj = Tag(node, soup)
    if soup is not None:
        soup._cache[node.node_id] = obj
    return obj


def _string_matches_value(value, string) -> bool:
    if string is True:
        return True
    if isinstance(string, str):
        return str(value) == string
    if hasattr(string, "search"):
        return bool(string.search(str(value)))
    if callable(string):
        return bool(string(value))
    return False


def _attr_value_matches(expected, actual) -> bool:
    if expected is True:
        return actual is not None
    if expected is None:
        return actual is None
    if isinstance(expected, str):
        if isinstance(actual, list):
            return expected in actual or expected == " ".join(actual)
        return actual == expected
    if hasattr(expected, "search"):
        return bool(expected.search(str(actual)))
    if callable(expected):
        return bool(expected(actual))
    if isinstance(expected, (list, tuple, set, frozenset)):
        if isinstance(actual, list):
            return any(item in expected for item in actual)
        return actual in expected
    return actual == expected


class Tag:
    """A BeautifulSoup Tag backed by a stable Rust node key."""

    def __init__(self, node: Node, soup=None):
        self._node = node
        self._soup = soup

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
        if len(children) != 1:
            return None
        child = _wrap(children[0], self._soup)
        if isinstance(child, NavigableString):
            return child
        if isinstance(child, Tag):
            return child.string
        return None

    @string.setter
    def string(self, value) -> None:
        if value is None:
            self._node.clear()
        elif isinstance(value, (Tag, NavigableString)):
            self._node.clear()
            self._node.append(value._node)
        else:
            self._node.set_string(str(value))

    @property
    def children(self):
        return [_wrap(node, self._soup) for node in self._node.children()]

    @property
    def contents(self):
        return self.children

    @property
    def parent(self):
        node = self._node.parent
        return None if node is None else _wrap(node, self._soup)

    @property
    def next_sibling(self):
        node = self._node.next_sibling
        return None if node is None else _wrap(node, self._soup)

    @property
    def previous_sibling(self):
        node = self._node.prev_sibling
        return None if node is None else _wrap(node, self._soup)

    def __getattr__(self, name: str):
        if name.startswith("_"):
            raise AttributeError(name)
        node = self._node.select_one(name)
        if node is None:
            raise AttributeError(
                f"{type(self).__name__!r} object has no attribute {name!r}"
            )
        return _wrap(node, self._soup)

    def get_text(self, separator: str = "", strip: bool = False, types=None) -> str:
        if types is None:
            types = (NavigableString, CData)
        pieces: list[str] = []

        def wanted(value) -> bool:
            if isinstance(types, type):
                return type(value) is types
            return type(value) in types

        def walk(node: Node):
            for child in node.children():
                wrapped = _wrap(child, self._soup)
                if wanted(wrapped):
                    value = str(wrapped)
                    pieces.append(value.strip() if strip else value)
                elif isinstance(wrapped, Tag):
                    walk(child)

        walk(self._node)
        return separator.join(pieces)

    def select(self, query: str, namespaces=None, limit=None, **kwargs) -> list[Tag]:
        nodes = self._node.select(query)
        if limit is not None:
            nodes = nodes[:limit]
        return [_wrap(node, self._soup) for node in nodes]

    def select_one(self, query: str, namespaces=None, **kwargs) -> Tag | None:
        node = self._node.select_one(query)
        return None if node is None else _wrap(node, self._soup)

    def find_all(
        self,
        name=None,
        attrs=None,
        class_=None,
        id=None,
        string=None,
        recursive: bool = True,
        limit: int | None = None,
        **kwargs,
    ) -> list[Tag]:
        if limit is not None and limit < 0:
            limit = None
        if limit == 0:
            return []
        if kwargs:
            merged = dict(attrs or {})
            merged.update(kwargs)
            attrs = merged
        query = None if string is not None else _css(name, attrs, class_, id)
        if query is None:
            return self._fallback_find_all(
                name, attrs, class_, id, string, recursive, limit
            )
        if not recursive:
            return self._filter_children(name, attrs, class_, id, string, limit)
        nodes = self._node.select(query)
        if limit is not None:
            nodes = nodes[:limit]
        return [_wrap(node, self._soup) for node in nodes]

    def find(self, *args, **kwargs):
        found = self.find_all(*args, **kwargs)
        return found[0] if found else None

    def __call__(self, *args, **kwargs):
        return self.find(*args, **kwargs)

    def _filter_children(self, name, attrs, class_, id, string, limit):
        string_only = (
            string is not None
            and name is None
            and attrs is None
            and class_ is None
            and id is None
        )
        out = []
        for child in self._node.children():
            wrapped = _wrap(child, self._soup)
            if string_only and isinstance(wrapped, NavigableString):
                if _string_matches_value(wrapped, string):
                    out.append(wrapped)
            elif (
                not string_only
                and child.kind == "element"
                and wrapped._matches(name, attrs, class_, id, string)
            ):
                out.append(wrapped)
            if limit is not None and len(out) >= limit:
                break
        return out

    def _fallback_find_all(self, name, attrs, class_, id, string, recursive, limit):
        string_only = (
            string is not None
            and name is None
            and attrs is None
            and class_ is None
            and id is None
        )
        out = []
        stack = list(self._node.children())
        while stack:
            node = stack.pop(0)
            wrapped = _wrap(node, self._soup)
            if string_only and isinstance(wrapped, NavigableString):
                if _string_matches_value(wrapped, string):
                    out.append(wrapped)
                    if limit is not None and len(out) >= limit:
                        break
            elif (
                not string_only
                and node.kind == "element"
                and wrapped._matches(name, attrs, class_, id, string)
            ):
                out.append(wrapped)
                if limit is not None and len(out) >= limit:
                    break
            if recursive:
                stack[0:0] = list(node.children())
        return out

    def _matches(self, name, attrs, class_, id, string=None) -> bool:
        if isinstance(name, SoupStrainer):
            return name.match(self)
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
                if isinstance(key, str):
                    present = key in current
                    if value is True:
                        if not present:
                            return False
                        continue
                    if value is None:
                        if present:
                            return False
                        continue
                    if not present or not _attr_value_matches(value, current[key]):
                        return False
                elif hasattr(key, "search") or callable(key):
                    matched = [
                        actual
                        for name, actual in current.items()
                        if (key.search(name) if hasattr(key, "search") else key(name))
                    ]
                    if not matched:
                        return False
                    if value is True:
                        continue
                    if value is None:
                        return False
                    if not any(_attr_value_matches(value, actual) for actual in matched):
                        return False
                else:
                    return False
        if string is not None:
            value = self.string
            if value is None:
                return False
            if string is True:
                return True
            if isinstance(string, str):
                if str(value) != string:
                    return False
            elif hasattr(string, "search"):
                if not string.search(str(value)):
                    return False
            elif callable(string):
                if not string(value):
                    return False
            else:
                return False
        return True

    def __iter__(self):
        return iter(self.contents)

    def __len__(self) -> int:
        return len(self._node.children())

    def __contains__(self, value) -> bool:
        return value in self.contents

    def __bool__(self) -> bool:
        return True

    def index(self, value) -> int:
        for index, child in enumerate(self.contents):
            if child is value or child == value:
                return index
        raise ValueError("Tag is not in the contents of this tag")

    @property
    def descendants(self):
        stack = list(self._node.children())
        while stack:
            node = stack.pop(0)
            yield _wrap(node, self._soup)
            if node.kind == "element":
                stack[0:0] = list(node.children())

    @property
    def parents(self):
        node = self._node.parent
        while node is not None:
            yield _wrap(node, self._soup)
            node = node.parent

    @property
    def next_siblings(self):
        node = self._node.next_sibling
        while node is not None:
            yield _wrap(node, self._soup)
            node = node.next_sibling

    @property
    def previous_siblings(self):
        node = self._node.prev_sibling
        while node is not None:
            yield _wrap(node, self._soup)
            node = node.prev_sibling

    @property
    def strings(self):
        for node in self.descendants:
            if type(node) in (NavigableString, CData):
                yield node

    @property
    def stripped_strings(self):
        for value in self.strings:
            text = str(value).strip()
            if text:
                yield _wrap(value._node.new_text(text), self._soup)

    def _elements(self):
        for node in self.descendants:
            if isinstance(node, Tag):
                yield node

    def find_parent(self, name=None, attrs=None, class_=None, id=None, string=None):
        for parent in self.parents:
            if isinstance(parent, Tag) and parent._matches(
                name, attrs, class_, id, string
            ):
                return parent
        return None

    def find_parents(self, name=None, attrs=None, class_=None, id=None, string=None, limit=None):
        if limit == 0:
            return []
        out = []
        for parent in self.parents:
            if isinstance(parent, Tag) and parent._matches(
                name, attrs, class_, id, string
            ):
                out.append(parent)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def find_next_sibling(self, name=None, attrs=None, class_=None, id=None, string=None):
        for node in self.next_siblings:
            if self._matches_result(node, name, attrs, class_, id, string):
                return node
        return None

    def find_next_siblings(self, name=None, attrs=None, class_=None, id=None, string=None, limit=None):
        if limit == 0:
            return []
        out = []
        for node in self.next_siblings:
            if self._matches_result(node, name, attrs, class_, id, string):
                out.append(node)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def find_previous_sibling(self, name=None, attrs=None, class_=None, id=None, string=None):
        for node in self.previous_siblings:
            if self._matches_result(node, name, attrs, class_, id, string):
                return node
        return None

    def find_previous_siblings(self, name=None, attrs=None, class_=None, id=None, string=None, limit=None):
        if limit == 0:
            return []
        out = []
        for node in self.previous_siblings:
            if self._matches_result(node, name, attrs, class_, id, string):
                out.append(node)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def _document(self):
        node = self._node
        while node.parent is not None:
            node = node.parent
        return _wrap(node, self._soup)

    def _all_after(self):
        document = self._document()
        elements = list(document.descendants)
        for index, element in enumerate(elements):
            if getattr(element, "_node", None) is not None and element._node.node_id == self._node.node_id:
                return elements[index + 1 :]
        return []

    def _matches_result(self, node, name, attrs, class_, id, string):
        if isinstance(node, NavigableString):
            return (
                string is not None
                and name is None
                and attrs is None
                and class_ is None
                and id is None
                and _string_matches_value(node, string)
            )
        if isinstance(node, Tag):
            return (
                not (name is None and attrs is None and class_ is None and id is None and string is not None)
                and node._matches(name, attrs, class_, id, string)
            )
        return False

    def find_all_next(self, name=None, attrs=None, class_=None, id=None, string=None, limit=None):
        if limit == 0:
            return []
        out = []
        for node in self._all_after():
            if self._matches_result(node, name, attrs, class_, id, string):
                out.append(node)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def find_all_previous(self, name=None, attrs=None, class_=None, id=None, string=None, limit=None):
        document = self._document()
        elements = list(document.descendants)
        target = None
        for index, element in enumerate(elements):
            if getattr(element, "_node", None) is not None and element._node.node_id == self._node.node_id:
                target = index
                break
        out = []
        if target is None:
            return out
        for node in reversed(elements[:target]):
            if self._matches_result(node, name, attrs, class_, id, string):
                out.append(node)
                if limit is not None and len(out) >= limit:
                    break
        return out

    def find_next(self, name=None, attrs=None, class_=None, id=None, string=None):
        for node in self._all_after():
            if self._matches_result(node, name, attrs, class_, id, string):
                return node
        return None

    def wrap(self, wrap_inside: "Tag") -> "Tag":
        self._node.replace_with(wrap_inside._node)
        wrap_inside._node.append(self._node)
        return wrap_inside

    def unwrap(self):
        parent = self._node.parent
        if parent is None:
            raise ValueError(
                "Cannot replace an element with its contents when that element is not part of a tree."
            )
        index = 0
        for position, child in enumerate(parent.children()):
            if child.node_id == self._node.node_id:
                index = position
                break
        else:
            raise ValueError("Tag is not in the contents of its parent")
        children = list(self._node.children())
        self._node.extract()
        for child in reversed(children):
            _insert_child_at(parent, index, child)
        return self

    def smooth(self) -> None:
        for child in list(self._node.children()):
            if child.kind == "element":
                Tag(child).smooth()
        contents = self.contents
        marked = []
        for index, first in enumerate(contents[:-1]):
            second = contents[index + 1]
            if (
                isinstance(first, NavigableString)
                and isinstance(second, NavigableString)
                and not isinstance(first, PreformattedString)
                and not isinstance(second, PreformattedString)
            ):
                marked.append(index)
        for index in reversed(marked):
            first = contents[index]
            second = contents[index + 1]
            merged = first._node.new_text(str(first) + str(second))
            first._node.insert_before(merged)
            first._node.extract()
            second._node.extract()
            first._node.decompose()
            second._node.decompose()

    def decode(self, indent_level=None, eventual_encoding="utf-8", formatter="minimal", **kwargs) -> str:
        if indent_level is None:
            return str(self)
        return _pretty(self._node, 0) + "\n"

    def encode(self, encoding="utf-8", indent_level=None, formatter="minimal", **kwargs) -> bytes:
        return self.decode(indent_level, encoding, formatter).encode(encoding)

    def prettify(self, encoding=None, formatter="minimal"):
        text = self.decode(indent_level=0, formatter=formatter)
        return text.encode(encoding) if encoding else text

    def append(self, child) -> None:
        if isinstance(child, (Tag, NavigableString)):
            self._node.append(child._node)
        else:
            text = self._node.new_text(str(child))
            self._node.append(text)

    def insert(self, index: int, child) -> None:
        node = (
            child._node
            if isinstance(child, (Tag, NavigableString))
            else self._node.new_text(str(child))
        )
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
        node = (
            child._node
            if isinstance(child, (Tag, NavigableString))
            else self._node.new_text(str(child))
        )
        self._node.insert_before(node)

    def insert_after(self, child) -> None:
        node = (
            child._node
            if isinstance(child, (Tag, NavigableString))
            else self._node.new_text(str(child))
        )
        self._node.insert_after(node)

    def replace_with(self, child):
        node = (
            child._node
            if isinstance(child, (Tag, NavigableString))
            else self._node.new_text(str(child))
        )
        self._node.replace_with(node)
        return self

    def decompose(self) -> None:
        self._node.decompose()

    def extract(self):
        self._node.extract()
        return self

    def clear(self) -> None:
        self._node.clear()

    def get(self, key: str, default=None):
        return self.attrs.get(key, default)

    def setdefault(self, key: str, default=None):
        if key not in self.attrs:
            self[key] = default
        return self[key]

    def get_attribute_list(self, key: str, default=None):
        value = self.attrs.get(key)
        if value is None:
            return [] if default is None else [default]
        return value if isinstance(value, list) else [value]

    def has_attr(self, key: str) -> bool:
        return key in self.attrs

    @property
    def is_empty_element(self) -> bool:
        return self.name in _VOID_ELEMENTS

    @property
    def can_be_empty_element(self) -> bool:
        return self.is_empty_element

    def new_tag(self, name: str, **attrs) -> "Tag":
        tag = Tag(self._node.new_element(name), self._soup)
        for key, value in attrs.items():
            tag[_attr_name(key)] = value
        return tag

    def new_string(self, text: str, subclass=None) -> NavigableString:
        if subclass in (Comment, CData, ProcessingInstruction, Declaration, Doctype):
            kind = {
                Comment: "comment",
                CData: "cdata",
                ProcessingInstruction: "processing-instruction",
                Declaration: "declaration",
                Doctype: "doctype",
            }[subclass]
            node = self._node.new_comment(text, kind)
        else:
            node = self._node.new_text(text)
        return _wrap(node, self._soup)

    def __getitem__(self, key):
        if isinstance(key, str):
            return self.attrs[key]
        return self.contents[key]

    def __setitem__(self, key, value) -> None:
        if isinstance(key, str):
            self.attrs[key] = value
            return
        children = self.contents
        if isinstance(key, slice):
            selected = children[key]
            insert_at = key.start or 0
            for child in selected:
                child.extract()
                child.decompose()
            self.insert(insert_at, value)
            return
        old = children[key]
        new = _wrap(_node_of(value, self._node), self._soup)
        old.replace_with(new)
        old.decompose()

    def __delitem__(self, key) -> None:
        if isinstance(key, str):
            del self.attrs[key]
            return
        children = self.contents
        if isinstance(key, slice):
            selected = children[key]
        else:
            selected = [children[key]]
        for child in selected:
            child.extract()
            child.decompose()

    @property
    def next_element(self):
        return next(self.next_elements, None)

    @property
    def previous_element(self):
        return next(self.previous_elements, None)

    @property
    def next_elements(self):
        yield from self._all_after()

    @property
    def previous_elements(self):
        document = self._document()
        elements = list(document.descendants)
        target = None
        for index, element in enumerate(elements):
            if getattr(element, "_node", None) is not None and element._node.node_id == self._node.node_id:
                target = index
                break
        if target is not None:
            yield from reversed(elements[:target])

    def find_previous(self, name=None, attrs=None, class_=None, id=None, string=None):
        for node in self.previous_elements:
            if self._matches_result(node, name, attrs, class_, id, string):
                return node
        return None

    def __str__(self) -> str:
        return self._node.html

    def __repr__(self) -> str:
        return self.decode()

    def __eq__(self, other) -> bool:
        if self is other:
            return True
        if not isinstance(other, Tag):
            return False
        if (
            self.name != other.name
            or dict(self.attrs) != dict(other.attrs)
            or len(self) != len(other)
        ):
            return False
        return all(a == b for a, b in zip(self.contents, other.contents))

    def __hash__(self) -> int:
        return hash(str(self))

    def __copy__(self):
        return _wrap(self._node.clone_node(True), self._soup)

    def __deepcopy__(self, memo=None):
        return _wrap(self._node.clone_node(True), self._soup)


def _pretty(node: Node, level: int) -> str:
    indent = " " * level
    kind = node.kind
    if kind == "document":
        return "\n".join(_pretty(child, level) for child in node.children())
    if kind != "element":
        return indent + node.html
    name = node.name
    attrs = "".join(f' {key}="{value}"' for key, value in sorted(node.attrs))
    open_tag = f"<{name}{attrs}>"
    if name in _VOID_ELEMENTS:
        return indent + open_tag[:-1] + "/>"
    children = node.children()
    if not children:
        return f"{indent}{open_tag}\n{indent}</{name}>"
    lines = [indent + open_tag]
    for child in children:
        if child.kind == "element":
            lines.append(_pretty(child, level + 1))
        else:
            lines.append(" " * (level + 1) + child.html)
    lines.append(indent + f"</{name}>")
    return "\n".join(lines)


_VOID_ELEMENTS = {
    "area", "base", "br", "col", "embed", "hr", "img", "input",
    "link", "meta", "param", "source", "track", "wbr",
}


class SoupStrainer:
    """A small subset of bs4's SoupStrainer, used by ``parse_only``."""

    def __init__(self, name=None, attrs=None, string=None, **kwargs):
        self.name = name
        self.attrs = dict(attrs or {})
        self.attrs.update(kwargs)
        self.string = string

    def match(self, element) -> bool:
        if isinstance(element, Tag):
            if self.name is None and not self.attrs:
                return False
            return element._matches(
                self.name, self.attrs or None, None, None, self.string
            )
        if isinstance(element, NavigableString):
            return self.string is not None and _string_matches_value(
                element, self.string
            )
        return False


class BeautifulSoup(Tag):
    """The document root; mirrors the common bs4 surface."""

    def __init__(self, markup="", features="lxml", mode="spec", parse_only=None, **kwargs):
        if isinstance(markup, bytes):
            markup = markup.decode("utf-8", "replace")
        self._cache = {}
        super().__init__(Node.parse(str(markup), mode), self)
        self.builder = features
        if parse_only is not None:
            self._apply_parse_only(parse_only)

    def _apply_parse_only(self, strainer: "SoupStrainer") -> None:
        matches = []

        def walk(node: Node):
            wrapped = _wrap(node, self)
            if strainer.match(wrapped):
                matches.append(node)
                return
            for child in node.children():
                walk(child)

        walk(self._node)
        clones = [
            node.clone_node(node.kind == "element") for node in matches
        ]
        self._node.clear()
        self._cache.clear()
        for clone in clones:
            self._node.append(clone)

    @classmethod
    def _from_node(cls, node: Node) -> "BeautifulSoup":
        soup = cls.__new__(cls)
        soup._cache = {}
        Tag.__init__(soup, node, soup)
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
        tag = Tag(self._node.new_element(name), self._soup)
        for key, value in attrs.items():
            tag[_attr_name(key)] = value
        return tag

    def __repr__(self) -> str:
        return self.decode()


__all__ = ["BeautifulSoup", "Tag", "NavigableString", "AttributeList"]
