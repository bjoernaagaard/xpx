import ssl
import httpx
import pytest
import requests


def positives(cert_dir, cert_path):
    httpx.Client(verify="/etc/ssl/certs/ca-certificates.crt")  # xpd: deprecated-verify-str
    httpx.AsyncClient(verify="ca.pem")  # xpd: deprecated-verify-str
    httpx.HTTPTransport(verify="/etc/ssl/certs")  # xpd: deprecated-verify-str
    httpx.HTTPTransport("ca.pem")  # xpd: deprecated-verify-str
    httpx.AsyncHTTPTransport(verify=f"{cert_dir}/ca.pem")  # xpd: deprecated-verify-str
    httpx.create_ssl_context("ca.pem")  # xpd: deprecated-verify-str
    httpx.get("https://example.com", verify="ca.pem", timeout=5.0)  # xpd: deprecated-verify-str

    ca_bundle = "/etc/ssl/certs/ca-certificates.crt"
    httpx.Client(verify=ca_bundle)  # xpd: deprecated-verify-str
    httpx.Client(verify=str(cert_path))  # xpd: deprecated-verify-str


def make_client(verify=True):
    return httpx.Client(verify=verify)


def negatives():
    # 1. Valid non-string verify= values (verify=False is owned by Ruff S501)
    httpx.Client(verify=True)
    httpx.Client(verify=False)
    httpx.Client(verify=ssl.create_default_context(cafile="ca.pem"))
    httpx.Client(verify=ssl.create_default_context(capath="/etc/ssl/certs"))

    # 2. Expected warning context
    with pytest.warns(DeprecationWarning):
        httpx.Client(verify="ca.pem")


class CustomHTTP:
    def Client(self, *, verify=True):
        return verify


class SubClient(httpx.Client):
    def __init__(self, *, verify=True):
        super().__init__(
            verify=ssl.create_default_context(cafile=verify)
            if isinstance(verify, str)
            else verify
        )


def unrelated():
    requests.get("https://example.com", verify="/etc/ssl/certs/ca-certificates.crt")
    CustomHTTP().Client(verify="ca.pem")
    SubClient(verify="ca.pem")
    _ = {1} | {2}
    _ = frozenset({1}) & {1}
    _ = 0b1100 & 0b1010


def shadowed(Client, httpx):
    Client(verify="ca.pem")
    httpx.get("https://example.com", verify="ca.pem")
