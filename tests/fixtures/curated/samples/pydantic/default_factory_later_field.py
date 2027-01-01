from pydantic import BaseModel, Field


class Item(BaseModel):
    slug: str = Field(default_factory=lambda data: data["name"])  # xpd: default-factory-later-field
    name: str


class Earlier(BaseModel):
    name: str = Field(alias="APIName")
    slug: str = Field(default_factory=lambda data: data["name"])


class Base(BaseModel):
    name: str


class Child(Base):
    slug: str = Field(default_factory=lambda data: data["name"])
    name: str
