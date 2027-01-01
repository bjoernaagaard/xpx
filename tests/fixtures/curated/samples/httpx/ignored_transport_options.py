import ssl
import httpx
import pytest


def positives():
    t = httpx.HTTPTransport(retries=3)
    httpx.Client(transport=t, limits=httpx.Limits(max_connections=10))  # xpd: ignored-transport-options
    httpx.Client(transport=t, verify=ssl.create_default_context())  # xpd: ignored-transport-options
    httpx.Client(transport=httpx.HTTPTransport(retries=3), http2=True)  # xpd: ignored-transport-options
    httpx.AsyncClient(
        transport=httpx.AsyncHTTPTransport(retries=3),
        http1=False,  # xpd: ignored-transport-options
        cert="client.pem",  # xpd: ignored-transport-options
    )


def negatives(maybe_proxy, kwargs):
    # 1. transport=None uses default HTTPTransport; options ARE active
    httpx.Client(transport=None, verify=True, limits=httpx.Limits(max_connections=7))

    # 2. proxy= DOES pass verify/cert/http1/http2/limits to _init_proxy_transport
    t = httpx.HTTPTransport(retries=3)
    httpx.Client(transport=t, proxy="http://localhost:8080", limits=httpx.Limits(max_connections=7))
    httpx.Client(transport=t, proxy=maybe_proxy, http2=True)

    # 3. trust_env= IS retained on BaseClient even when transport= is set
    httpx.Client(transport=t, trust_env=False)

    # 4. cert=None is a no-op default; **kwargs may supply proxy=
    httpx.Client(transport=t, cert=None)
    httpx.Client(transport=t, **kwargs)

    # 5. Expected error context
    with pytest.raises(ImportError):
        httpx.Client(transport=t, http2=True)


def make_client(transport: httpx.BaseTransport | None = None) -> httpx.Client:
    return httpx.Client(transport=transport, limits=httpx.Limits(max_connections=7))


class CustomClient:
    def __init__(self, *, transport=None, limits=None, http2=False):
        pass


class SubClient(httpx.Client):
    def __init__(self, **kw):
        super().__init__(**kw)


def unrelated():
    t = httpx.HTTPTransport(retries=3)
    CustomClient(transport=object(), limits=5, http2=True)
    SubClient(transport=t, limits=httpx.Limits(max_connections=5))
