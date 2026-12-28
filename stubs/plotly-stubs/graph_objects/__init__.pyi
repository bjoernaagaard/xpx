from typing import Any

from plotly.graph_objs._figure import Figure

__all__ = ["Barpolar", "Figure", "Indicator", "Pie", "Scatter"]

class Scatter:
    def __init__(self, *args: Any, **kwargs: Any) -> None: ...

class Barpolar:
    def __init__(self, *args: Any, **kwargs: Any) -> None: ...

class Indicator:
    def __init__(self, *args: Any, **kwargs: Any) -> None: ...

class Pie:
    def __init__(self, *args: Any, **kwargs: Any) -> None: ...
