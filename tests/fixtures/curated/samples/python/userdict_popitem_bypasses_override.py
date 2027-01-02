from collections import UserDict
from collections.abc import MutableMapping


class ReadOnly(UserDict):  # xpd: userdict-popitem-bypasses-override
    def __delitem__(self, key):
        raise TypeError("read-only")


class Bounded(UserDict[str, int]):
    def __setitem__(self, key, value):
        super().__setitem__(key, value)
        if len(self) > 100:
            self.popitem()  # xpd: userdict-popitem-bypasses-override


class Tracked(UserDict):
    popitem = MutableMapping.popitem

    def __delitem__(self, key):
        self.deleted.append(key)
        super().__delitem__(key)
