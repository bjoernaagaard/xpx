import sys


class Point:
    x: int
    y: int
    __slots__ = tuple(__annotations__)  # xpd: annotations-name-in-body


class Registry:
    size: int = 0
    seen = locals().get("__annotations__", {})  # xpd: annotations-name-in-body
    from_vars = vars().get("__annotations__")  # xpd: annotations-name-in-body


class Explicit:
    x: int
    __slots__ = ("x",)


class ExplicitAnnotations:
    x: int
    __annotations__ = {"x": int}
    __slots__ = tuple(__annotations__)


class DescriptorAnnotations:
    x: int

    @property
    def __annotations__(self):
        return {"x": int}

    seen = locals().get("__annotations__")


class Guarded:
    x: int
    if sys.version_info < (3, 14):
        __slots__ = tuple(__annotations__)
    else:
        __slots__ = ("x",)


class NoAnnotations:
    seen = locals().get("__annotations__")


def inspect_locals():
    count: int = 1
    return count, locals().get("__annotations__")


POST_CLASS_FIELDS = tuple(Point.__annotations__)

limit: int = 1
EXPORTED = tuple(__annotations__)  # xpd: annotations-name-in-body
TABLE = globals().get("__annotations__", {})  # xpd: annotations-name-in-body
