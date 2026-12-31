from collections import Counter


def unseen(key, data):
    counts = Counter(data)
    return key not in list(counts.keys())  # xpd: list-wrapped-dict-view


def has_entry(key, mapping):
    return key in list(mapping.keys())  # xpd: list-wrapped-dict-view


def snapshot_delete(mapping):
    for key in list(mapping.keys()):
        del mapping[key]


def non_key_controls(key, mapping):
    first = list(mapping.keys())[0]
    return (
        key in list(mapping.items()),
        first,
        [1, 2] in list(mapping.keys()),
    )


class LabelMap(dict):
    def keys(self):
        return [label.upper() for label in super().keys()]


def transformed_keys(label):
    labels = LabelMap({"a": 1})
    return label in list(labels.keys())
