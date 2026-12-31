import asyncio
import asyncio as aio
from asyncio import gather
from asyncio.tasks import gather as tasks_gather


async def launch(tasks):
    asyncio.gather(*tasks)  # xpd: unawaited-gather
    await asyncio.sleep(0)


async def aliased(a, b):
    aio.gather(a, b)  # xpd: unawaited-gather
    gather(a, b, return_exceptions=True)  # xpd: unawaited-gather
    tasks_gather(a, b)  # xpd: unawaited-gather


async def good(tasks, client):
    await asyncio.gather(*tasks)
    await gather(*tasks)
    fut = asyncio.gather(*tasks)
    await asyncio.wait_for(asyncio.gather(*tasks), timeout=1.0)
    client.gather(*tasks)
    return asyncio.gather(*tasks), fut
