import httpx
import pytest


def positives():
    httpx.Client(mounts={"http": httpx.HTTPTransport(proxy="http://localhost:8030")})  # xpd: invalid-mount-key
    httpx.AsyncClient(mounts={"https": httpx.AsyncHTTPTransport(proxy="http://localhost:8031")})  # xpd: invalid-mount-key
    httpx.Client(
        mounts={
            "all": httpx.HTTPTransport(),  # xpd: invalid-mount-key
            "example.com": httpx.HTTPTransport(),  # xpd: invalid-mount-key
        }
    )


def negatives(key_var, base_mounts):
    # 1. Valid URLPattern mount keys (including empty catch-all string "")
    httpx.Client(mounts={"http://": httpx.HTTPTransport(proxy="http://localhost:8030")})
    httpx.Client(mounts={"https://": httpx.HTTPTransport(proxy="http://localhost:8031")})
    httpx.Client(mounts={"all://": httpx.HTTPTransport()})
    httpx.Client(mounts={"all://example.com": httpx.HTTPTransport()})
    httpx.Client(mounts={"": httpx.HTTPTransport()})

    # 2. Dynamic keys or dict unpacking
    httpx.Client(mounts={key_var: httpx.HTTPTransport()})
    httpx.Client(mounts={**base_mounts})

    # 3. Expected error context
    with pytest.raises(ValueError):
        httpx.Client(mounts={"http": httpx.HTTPTransport()})


class MyRouter:
    def __init__(self, *, mounts=None):
        self.mounts = mounts


class CustomClient(httpx.Client):
    def __init__(self, *, mounts=None):
        super().__init__()


def unrelated():
    MyRouter(mounts={"http": object()})
    CustomClient(mounts={"http": httpx.HTTPTransport()})
    _ = {1} | {2}
    _ = frozenset({1}) & {1}
    _ = 0x10 | 0x01


def shadowed(Client, httpx):
    Client(mounts={"http": object()})
    httpx.Client(mounts={"http": object()})
