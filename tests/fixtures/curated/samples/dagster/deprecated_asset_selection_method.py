import os

import dagster as dg
from dagster import AssetKey, AssetSelection

sel1 = AssetSelection.keys("a/b", AssetKey(["c", "d"]))  # xpd: deprecated-asset-selection-method
sel2 = dg.AssetSelection.keys(["ns", "orders"])  # xpd: deprecated-asset-selection-method

roots1 = AssetSelection.all().sources()  # xpd: deprecated-asset-selection-method

combined = AssetSelection.groups("etl") | AssetSelection.assets("x")
roots2 = combined.sources()  # xpd: deprecated-asset-selection-method

# Negative controls: modern API, unrelated dict/custom lookalikes, and invalid arities.
modern1 = AssetSelection.assets("a/b", AssetKey(["c", "d"]))
modern2 = AssetSelection.all().roots()

my_dict = {"a": 1}
dict_keys = my_dict.keys()
env_keys = os.environ.keys()


class Graph:
    def sources(self) -> list[str]:
        return []


graph_sources = Graph().sources()
bad_keys = AssetSelection.keys(asset_keys=["a"])
bad_sources = AssetSelection.all().sources(extra=1)
