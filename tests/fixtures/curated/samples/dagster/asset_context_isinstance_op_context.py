from typing import Any

import dagster as dg
from dagster import (
    AssetExecutionContext,
    OpExecutionContext,
    asset,
    build_asset_context,
    build_op_context,
    op,
)


@asset
def daily_metrics(context: AssetExecutionContext) -> None:
    if isinstance(context, OpExecutionContext):  # xpd: asset-context-isinstance-op-context
        context.log.info("never runs")


def inspect_ctx(ctx: dg.AssetExecutionContext) -> bool:
    return isinstance(ctx, dg.OpExecutionContext)  # xpd: asset-context-isinstance-op-context


def test_helper() -> bool:
    ctx = build_asset_context()
    return isinstance(ctx, OpExecutionContext)  # xpd: asset-context-isinstance-op-context


def from_active_context() -> bool:
    ctx = AssetExecutionContext.get()
    return isinstance(ctx, OpExecutionContext)  # xpd: asset-context-isinstance-op-context


# Negative controls: recommended unions, untyped/union/Any/op annotations, rebinding, unrelated checks.
def shared_tuple(context: AssetExecutionContext) -> bool:
    return isinstance(context, (OpExecutionContext, AssetExecutionContext))


def shared_pep604(context: AssetExecutionContext) -> bool:
    return isinstance(context, OpExecutionContext | AssetExecutionContext)


@asset
def untyped_asset(context) -> bool:
    return isinstance(context, OpExecutionContext)


def union_param(ctx: OpExecutionContext | AssetExecutionContext) -> bool:
    return isinstance(ctx, OpExecutionContext)


def optional_param(ctx: AssetExecutionContext | None) -> bool:
    return isinstance(ctx, OpExecutionContext)


def any_param(ctx: Any) -> bool:
    return isinstance(ctx, OpExecutionContext)


@op
def my_op(context: OpExecutionContext) -> bool:
    return isinstance(context, OpExecutionContext)


def rebound_later(context: AssetExecutionContext) -> bool:
    flag = isinstance(context, OpExecutionContext)
    context = build_op_context()
    return flag


def unrelated_checks(value: object) -> bool:
    return isinstance(value, set)
