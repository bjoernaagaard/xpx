"""Sample fixtures for `optimize/list-then-sort`."""


def ascending(source):
    if source is None:
        return []
    ordered = list(source)
    ordered.sort()  # xpd: list-then-sort
    return ordered


def descending(source):
    ordered = list(source)
    ordered.sort(reverse=True)  # xpd: list-then-sort
    return ordered


def explicit_ascending(source):
    ordered = list(source)
    ordered.sort(reverse=False)  # xpd: list-then-sort
    return ordered


class Results:
    def __init__(self, pvalues, size):
        self._pvalues = pvalues
        self.size = size

    @property
    def included(self):
        incl_loc = self._pvalues.Pvalue >= self.size
        included = list(self._pvalues.index[incl_loc])
        included.sort()  # xpd: list-then-sort
        return included


def keep_passthrough_wrapper(source):
    ordered = list(source)
    ordered.sort()
    return ordered


def keep_with_key(source):
    ordered = list(source)
    ordered.sort(key=len)
    return ordered


def keep_try_block(source):
    try:
        ordered = list(source)
        ordered.sort()
        return ordered
    except TypeError:
        return ordered


def keep_captured_local(items):
    class Reader:
        def __lt__(self, other):
            return len(ordered) > 0

    values = [Reader(), Reader()]
    ordered = list(values)
    ordered.sort()
    return ordered
