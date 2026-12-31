"""Sample fixtures for `optimize/repeated-list-element`."""


def copies(value):
    return [value for _ in range(10)]  # xpd: repeated-list-element


def slots(rows):
    return [None for _ in range(len(rows))]  # xpd: repeated-list-element


def setup(sink, make):
    waiting = make()
    sink.side_effect = [waiting for _ in range(10)]  # xpd: repeated-list-element


def typed_placeholders(rows):
    out: list[None] = [None for _ in range(len(rows))]  # xpd: repeated-list-element
    return out


def keep_separate_lists():
    return [[] for _ in range(10)]


def keep_dynamic_name(value, rows):
    return [value for _ in range(len(rows))]


def keep_attribute_read(obj):
    return [obj.value for _ in range(10)]


def keep_conditional_expression(waiting, acquired):
    return [waiting if i < 2 else acquired for i in range(10)]
