import itertools


def preview_pairs(names, scores):
    return list(zip(names, scores))[:5]  # xpd: list-slice-on-iterator


def preview_scaled(values, reference):
    return tuple(x * 2 for x in values)[: len(reference)]  # xpd: list-slice-on-iterator


def preview_counter():
    return list(itertools.count())[:5]  # xpd: list-slice-on-iterator


def reversed_pairs(names, scores):
    return list(zip(names, scores))[::-1]


def drop_last_pair(names, scores):
    return list(zip(names, scores))[:-1]


def strict_pairs(names, scores):
    return list(zip(names, scores, strict=True))[:5]
