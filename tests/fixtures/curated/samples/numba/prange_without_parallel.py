import numba
from numba import jit, njit, prange


@numba.njit(fastmath=True, cache=False)
def total(n):
    result = 0
    for i in numba.prange(n):  # xpd: prange-without-parallel
        result += i
    return result


@njit
def bare_njit(n):
    acc = 0
    for i in prange(n):  # xpd: prange-without-parallel
        acc += i
    return acc


@jit("int64(int64)", parallel=False)
def explicit_false(n):
    acc = 0
    for i in prange(n):  # xpd: prange-without-parallel
        acc += i
    return acc


@njit(parallel=True)
def parallel_enabled(n):
    acc = 0
    for i in prange(n):
        acc += i
    return acc


FLAG = True


@njit(parallel=FLAG)
def dynamic_flag(n):
    acc = 0
    for i in prange(n):
        acc += i
    return acc


@njit(inline="always")
def inlined_helper(n):
    acc = 0
    for i in prange(n):
        acc += i
    return acc


@njit
def with_nested_helper(n):
    def helper(m):
        acc = 0
        for i in prange(m):
            acc += i
        return acc

    return helper(n)
