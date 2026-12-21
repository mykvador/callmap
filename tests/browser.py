import argparse
import json
import shutil
import subprocess
import tempfile
from contextlib import ExitStack, contextmanager
from http.client import HTTPConnection
from urllib.parse import urlparse
from pathlib import Path

from playwright.sync_api import expect, sync_playwright


@contextmanager
def serve(binary, root):
    args = [binary, "open", root, "--watch", "--port", "0", "--no-browser"]
    process = subprocess.Popen(args, stderr=subprocess.PIPE, text=True, encoding="utf8")
    try:
        for line in process.stderr:
            if line.startswith("serving on "):
                yield line.split()[2].rstrip(",")
                return
            print(line, end="")
        raise RuntimeError("callmap exited before serving")
    finally:
        process.terminate()
        process.wait()


def check_path_export(page, live):
    export = page.get_by_role("button", name="Export interactive HTML")
    dialog = page.get_by_role("dialog", name="Export an interactive path")
    export.click()
    expect(dialog).to_be_visible()
    page.keyboard.press("Escape")
    expect(dialog).not_to_be_visible()
    for source in (False, True):
        export.click()
        excerpts = dialog.get_by_label("Include source excerpts")
        expect(excerpts).not_to_be_checked()
        if source:
            excerpts.check()
        with page.expect_download() as event:
            dialog.get_by_role("button", name="Download HTML").click()
        report = event.value
        assert report.suggested_filename == "callmap-main-on_event.html"
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "path.html"
            report.save_as(target)
            text = target.read_text(encoding="utf8")
            assert ("register_handler(on_event)" in text) == source
            assert "http://127.0.0.1" not in text and tmp not in text
            with page.context.browser.new_context(offline=True) as offline:
                viewer = offline.new_page()
                errors = []
                viewer.on("pageerror", lambda e: errors.append(str(e)))
                viewer.on("request", lambda r: errors.append(r.url) if r.url.startswith("http") else None)
                viewer.goto(target.as_uri())
                expect(viewer.locator("#position")).to_have_text("1 / 5")
                expect(viewer.locator("article:visible h2")).to_have_text("main")
                expect(viewer.locator("nav a.proof")).to_have_count(2)
                expect(viewer.locator("pre")).to_have_count(5 if source else 0)
                viewer.keyboard.press("j")
                expect(viewer.locator("article:visible h2")).to_have_text("dispatch")
                viewer.locator("nav .proof").last.click()
                expect(viewer.locator("#position")).to_have_text("4 / 5")
                if source:
                    expect(viewer.locator(".at:visible")).to_contain_text("register_handler(on_event)")
                    if live:
                        expect(viewer.locator("pre:visible")).to_contain_text("<b data-test>sample</b>")
                        expect(viewer.locator("[data-test]")).to_have_count(0)
                viewer.reload()
                expect(viewer.locator("#position")).to_have_text("4 / 5")
                viewer.get_by_role("button", name="Next").click()
                expect(viewer.locator("article:visible h2")).to_have_text("on_event")
                viewer.get_by_role("button", name="Replay").click()
                expect(viewer.locator("#position")).to_have_text("1 / 5")
                viewer.keyboard.press("Escape")
                expect(viewer.get_by_role("button", name="Play")).to_be_visible()
                viewer.set_viewport_size({"width": 375, "height": 812})
                assert viewer.evaluate("document.documentElement.scrollWidth <= innerWidth")
                viewer.emulate_media(media="print")
                expect(viewer.locator("article:visible")).to_have_count(5)
                assert not errors, errors


def choose(page, target, name):
    page.locator("#" + target).fill(name)
    expect(page.locator("#" + target + "-hit-0")).to_be_visible()
    page.locator("#" + target).press("Enter")


def check_routes(page, url):
    page.goto(url + "#/")
    if url.startswith("http"):
        script = page.locator('script[type="module"]').get_attribute("src")
        assert script.startswith("static/") and script.endswith("/js/main.js")
        cached = page.request.get(url + script)
        assert cached.ok and "immutable" in cached.headers["cache-control"]
        assert "immutable" not in page.request.get(url).headers["cache-control"]
        assert page.request.get(url + "api/status").headers["cache-control"] == "no-store"
        assert page.request.get(url + script.replace("static/", "static/missing/")).status == 404
    panel = page.locator(".examples")
    expect(panel).to_contain_text("device.refs")
    expect(page.locator(".row.at")).to_contain_text("dev->refs++")
    panel.get_by_text("Callback", exact=True).click()
    panel.locator(".open-example").click()
    expect(page.locator(".journey .hop")).to_have_count(3)
    expect(page.locator(".frame-number")).to_have_text("1 / 5")
    page.get_by_role("button", name="Compare paths", exact=True).click()
    expect(page.locator(".only-path")).to_have_text("Only path found")
    page.keyboard.press("j")
    expect(page.locator(".frame-title")).to_have_text("dispatch")
    page.locator(".frame-next").click()
    expect(page.locator(".via button")).to_have_count(2)
    expect(page.locator(".row.at")).to_contain_text("handler = fn")
    page.keyboard.press("j")
    expect(page.locator(".row.at")).to_contain_text("register_handler(on_event)")
    assert "proof=2" in page.url
    page.reload()
    expect(page.locator(".row.at")).to_contain_text("register_handler(on_event)")
    page.keyboard.press("k")
    expect(page.locator(".frame-number")).to_have_text("3 / 5")
    page.get_by_title("Play path", exact=True).click()
    expect(page.get_by_title("Pause path", exact=True)).to_be_visible()
    page.keyboard.press("Escape")
    expect(page.get_by_title("Play path", exact=True)).to_be_visible()
    page.locator(".via button").last.click()
    page.locator(".frame-play").click()
    expect(page.get_by_title("Replay path")).to_be_visible(timeout=8000)
    expect(page.locator(".frame-title")).to_have_text("on_event")
    page.locator(".journey .inspect").nth(1).click()
    path = page.url
    page.keyboard.press("b")
    expect(page.locator(".save-path")).to_have_attribute("aria-pressed", "true")
    with page.expect_download() as event:
        page.get_by_title("Download path as Markdown").click()
    report = event.value.path().read_text(encoding="utf8")
    assert "may call" in report and "on_event" in report and "handler" in report
    check_path_export(page, url.startswith("http"))
    page.locator(".journey .explore").nth(1).click()
    expect(page.locator(".vertex.root .node-name")).to_have_text("dispatch")
    expect(page.locator(".playback")).to_have_count(0)
    page.reload()
    page.locator(".resume-path").click()
    expect(page).to_have_url(path)
    expect(page.locator(".inspect[aria-current=true] b")).to_have_text("dispatch")
    page.keyboard.press("b")
    expect(page.locator("#saved b")).to_have_count(0)

    page.locator("#trace").click()
    choose(page, "endpoint-0", "main")
    choose(page, "endpoint-1", "device->refs")
    page.get_by_label("Access type").select_option("write")
    page.get_by_role("button", name="Add stop").click()
    choose(page, "via", "dispatch")
    page.get_by_role("button", name="Trace path", exact=True).click()
    expect(page.locator(".journey")).to_contain_text("No path through")
    page.get_by_role("button", name="Remove dispatch").click()
    page.get_by_role("button", name="Add stop").click()
    choose(page, "via", "device_open")
    page.get_by_role("button", name="Trace path", exact=True).click()
    expect(page.locator(".stop-label")).to_have_text("Via 1")
    assert "via=" in page.url
    page.reload()
    expect(page.locator(".stops b")).to_have_text("device_open")
    page.locator(".hop:has(.certainty) .inspect").click()
    expect(page.locator(".row.at")).to_contain_text("dev->refs++")
    page.locator(".hop .explore").last.click()
    page.locator(".map-impact").click()
    expect(page.locator(".metrics strong").first).to_have_text("1")
    page.get_by_label("Access type").select_option("read-only")
    expect(page.locator(".metrics strong").first).to_have_text("0")
    page.get_by_label("Access type").select_option("update")
    expect(page.locator(".callers .hop")).to_have_count(2)
    page.locator(".callers .hop").last.get_by_text("Path", exact=True).click()
    expect(page.locator(".journey .certainty")).to_contain_text("writes")
    assert "access=update" in page.url
    page.set_viewport_size({"width": 375, "height": 812})
    expect(page.locator("#path-form")).to_be_hidden()
    edit = page.get_by_role("button", name="Edit path")
    edit.click()
    expect(page.locator("#path-form")).to_be_visible()
    edit.click()
    expect(page.locator(".journey .hop").first).to_be_in_viewport()
    page.locator(".hop .explore").first.click()
    expect(page.locator(".vertex.root .node-name")).to_have_text("main")
    assert page.locator("body").evaluate("e => e.scrollWidth <= innerWidth")
    page.get_by_role("tab", name="Code").first.click()
    expect(page.locator(".row.at")).to_contain_text("main(void)")


def check_stack(page, url):
    page.set_viewport_size({"width": 1320, "height": 820})
    page.goto(url + "#/")
    page.locator("#trace").click()
    page.get_by_role("button", name="Paste stack").click()
    text = page.get_by_label("Call stack", exact=True)
    check = page.get_by_role("button", name="Check stack", exact=True)
    requests = []
    page.on("request", lambda request: requests.append(request.url))
    text.fill("#0 on_event (event=secret_123)\n#1 dispatch (event=7)\n#2 main ()")
    text.press("Control+Enter")
    expect(page.locator(".journey h2")).to_contain_text("Stack matches")
    expect(page.locator(".journey .inspect b")).to_have_text(["main", "dispatch", "on_event"])
    assert "exact=1" in page.url
    assert "secret_123" not in page.url and all("secret_123" not in url for url in requests)
    if url.startswith("http"):
        names = [url for url in requests if "/api/frames?" in url]
        assert len(names) == 1 and names[0].endswith("names=main,dispatch,on_event"), names
    page.reload()
    expect(page.locator(".journey .inspect")).to_have_count(3)
    assert "secret_123" not in text.input_value()
    text.fill("main -> on_event")
    check.click()
    expect(page.locator(".journey .warn")).to_be_visible()
    expect(page.locator(".journey .inspect")).to_have_count(0)
    page.get_by_role("button", name="Find a path between endpoints").click()
    expect(page.locator(".journey .inspect")).to_have_count(3)
    assert "exact=1" not in page.url
    page.get_by_role("button", name="Paste stack").click()
    text.fill("main -> missing_from_index")
    check.click()
    expect(page.locator(".stack-input .warn")).to_contain_text("missing_from_index")
    page.set_viewport_size({"width": 375, "height": 812})
    assert page.locator("body").evaluate("e => e.scrollWidth <= innerWidth")


def check_direct_sites(page, url):
    page.set_viewport_size({"width": 1320, "height": 820})
    page.goto(url + "#/")
    page.locator("#trace").click()
    choose(page, "endpoint-0", "batch")
    choose(page, "endpoint-1", "consume")
    page.get_by_role("button", name="Trace path", exact=True).click()
    picker = page.get_by_label("Call site for batch")
    expect(picker.locator("option")).to_have_count(3)
    expect(page.locator(".row.at")).to_contain_text("consume(10)")
    picker.select_option("2")
    expect(page.locator(".row.at")).to_contain_text("consume(30)")
    assert "binding=0.2" in page.url
    page.reload()
    expect(picker).to_have_value("2")
    expect(page.locator(".row.at")).to_contain_text("consume(30)")
    with page.expect_download() as event:
        page.get_by_title("Download path as Markdown").click()
    report = event.value.path().read_text(encoding="utf8")
    assert "batch.c:5" in report and "3 direct call sites" in report
    page.set_viewport_size({"width": 375, "height": 812})
    expect(picker).to_be_visible()
    assert page.locator("body").evaluate("e => e.scrollWidth <= innerWidth")
    picker.select_option("0")
    assert "binding=" not in page.url
    page.set_viewport_size({"width": 1320, "height": 820})
    page.get_by_role("button", name="Paste stack").click()
    page.get_by_label("Call stack", exact=True).fill("#0 consume (n=20)\n#1 batch () at batch.c:4")
    page.get_by_role("button", name="Check stack", exact=True).click()
    expect(page.locator(".row.at")).to_contain_text("consume(20)")
    assert "binding=0.1" in page.url
    area = page.get_by_label("Call stack", exact=True)
    page.reload()
    expect(page.locator(".row.at")).to_contain_text("consume(20)")
    assert "batch@batch.c:4" in area.input_value()
    area.fill("#0 consume (n=20)\n#1 batch () at batch.c:40")
    area.press("Control+Enter")
    expect(page.locator(".journey h2")).to_contain_text("Order matches")
    expect(page.locator(".stack-line")).to_contain_text("Debugger line 40")
    area.fill("start_job -> batch -> consume")
    area.press("Control+Enter")
    expect(page.locator(".journey .warn")).to_contain_text("start_job → batch")
    page.get_by_role("button", name="Fill gaps between frames").click()
    expect(page.locator(".journey .inspect b")).to_have_text(["start_job", "run_job", "batch", "consume"])
    page.get_by_role("button", name="Paste stack").click()
    area.fill("entry44 -> local_run")
    area.press("Control+Enter")
    expect(page.locator(".stack-input .warn")).to_contain_text("Several functions")
    area.fill("entry44 -> local_run@extra44.c")
    area.press("Control+Enter")
    expect(page.locator(".journey .inspect b")).to_have_text(["entry44", "local_run"])
    expect(page.locator(".row.at")).to_contain_text("entry44")


def check_pointer_sites(page, url):
    page.goto(url + "#/")
    page.locator("#trace").click()
    page.get_by_role("button", name="Paste stack").click()
    area = page.get_by_label("Call stack", exact=True)

    def check(stack):
        area.fill(stack)
        area.press("Control+Enter")
        expect(page.locator(".journey h2")).to_contain_text("Stack matches")

    check("#0 receive ()\n#1 repeat () at sites.c:10")
    expect(page.locator(".via summary")).to_contain_text("handlers[2].run")
    expect(page.locator(".row.at")).to_contain_text("handlers[2].run()")
    selector = page.get_by_label("Call site for repeat", exact=True)
    expect(selector.locator("option")).to_have_count(2)
    selector.select_option("0")
    expect(page.locator(".via summary")).to_contain_text("handlers[0].run")
    expect(page.locator(".row.at")).to_contain_text("handlers[0].run()")
    page.reload()
    expect(page.locator(".via summary")).to_contain_text("handlers[0].run")
    check("#0 receive ()\n#1 mixed () at sites.c:36")
    expect(page.locator(".via summary")).to_contain_text("table[0]")
    page.get_by_label("Call site for mixed", exact=True).select_option("0")
    expect(page.locator(".via")).to_have_count(0)
    expect(page.locator(".row.at")).to_contain_text("receive()")
    check("#0 receive ()\n#1 invoke () at sites.c:19\n#2 pass () at sites.c:24")
    locations = page.locator(".journey .inspect small")
    expect(locations).to_have_text(["sites.c:24", "sites.c:19", "sites.c:2"])
    expect(page.locator(".via button span")).to_have_text("sites.c:24")
    page.reload()
    expect(locations).to_have_text(["sites.c:24", "sites.c:19", "sites.c:2"])
    page.get_by_label("Callback argument for invoke").select_option("0")
    expect(locations).to_have_text(["sites.c:22", "sites.c:19", "sites.c:2"])
    expect(page.locator(".via button span")).to_have_text("sites.c:22")
    page.set_viewport_size({"width": 375, "height": 812})
    assert page.locator("body").evaluate("e => e.scrollWidth <= innerWidth")
    page.set_viewport_size({"width": 1320, "height": 820})


def check_more_paths(page, url):
    page.goto(url + "#/")
    page.locator("#trace").click()
    choose(page, "endpoint-0", "fanout")
    choose(page, "endpoint-1", "goal")
    page.get_by_role("button", name="Trace path", exact=True).click()
    buttons = page.locator(".route-tabs [aria-pressed]")
    compare = page.get_by_role("button", name="Compare paths", exact=True)
    expect(compare).to_be_visible()
    expect(buttons).to_have_count(0)
    page.locator(".journey .inspect").nth(1).click()
    step = page.locator(".inspect[aria-current=true] b")
    selected = step.inner_text()
    compare.click()
    expect(buttons).to_have_count(5)
    expect(buttons.first).to_have_attribute("aria-pressed", "true")
    expect(step).to_have_text(selected)
    assert "step=1" in page.url
    labels = buttons.locator("small").all_text_contents()
    assert len(set(labels)) == 5 and all(name.startswith("branch_") for name in labels)
    page.get_by_role("button", name="More paths").click()
    expect(buttons).to_have_count(10)
    assert labels == buttons.locator("small").all_text_contents()[:5]
    expect(buttons.nth(5)).to_have_attribute("aria-pressed", "true")
    buttons.nth(9).click()
    target = buttons.nth(9).locator("small").text_content()
    expect(page.locator(".journey .inspect b")).to_have_text(["fanout", target, "goal"])
    assert "route=9" in page.url
    page.reload()
    expect(buttons.nth(9)).to_have_attribute("aria-pressed", "true")
    expect(page.locator(".journey .inspect b")).to_have_text(["fanout", target, "goal"])
    page.set_viewport_size({"width": 375, "height": 812})
    assert page.locator("body").evaluate("e => e.scrollWidth <= innerWidth")
    buttons.first.click()
    expect(buttons.first).to_have_attribute("aria-pressed", "true")


def check_watch(page, url, root):
    page.set_viewport_size({"width": 1320, "height": 820})
    page.goto(url + "#/")
    choose(page, "q", "dispatch")
    expect(page.locator(".vertex .node-name", has_text="on_event")).to_have_count(1)
    scale = page.locator(".scale")
    before = scale.inner_text()
    page.get_by_title("Zoom in").click()
    expect(scale).not_to_have_text(before)
    zoom = scale.inner_text()
    page.evaluate("window.loadedOnce = true")
    source = root / "main.c"
    current = page.request.get(url + "api/revision").json()
    query = f"api/revision?since={current}"
    with ExitStack() as pool:
        waiting = []
        for _ in range(8):
            client = HTTPConnection(urlparse(url).netloc, timeout=10)
            pool.callback(client.close)
            client.request("GET", "/" + query)
            waiting.append(client)
        assert page.request.get(url + "api/status", timeout=5000).json()["revision"] == current
        source.write_text(source.read_text().replace("on_event", "after_save"))
        updates = {json.loads(client.getresponse().read()) for client in waiting}
        assert len(updates) == 1 and current not in updates, updates
        assert page.request.get(url + query, timeout=5000).json() in updates
    expect(page.locator(".vertex .node-name", has_text="after_save")).to_have_count(1, timeout=15000)
    expect(page.locator(".vertex .node-name", has_text="on_event")).to_have_count(0)
    assert page.evaluate("window.loadedOnce")
    expect(page.locator(".scale")).to_have_text(zoom)
    choose(page, "q", "after_save")
    expect(page.locator(".vertex.root .node-name")).to_have_text("after_save")
    results = page.request.get(url + "api/search?q=on_event").json()
    assert all(hit["name"] != "on_event" for hit in results)

    page.locator("#trace").click()
    pending = page.locator("#endpoint-1")
    pending.fill("late_handler")
    expect(page.locator("#matches-1")).to_contain_text("Nothing called")
    source.write_text(source.read_text() + "\nvoid late_handler(void) {}\n")
    expect(page.locator("#endpoint-1-hit-0")).to_contain_text("late_handler", timeout=15000)
    expect(pending).to_be_focused()
    expect(page.locator("#endpoint-0")).to_have_value("after_save")
    pending.press("Enter")
    expect(pending).to_have_value("late_handler")


def test(browser, url, root=None):
    errors = []
    page = browser.new_page(viewport={"width": 1320, "height": 820}, reduced_motion="reduce")
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.on("response", lambda res: errors.append(res.status) if res.status >= 400 else None)
    if root is None:
        page.on("request", lambda req: errors.append(req.url) if req.url.startswith("http") else None)
    try:
        check_routes(page, url)
        check_stack(page, url)
        if root:
            check_direct_sites(page, url)
            check_pointer_sites(page, url)
            check_more_paths(page, url)
            check_watch(page, url, root)
        assert not errors, errors
    finally:
        page.context.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("demo", type=Path)
    args = parser.parse_args()
    with sync_playwright() as playwright, tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "devices"
        fixture = Path(__file__).resolve().parent / "fixtures/devices"
        shutil.copytree(fixture, root, ignore=shutil.ignore_patterns(".callmap"))
        main = root / "main.c"
        main.write_text(main.read_text().replace("dispatch(1);", "dispatch(1); /* <b data-test>sample</b> */"))
        shutil.copyfile(fixture.parent / "sites/sites.c", root / "sites.c")
        (root / "batch.c").write_text(
            "void consume(int n) {}\nvoid batch(void) {\n"
            "    consume(10);\n    consume(20);\n    consume(30);\n}\n"
            "void run_job(void) { batch(); }\nvoid start_job(void) { run_job(); }\n"
        )
        branches = [f"branch_{i}" for i in range(11)]
        (root / "branches.c").write_text(
            "void goal(void) {}\n"
            + "".join(f"void {name}(void) {{ goal(); }}\n" for name in branches)
            + "void fanout(void) {\n" + "".join(f"  {name}();\n" for name in branches) + "}\n"
        )
        for i in range(45):
            (root / f"extra{i}.c").write_text(f"static void local_run(void) {{}}\nvoid entry{i}(void) {{ local_run(); }}\n")
        browser = playwright.chromium.launch(channel="chrome")
        with serve(args.binary.resolve(), root) as url:
            test(browser, url, root)
            with browser.new_context() as context:
                for query in ("after_save", "e", "device.refs", "dispatch", "on_event"):
                    results = context.request.get(url + "api/search", params={"q": query, "limit": 5}).json()
                    args_cli = [args.binary.resolve(), "search", query, root, "--limit", "5", "--json"]
                    assert results == json.loads(subprocess.check_output(args_cli))
        test(browser, args.demo.resolve().as_uri())
        browser.close()


if __name__ == "__main__":
    main()
