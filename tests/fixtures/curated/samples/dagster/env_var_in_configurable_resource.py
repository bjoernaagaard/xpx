import os

import dagster as dg
from dagster import ConfigurableResource, Definitions, materialize
from dagster_msteams import MSTeamsResource


class ApiResource(ConfigurableResource):
    api_key: str
    port: int = 8080


class PlainClient:
    def __init__(self, key):
        self.key = key


defs = Definitions(
    resources={
        "api": ApiResource(
            api_key=os.environ["API_KEY"],  # xpd: env-var-in-configurable-resource
            port=int(os.environ["PORT"]),  # xpd: env-var-in-configurable-resource
        ),
        "teams": MSTeamsResource(
            hook_url=os.environ["TEAMS_WEBHOOK_URL"],  # xpd: env-var-in-configurable-resource
        ),
        "client": PlainClient(key=os.environ["KEY"]),
    }
)

materialize(
    [],
    resources={
        "io_manager": dg.FilesystemIOManager(
            base_dir=os.environ["DATA_DIR"],  # xpd: env-var-in-configurable-resource
        ),
    },
)


@dg.job(resource_defs={"api": ApiResource(api_key=dg.EnvVar("API_KEY"))})
def sync():
    pass


standalone = ApiResource(api_key=os.environ["API_KEY"])
