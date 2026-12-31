import asyncio
from asyncio import run as run_coro


async def handle(client):
    await asyncio.sleep(0)
    return asyncio.run(client.fetch(), debug=True)  # xpd: run-in-async


async def handle_alias(coro, factory):
    return run_coro(main=coro, loop_factory=factory)  # xpd: run-in-async


async def handle_awaited_run(client):
    return await asyncio.run(client.fetch())  # xpd: run-in-async


def sync_main(client):
    return asyncio.run(client.fetch())


async def sync_wrappers(client):
    def worker():
        return asyncio.run(client.fetch())

    await asyncio.to_thread(asyncio.run, client.fetch())
    await asyncio.to_thread(worker)
    await asyncio.to_thread(lambda: asyncio.run(client.fetch()))
    return await client.fetch()
