import dagster as dg
from dagster import AssetOut, asset, asset_check, multi_asset, multi_asset_check


@asset(compute_kind="duckdb")  # xpd: deprecated-compute-kind
def my_table() -> int:
    return 1


@dg.asset(compute_kind="scikit-learn")  # xpd: deprecated-compute-kind
def model() -> int:
    return 1


@multi_asset(outs={"m1": AssetOut()}, compute_kind="python")  # xpd: deprecated-compute-kind
def my_tables() -> int:
    return 1


@asset(compute_kind="C++")  # xpd: deprecated-compute-kind
def native_ext() -> int:
    return 1


# Negative controls: modern API, no-ops, and excluded Dagster decorators.
@asset(kinds={"duckdb"})
def modern_table() -> int:
    return 1


@multi_asset(outs={"m1": AssetOut(kinds={"python"})})
def modern_tables() -> int:
    return 1


@asset(compute_kind=None)
def noop_kind() -> int:
    return 1


@asset_check(asset=my_table, compute_kind="sql")
def check_my_table() -> bool:
    return True


@multi_asset_check(specs=[], compute_kind="sql")
def check_multi_tables() -> bool:
    return True
