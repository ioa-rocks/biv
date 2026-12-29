"""Rebuild world.bin with Python 3. Only needed when updating the map.

Source: Natural Earth v5.1.2, https://www.naturalearthdata.com/about/terms-of-use/
Public domain. The four input files are unmodified GeoJSON from the release.
"""
import io
import json
import math
import struct
import urllib.request
from pathlib import Path

BASE = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/v5.1.2/geojson"
out = io.BytesIO()
out.write(b"BIV1")


def features(layer):
    with urllib.request.urlopen(f"{BASE}/ne_{layer}.geojson", timeout=60) as response:
        return json.load(response)["features"]


def point(coords):
    lon, lat = coords
    x = lon / 360 + 0.5
    y = 0.5 - math.asinh(math.tan(math.radians(lat))) / (2 * math.pi)
    return struct.pack("<HH", round(x * 65535), round(min(1, max(0, y)) * 65535))


def paths(geometry):
    coords = geometry["coordinates"]
    kind = geometry["type"]
    if kind == "MultiPolygon":
        return [ring for polygon in coords for ring in polygon]
    if kind in ("Polygon", "MultiLineString"):
        return coords
    assert kind == "LineString"
    return [coords]


for layer in ("50m_land", "50m_lakes", "50m_admin_0_boundary_lines_land"):
    lines = [line for f in features(layer) for line in paths(f["geometry"])]
    out.write(struct.pack("<H", len(lines)))
    for line in lines:
        out.write(struct.pack("<H", len(line)))
        for xy in line:
            out.write(point(xy))

cities = features("10m_populated_places_simple")
cities.sort(key=lambda f: (f["properties"]["scalerank"], -f["properties"]["pop_max"]))
out.write(struct.pack("<H", len(cities)))
for f in cities:
    props = f["properties"]
    name = props["name"].encode("utf-8")
    out.write(point(f["geometry"]["coordinates"]))
    out.write(struct.pack("<BB", props["scalerank"], len(name)))
    out.write(name)

Path(__file__).with_name("world.bin").write_bytes(out.getvalue())
