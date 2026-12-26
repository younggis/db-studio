"""Run against a local Spatial Harness zip. Requires Python 3.10+ and psutil."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import zipfile

import psutil


def measure(exe, source, count, work):
    env = dict(os.environ, TEMP=str(work), TMP=str(work), GIS_AGENT_DATA_DIR=str(work))
    for key in ("GIS_AGENT_API_KEY", "OPENAI_API_KEY", "DBSTUDIO_GDAL_BIN", "GDAL_DATA", "PROJ_DATA", "PROJ_LIB"):
        env.pop(key, None)
    start = time.perf_counter()
    with (work / "result.json").open("wb") as log:
        with subprocess.Popen([exe, "run", "--input", source, "--tool", "gis_calc_geometry",
                               "--approve-temp", "--json"], cwd=work, env=env, stdout=log) as p:
            proc = psutil.Process(p.pid)
            peak = 0
            while p.poll() is None:
                try:
                    peak = max(peak, proc.memory_info().rss)
                except psutil.NoSuchProcess:
                    break
                time.sleep(0.02)
    elapsed = time.perf_counter() - start
    result = json.loads((work / "result.json").read_bytes())
    if p.returncode or result["status"] != "completed":
        raise RuntimeError(result)
    output = result["outputs"][0]
    path = Path(output["path"])
    if output["featureCount"] != count or not path.resolve().is_relative_to(work):
        raise RuntimeError(output)
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    print(json.dumps(dict(features=count, seconds=round(elapsed, 3),
                          sampledPeakMiB=round(peak / 1048576, 1), sha256=digest.hexdigest())), flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("package", type=Path)
    parser.add_argument("--rows", type=int, default=1_000_000)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        with zipfile.ZipFile(args.package) as archive:
            archive.extractall(work)
        exe, = work.glob("*/spatial-harness.exe")
        source = work / "points.geojson"
        with source.open("w", encoding="ascii") as stream:
            stream.write('{"type":"FeatureCollection","features":[')
            for i in range(args.rows):
                if i:
                    stream.write(",")
                stream.write('{"type":"Feature","properties":{"id":%d},"geometry":{"type":"Point","coordinates":[%.6f,%.6f]}}'
                             % (i, 104 + i % 1000 / 10000, 30 + i // 1000 / 10000))
            stream.write("]}")
        measure(exe, source, args.rows, work)


if __name__ == "__main__":
    main()
