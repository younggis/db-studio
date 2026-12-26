"""Offline smoke test for the trusted local Windows Web bundle. Requires Playwright and Edge."""
import json
import os
import re
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import zipfile

from playwright.sync_api import sync_playwright


def verify(browser, home, url):
    page = browser.new_page(viewport={"width": 1440, "height": 950})
    page.set_default_timeout(15000)
    page.route(re.compile(r"^https?://(?!127\.0\.0\.1:)"), lambda r: r.abort())
    page.on("pageerror", lambda e: print(ascii(str(e)[:160])))
    page.goto(url, wait_until="domcontentloaded")
    dialog = page.get_by_role("dialog")
    dialog.locator("input[type=file]").set_input_files(home / "examples/point.geojson")

    def button(label):
        return dialog.get_by_role("button", name=label, exact=True)

    button("添加步骤").click()
    button("创建任务").click()
    button("批准执行").click()
    button("预览图层").first.wait_for()
    button("批准执行").click()
    button("下载结果").nth(1).wait_for()
    button("预览图层").first.click()
    dialog.locator("svg[aria-label='图层样本叠加图']").wait_for()
    button("预览图层").nth(1).click()
    dialog.get_by_role("checkbox", name="T2 几何指标").wait_for()
    dialog.get_by_role("checkbox", name="T1 缓冲区").uncheck()
    dialog.locator("svg[aria-label='图层样本叠加图'] g[cursor=pointer]").first.click()
    dialog.locator('tbody button[aria-pressed=true]').wait_for()
    svg = dialog.locator("svg[aria-label='图层样本叠加图']")
    svg.scroll_into_view_if_needed()
    rect = svg.bounding_box()
    page.keyboard.down("Shift")
    page.mouse.move(rect["x"] + 2, rect["y"] + 2)
    page.mouse.down()
    page.mouse.move(rect["x"] + rect["width"] - 2, rect["y"] + rect["height"] - 2, steps=5)
    page.mouse.up()
    page.keyboard.up("Shift")
    button("清除框选 · 1").click()
    dialog.locator('input[type=color]').last.fill("#13579b")
    button("T2 几何指标置顶").click()
    button("T1 缓冲区移除").click()
    assert dialog.locator("input[type=color]").count() == 1
    button("复用步骤").click()
    with page.expect_download() as plan:
        button("导出 CLI 模板").click()
    template = plan.value.path()
    data = json.loads(template.read_text(encoding="utf8"))
    assert [s["toolName"] for s in data["steps"]] == ["gis_buffer", "gis_calc_geometry"]
    assert data["steps"][0]["args"]["distanceMeters"] == 500
    assert "point.geojson" not in str(data)
    cli = subprocess.run([home / "spatial-harness.exe", "run", "--input", "examples/point.geojson",
                          "--template", template, "--json"], env=env, cwd=home,
                         stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
    assert cli.returncode == 3, (cli.stdout, cli.stderr)
    button("放大").click()
    dialog.get_by_role("button",name=re.compile(r"全\s*图")).click()
    if len(sys.argv) > 2:
        dialog.screenshot(path=sys.argv[2])
    for i in range(2):
        with page.expect_download() as result:
            button("下载结果").nth(i).click()
        file = result.value.path()
        if i == 0:
            db = sqlite3.connect(file)
            try:
                assert db.execute("SELECT srs_id FROM gpkg_geometry_columns").fetchone()[0] == 4326
            finally:
                db.close()
        else:
            feature = json.loads(file.read_bytes())["features"][0]
            assert feature["properties"]["area_m2"] > 0
    page.reload(wait_until="domcontentloaded")
    button("删除任务").click()
    with page.expect_response(lambda r: r.url.endswith("/remove")) as response:
        page.locator(".ant-popconfirm .ant-btn-primary").click()
    assert response.value.status == 200
    button("删除任务").wait_for(state="hidden")
    assert not list((home.parent / "profile/web-runtime/jobs").glob("*/*.gpkg"))
    dialog.get_by_label("上传 GeoJSON").set_input_files(home / "examples/point.geojson")
    dialog.locator(".ant-select").filter(has_text="缓冲区").first.click()
    page.locator(".ant-select-item-option").filter(has_text="裁剪").first.click()
    mask = home / "polygon.geojson"
    mask.write_text(json.dumps({"type": "FeatureCollection", "features": [{
        "type": "Feature", "properties": {}, "geometry": {"type": "Polygon",
        "coordinates": [[[103,30],[105,30],[105,31],[103,31],[103,30]]]}}]}), encoding="utf8")
    dialog.get_by_label("辅助 GeoJSON").set_input_files(mask)
    button("创建任务").click()
    dialog.get_by_text("辅助图层 · polygon.geojson").wait_for()
    button("批准执行").click()
    with page.expect_download() as clipped:
        button("下载结果").first.click()
    features = json.loads(clipped.value.path().read_bytes())["features"]
    assert len(features) == 1 and features[0]["geometry"]["coordinates"] == [104.1,30.6]
    assert not list((home.parent / "profile/web-runtime").glob("*.geojson"))
    page.close()
    print("PASS: portable launch, two approvals, layer overlay, selection, CLI template approval gate, both downloads, reload, cleanup and two-input clip")


with tempfile.TemporaryDirectory(prefix="spatial harness ") as tmp:
    root = Path(tmp)
    with zipfile.ZipFile(sys.argv[1]) as archive:
        archive.extractall(root)
    home = next(root.glob("*/spatial-harness.exe")).parent
    env = {k: v for k, v in os.environ.items() if k.upper() in {"SYSTEMROOT", "WINDIR", "SYSTEMDRIVE", "COMSPEC"}}
    env.update(GIS_AGENT_DATA_DIR=str(root / "profile"), TEMP=tmp, TMP=tmp, USERPROFILE=tmp,
               PATH=str(Path(os.environ["SystemRoot"]) / "System32"))
    server = subprocess.Popen([home / "server/node.exe", home / "server/launch.mjs", "--no-browser"],
                              cwd=home, stdout=subprocess.PIPE, env=env)
    try:
        url = server.stdout.readline().decode().strip().split()[-1]
        assert url.startswith("http://127.0.0.1:")
        with sync_playwright() as pw:
            browser = pw.chromium.launch(channel="msedge", headless=True)
            try:
                verify(browser, home, url)
            finally:
                browser.close()
    finally:
        server.terminate()
        server.wait(timeout=5)
