import httpx
from httpx import AsyncClient as AC


def fetch_pages(url: str, pages: list[int]) -> None:
    for page in pages:
        with httpx.Client(timeout=5.0) as client:  # xpd: client-in-loop
            client.get(url, params={"page": page})


async def upload_rows(url: str, rows: list[dict[str, int]]) -> None:
    for row in rows:
        async with AC() as client:  # xpd: client-in-loop
            await client.post(url, json=row)


def bypass_outer_client(url: str, pages: list[int]) -> None:
    with httpx.Client(timeout=5.0) as client:
        client.get(url, timeout=5.0)
        for page in pages:
            httpx.get(url, params={"page": page}, timeout=5.0)  # xpd: client-in-loop
            client.get(url, params={"page": page})
            httpx.get(url, trust_env=False, timeout=5.0)


def separate_servers(urls: list[str]) -> None:
    for url in urls:
        with httpx.Client(base_url=url) as client:
            client.get("/status")
        httpx.get(url, timeout=5.0)
