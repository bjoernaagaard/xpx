"""Sample fixtures for `aiohttp/client-session-in-loop`."""

import aiohttp
from aiohttp import ClientSession


async def fetch_for_loop(urls):
    for url in urls:
        async with aiohttp.ClientSession() as session:  # xpd: client-session-in-loop
            async with session.get(url) as response:
                await response.read()


async def fetch_while_loop(queue):
    while queue:
        url = queue.pop()
        async with ClientSession() as session:  # xpd: client-session-in-loop
            async with session.get(url) as response:
                await response.read()


async def fetch_async_for(stream):
    async for url in stream:
        async with aiohttp.ClientSession(raise_for_status=True) as session:  # xpd: client-session-in-loop
            async with session.get(url) as response:
                await response.read()


async def fetch_comprehension(urls):
    return [
        await aiohttp.ClientSession().get(url)  # xpd: client-session-in-loop
        for url in urls
    ]


async def fetch_outer_host_inner_paths(hosts, paths):
    for host in hosts:
        for path in paths:
            async with aiohttp.ClientSession(base_url=host) as session:  # xpd: client-session-in-loop
                async with session.get(path) as response:
                    await response.read()


async def shared_session_around_loop(urls):
    async with aiohttp.ClientSession() as session:
        for url in urls:
            async with session.get(url) as response:
                await response.read()


async def nested_coroutine_in_loop(urls):
    workers = []
    for url in urls:
        async def worker(target=url):
            async with aiohttp.ClientSession() as session:
                async with session.get(target) as response:
                    return await response.read()

        workers.append(worker)
    return workers


async def isolated_per_iteration_sessions(users, connector, proxy):
    for user in users:
        async with aiohttp.ClientSession(connector=connector) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(connector_owner=False) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(proxy=proxy) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(auth=user.auth) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(cookies=user.cookies) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(cookie_jar=aiohttp.DummyCookieJar()) as session:
            await session.get(user.url)
        async with aiohttp.ClientSession(base_url=user.host) as session:
            await session.get("/status")
        headers = {"Authorization": user.token}
        async with aiohttp.ClientSession(headers=headers) as session:
            await session.get(user.url)
