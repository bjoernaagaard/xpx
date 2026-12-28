from typing import Any

from plotly.graph_objs._figure import Figure

class _Templates:
    default: str

templates: _Templates

def from_json(value: str, *args: Any, **kwargs: Any) -> Figure: ...
