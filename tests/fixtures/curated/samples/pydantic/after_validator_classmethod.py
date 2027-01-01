import pydantic as pd
from pydantic import BaseModel, field_validator, model_validator as validate


class ExplicitAfter(BaseModel):
    n: int

    @validate(mode="after")
    @classmethod  # xpd: after-validator-classmethod
    def check(cls, value):
        value.n += 1
        return value


class ModuleAliasAfter(pd.BaseModel):
    n: int

    @pd.model_validator(mode="after")
    @classmethod  # xpd: after-validator-classmethod
    def check(cls, value):
        value.n += 1
        return value


class ValidControls(BaseModel):
    n: int

    @validate(mode="after")
    def check(self):
        self.n += 1
        return self

    @validate(mode="before")
    @classmethod
    def prepare(cls, value):
        return value

    @validate(mode="wrap")
    @classmethod
    def wrap_check(cls, value, handler):
        return handler(value)

    @validate(mode="after")
    def implicit_cls(cls, value):
        return value

    @classmethod
    @validate(mode="after")
    def reversed_order(cls, value):
        return value

    @field_validator("n", mode="after")
    @classmethod
    def check_field(cls, value):
        return value
