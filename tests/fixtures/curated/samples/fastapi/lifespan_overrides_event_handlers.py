from contextlib import asynccontextmanager

import fastapi as fa
from fastapi import APIRouter, FastAPI
from fastapi.applications import FastAPI as ApplicationsFastAPI


def init_db():
    pass


def close_db():
    pass


@asynccontextmanager
async def app_lifespan(_app: FastAPI):
    yield


# Positive cases
app1 = FastAPI(lifespan=app_lifespan, on_startup=[init_db])  # xpd: lifespan-overrides-event-handlers
app2 = FastAPI(lifespan=app_lifespan, on_shutdown=[close_db])  # xpd: lifespan-overrides-event-handlers
app3 = FastAPI(
    lifespan=app_lifespan,
    on_startup=[init_db],  # xpd: lifespan-overrides-event-handlers
    on_shutdown=[close_db],  # xpd: lifespan-overrides-event-handlers
)
app4 = fa.FastAPI(lifespan=app_lifespan, on_startup=(init_db,))  # xpd: lifespan-overrides-event-handlers
app5 = ApplicationsFastAPI(lifespan=app_lifespan, on_shutdown=[close_db])  # xpd: lifespan-overrides-event-handlers

# Negative controls: valid FastAPI configurations
app_only_ls = FastAPI(lifespan=app_lifespan)
app_none_ls = FastAPI(lifespan=None, on_startup=[init_db])
app_empty_hooks = FastAPI(lifespan=app_lifespan, on_startup=None, on_shutdown=[])
app_empty_tuple = FastAPI(lifespan=app_lifespan, on_startup=())

# Negative control: APIRouter (included router's on_startup still runs if parent FastAPI has no lifespan)
router = APIRouter(lifespan=app_lifespan, on_startup=[init_db])

# Negative controls: unrelated stdlib / user types in a file importing fastapi
s = {1, 2}
fs = frozenset({1, 2})
mask = 1 | 2


class OtherApp:
    def __init__(self, *, lifespan=None, on_startup=None):
        pass


other = OtherApp(lifespan=app_lifespan, on_startup=[init_db])


# Negative control: same-module subclass override
class CustomFastAPI(FastAPI):
    def __init__(self, **kwargs):
        super().__init__(**kwargs)


custom = CustomFastAPI(lifespan=app_lifespan, on_startup=[init_db])
