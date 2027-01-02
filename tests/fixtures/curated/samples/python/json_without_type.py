import json


def parse_untyped_payload(raw_bytes: bytes):
    text = raw_bytes.decode("utf-8")
    return json.loads(text)  # xpd: json-without-type


def parse_typed_scalar(raw_bytes: bytes) -> float:
    text = raw_bytes.decode("utf-8")
    return json.loads(text)["price"]
