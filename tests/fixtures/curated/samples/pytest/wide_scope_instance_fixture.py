import pytest
import pytest as pt
from pytest import fixture as fx


class Base:
    @pt.fixture(scope="class")  # xpd: wide-scope-instance-fixture
    def state(self):
        self.token = 7
        return 7


class TestDatasets:
    @pytest.fixture(scope="module", autouse=True)  # xpd: wide-scope-instance-fixture
    def download_all(self):
        return True

    @fx(scope="package")  # xpd: wide-scope-instance-fixture
    def shared_pkg(self):
        return 1

    @pytest.fixture(scope="session")  # xpd: wide-scope-instance-fixture
    def shared_session(self):
        return 2


# Negative cases: top-level, nested, function/omitted/dynamic scope, descriptors, unpacking.
@pytest.fixture(scope="session")
def top_level_fixture():
    return 1


SCOPE = "class"
OPTS = {"autouse": True}


def get_scope(fixture_name, config):
    return "module"


def transparent(fn):
    return fn


class TestControls:
    @pytest.fixture
    def bare(self):
        return 1

    @pytest.fixture()
    def default_scope(self):
        return 1

    @pytest.fixture(scope="function")
    def explicit_function(self):
        return 1

    @pytest.fixture(scope=SCOPE)
    def variable_scope(self):
        return 1

    @pytest.fixture(scope=get_scope)
    def dynamic_scope(self):
        return 1

    @pytest.fixture(scope="class", **OPTS)
    def unpacked_kwargs(self):
        return 1

    @pytest.fixture("class")
    def positional_scope(self):
        return 1

    @pytest.fixture(scope="class")
    @classmethod
    def class_method_fixture(cls):
        return 1

    @pytest.fixture(scope="module")
    @staticmethod
    def static_method_fixture():
        return 1

    @classmethod
    @pytest.fixture(scope="class")
    def reversed_classmethod(cls):
        return 1

    @staticmethod
    @pytest.fixture(scope="module")
    def reversed_staticmethod():
        return 1

    @transparent
    @pytest.fixture(scope="class")
    def wrapped_outer(self):
        return 1

    @pytest.fixture(scope="class")
    @transparent
    def wrapped_inner(self):
        return 1

    def helper(self):
        @pytest.fixture(scope="class")
        def nested(self):
            return 1

        return nested
