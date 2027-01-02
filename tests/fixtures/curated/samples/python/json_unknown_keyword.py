import io
import json
from json import dumps, loads


class CustomEncoder(json.JSONEncoder):
    def __init__(self, extra: str | None = None, **kwargs: object) -> None:
        super().__init__(**kwargs)
        self.extra = extra


def check_json_calls(text: str, opts: dict[str, object]) -> None:
    json.loads(text, encoding="utf-8")  # xpd: json-unknown-keyword
    json.load(io.StringIO(text), encoding="utf-8")  # xpd: json-unknown-keyword
    json.dumps(text, ensure_ascii=False, encoding="utf-8")  # xpd: json-unknown-keyword
    json.dump(text, io.StringIO(), use_decimal=True)  # xpd: json-unknown-keyword
    loads(text, use_decimal=True)  # xpd: json-unknown-keyword
    dumps(text, encoding="utf-8")  # xpd: json-unknown-keyword

    # Valid arguments and guarded cases must stay silent.
    json.loads(text)
    json.loads(s=text, strict=False, array_hook=tuple)
    json.load(fp=io.StringIO(text), strict=False)
    json.dumps(obj=text, ensure_ascii=False, sort_keys=True)
    json.dump(obj=text, fp=io.StringIO(), indent=2)
    json.dumps(text, cls=CustomEncoder, extra="ok")
    json.loads(text, **opts)
    json.loads(text, encoding="utf-8", **opts)
    json.load(open("data.json", encoding="utf-8"))
