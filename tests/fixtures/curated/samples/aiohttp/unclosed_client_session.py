import aiohttp


async def fetch(url):
    response = await aiohttp.ClientSession().get(url)  # xpd: unclosed-client-session
    return await response.read()


async def fetch_many(urls):
    session = aiohttp.ClientSession()  # xpd: unclosed-client-session
    for url in urls:
        async with session.get(url) as response:
            yield await response.read()


async def managed(url):
    async with aiohttp.ClientSession() as session:
        async with session.get(url) as response:
            return await response.read()
