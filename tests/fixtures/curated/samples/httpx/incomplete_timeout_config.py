import httpx
import pytest


def positives():
    httpx.Timeout()  # xpd: incomplete-timeout-config
    httpx.Timeout(connect=5.0)  # xpd: incomplete-timeout-config
    httpx.Timeout(connect=5.0, read=10.0)  # xpd: incomplete-timeout-config
    httpx.Timeout(connect=5.0, read=10.0, write=10.0)  # xpd: incomplete-timeout-config
    httpx.Timeout(httpx.Timeout(5.0), connect=10.0)  # xpd: incomplete-timeout-config

    base = httpx.Timeout(5.0)
    httpx.Timeout(timeout=base, read=30.0)  # xpd: incomplete-timeout-config


def negatives(args, timeout_kwargs, rest, default):
    # 1. Valid httpx.Timeout forms
    httpx.Timeout(5.0)
    httpx.Timeout(None)
    httpx.Timeout(None, connect=5.0)
    httpx.Timeout(timeout=5.0, read=30.0)
    httpx.Timeout(connect=5.0, read=10.0, write=10.0, pool=5.0)
    base = httpx.Timeout(5.0)
    httpx.Timeout(base)

    # 2. Unpacked *args / **kwargs may satisfy default or all four phases
    httpx.Timeout(*args)
    httpx.Timeout(**timeout_kwargs)
    httpx.Timeout(connect=5.0, **rest)

    # 3. Unproven variable passed as timeout= with connect=
    httpx.Timeout(default, connect=5.0)

    # 4. Expected error context
    with pytest.raises(ValueError):
        httpx.Timeout(pool=60.0)
    with pytest.raises(AssertionError):
        httpx.Timeout(httpx.Timeout(5.0), connect=10.0)


class CustomTimeout:
    def __init__(self, *, connect=None):
        self.connect = connect


class AppTimeout(httpx.Timeout):
    def __init__(self, *, connect=5.0):
        super().__init__(5.0, connect=connect)


def unrelated():
    CustomTimeout(connect=5.0)
    AppTimeout(connect=10.0)
    _ = {1} | {2}
    _ = frozenset({1}) & {1}
    _ = 1 << 2
