import dataclasses
import sys


@dataclasses.dataclass
class Settings:
    retries: int = 0

    def __post_init__(self) -> None:
        for name in self.__annotations__:  # xpd: instance-annotations-access
            print(name, getattr(self, name))

    def field_names(self) -> list[str]:
        return list(getattr(self, "__annotations__", {}))  # xpd: instance-annotations-access

    def is_annotated(self) -> bool:
        return hasattr(self, "__annotations__")  # xpd: instance-annotations-access

    def closure_reader(self) -> list[str]:
        def inner() -> list[str]:
            return list(self.__annotations__)  # xpd: instance-annotations-access

        return inner()

    def safe_class_access(self) -> list[str]:
        return list(type(self).__annotations__)

    def safe_dunder_class_access(self) -> list[str]:
        return list(self.__class__.__annotations__)

    def guarded_reader(self) -> dict[str, object]:
        if sys.version_info < (3, 14):
            return dict(self.__annotations__)
        return dict(type(self).__annotations__)

    @classmethod
    def class_reader(cls) -> list[str]:
        return list(cls.__annotations__)

    @staticmethod
    def static_reader(self: type) -> list[str]:
        return list(self.__annotations__)


class ExplicitAnnotations:
    __annotations__ = {"retries": int}

    def field_names(self) -> list[str]:
        return list(self.__annotations__)


class DescriptorAnnotations:
    @property
    def __annotations__(self) -> dict[str, object]:
        return {"retries": int}

    def field_names(self) -> list[str]:
        return list(self.__annotations__)


class InstanceStoredAnnotations:
    def __init__(self) -> None:
        self.__annotations__ = {"retries": int}

    def field_names(self) -> list[str]:
        return list(self.__annotations__)


class DynamicGetAttr:
    def __getattr__(self, name: str) -> object:
        return {}

    def field_names(self) -> list[str]:
        return list(self.__annotations__)


class CustomMeta(type):
    def field_names(self) -> list[str]:
        return list(self.__annotations__)
