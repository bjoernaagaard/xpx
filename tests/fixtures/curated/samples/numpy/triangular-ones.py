import numpy as np


def triangle_from_len(items):
    n = len(items)
    return np.tril(np.ones((n, n)))  # xpd: triangular-ones


def triangle_from_literal():
    n = 8
    return np.tril(np.ones((n, n)))  # xpd: triangular-ones


constant = np.tril(np.ones((32, 32)))  # xpd: triangular-ones
empty = np.tril(np.ones((0, 0)))  # xpd: triangular-ones
already_tri = np.tri(32)


def negatives(items, n, dtype, cond):
    rect = np.tril(np.ones((2, 3)))
    cube = np.tril(np.ones((2, 2, 2)))
    neg = np.tril(np.ones((-1, -1)))
    flag = np.tril(np.ones((True, True)))
    floats = np.tril(np.ones((2.0, 2.0)))
    upper = np.triu(np.ones((4, 4)))
    offset = np.tril(np.ones((4, 4)), k=-1)
    typed = np.tril(np.ones((4, 4), dtype=dtype))
    from_param = np.tril(np.ones((n, n)))
    sz = items.size
    from_size = np.tril(np.ones((sz, sz)))
    if cond:
        m = len(items)
    else:
        m = 4
    from_branch = np.tril(np.ones((m, m)))
    return (
        rect,
        cube,
        neg,
        flag,
        floats,
        upper,
        offset,
        typed,
        from_param,
        from_size,
        from_branch,
    )
