from datetime import timedelta

import dagster as dg
from dagster import (
    AssetOut,
    AssetSpec,
    FreshnessPolicy,
    LegacyFreshnessPolicy,
    apply_freshness_policy,
    asset,
    build_last_update_freshness_checks,
    build_sensor_for_freshness_checks,
    build_time_partition_freshness_checks,
    load_assets_from_current_module,
)
from dagster.deprecated import FreshnessPolicy as DeprecatedFreshnessPolicy


@asset
def orders() -> int:
    return 1


checks = build_last_update_freshness_checks(  # xpd: superseded-freshness-api
    assets=[orders], lower_bound_delta=timedelta(hours=1)
)
tp_checks = build_time_partition_freshness_checks(  # xpd: superseded-freshness-api
    assets=[orders], deadline_cron="0 9 * * *"
)
sensor = build_sensor_for_freshness_checks(freshness_checks=checks)  # xpd: superseded-freshness-api

policy = LegacyFreshnessPolicy(maximum_lag_minutes=60)  # xpd: superseded-freshness-api
dep_policy = DeprecatedFreshnessPolicy(maximum_lag_minutes=30)  # xpd: superseded-freshness-api


@asset(legacy_freshness_policy=policy)  # xpd: superseded-freshness-api
def legacy_orders() -> int:
    return 1


# Inline constructor emits a single diagnostic on legacy_freshness_policy= (no duplicate on nested constructor).
@asset(legacy_freshness_policy=LegacyFreshnessPolicy(maximum_lag_minutes=60))  # xpd: superseded-freshness-api
def inline_legacy_orders() -> int:
    return 1


out = AssetOut(legacy_freshness_policy=policy)  # xpd: superseded-freshness-api
loaded = load_assets_from_current_module(legacy_freshness_policy=policy)  # xpd: superseded-freshness-api


# Negative controls: GA FreshnessPolicy, explicit None, and non-call uses.
@asset(freshness_policy=FreshnessPolicy.time_window(fail_window=timedelta(hours=1)))
def modern_orders() -> int:
    return 1


modern_spec = AssetSpec(
    "modern_orders",
    freshness_policy=FreshnessPolicy.cron(
        deadline_cron="0 9 * * *",
        lower_bound_delta=timedelta(hours=1),
    ),
)
updated_spec = apply_freshness_policy(
    modern_spec,
    FreshnessPolicy.time_window(fail_window=timedelta(hours=2)),
)


@asset(legacy_freshness_policy=None)
def compat_orders() -> int:
    return 1


def is_legacy(x: LegacyFreshnessPolicy) -> bool:
    return isinstance(x, LegacyFreshnessPolicy)


_ = dg.AssetSpec("clean")
