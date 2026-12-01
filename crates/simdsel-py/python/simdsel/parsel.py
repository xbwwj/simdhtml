"""parsel-compatible selector API."""

from ._simdsel import (
    CannotDropElementWithoutParent,
    CannotRemoveElementWithoutRoot,
    Selector,
    SelectorList,
    __version__,
)

__all__ = [
    "CannotDropElementWithoutParent",
    "CannotRemoveElementWithoutRoot",
    "Selector",
    "SelectorList",
    "__version__",
]
