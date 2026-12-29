from typing import Any

from sklearn import calibration, compose, ensemble, linear_model, model_selection, pipeline, preprocessing, svm, tree

__all__ = ["calibration", "compose", "ensemble", "linear_model", "model_selection", "pipeline", "preprocessing", "svm", "tree", "set_config", "config_context"]

def set_config(**kwargs: Any) -> None: ...
def config_context(**kwargs: Any) -> Any: ...
