class Duration:
    def __init__(self, days):
        self.days = days

    def __eq__(self, other):
        if not isinstance(other, Duration):
            return NotImplemented
        return self.days == other.days

    def __lt__(self, other):
        if not isinstance(other, Duration):
            return NotImplemented
        return self.days < other.days

    def __ne__(self, other):
        return not self.__eq__(other)  # xpd: comparison-dunder-truth-test

    def __gt__(self, other):
        return not (self.__lt__(other) or self.__eq__(other))  # xpd: comparison-dunder-truth-test, comparison-dunder-truth-test

    def is_equal_bool(self, other):
        return bool(self.__eq__(other))  # xpd: comparison-dunder-truth-test

    def matches_any(self, items):
        return [item for item in items if self.__eq__(item)]  # xpd: comparison-dunder-truth-test

    def fallback_equal(self, other, default):
        return default or self.__eq__(other)

    def same_identity_check(self, other):
        return self.__eq__(other) is NotImplemented


class GuardedDuration:
    def __init__(self, days):
        self.days = days

    def __eq__(self, other):
        if not isinstance(other, GuardedDuration):
            return NotImplemented
        return self.days == other.days

    def __ne__(self, other):
        if not isinstance(other, GuardedDuration):
            return NotImplemented
        return not self.__eq__(other)

    def propagated(self, other):
        equal = self.__eq__(other)
        return equal if equal is NotImplemented else not equal


class PlainDuration:
    def __init__(self, days):
        self.days = days

    def __eq__(self, other):
        return isinstance(other, PlainDuration) and self.days == other.days

    def __ne__(self, other):
        return not self.__eq__(other)
