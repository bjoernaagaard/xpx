from fastapi import APIRouter, FastAPI
from fastapi.datastructures import Default
from fastapi.encoders import jsonable_encoder
from fastapi.responses import HTMLResponse, JSONResponse
from pydantic import BaseModel
from starlette.responses import JSONResponse as Json


class PublicItem(BaseModel):
    name: str


app = FastAPI()
router = APIRouter(default_response_class=Default(Json))
item = {"name": "book", "secret": "internal"}


@app.get("/item", response_model=PublicItem)
def get_item():
    return JSONResponse(  # xpd: json-response-jsonable-encoder
        content=jsonable_encoder(item)
    )


@router.api_route("/items", methods=["GET"])
def list_items() -> JSONResponse:
    return Json(jsonable_encoder(obj=[item]))  # xpd: json-response-jsonable-encoder


@app.get("/public", response_model=PublicItem)
def public():
    return item


@app.post("/created")
def created():
    return JSONResponse(content=jsonable_encoder(item), status_code=201)


@app.get("/filtered")
def filtered():
    return JSONResponse(jsonable_encoder(item, exclude={"secret"}))


@app.get("/html", response_class=HTMLResponse)
def html_or_json():
    return JSONResponse(jsonable_encoder(item))


@app.exception_handler(ValueError)
def error_handler(request, exc):
    return JSONResponse(jsonable_encoder({"detail": str(exc)}))


@app.get("/indirect")
def indirect():
    data = jsonable_encoder(item)
    data.pop("secret")
    return JSONResponse(content=data)


@app.get("/bare")
def bare():
    return jsonable_encoder(item)
