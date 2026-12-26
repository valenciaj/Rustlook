#!/usr/bin/env python3
# Checks an installed package of Rustlook from the outside, whatever its format: the program starts,
# keeps its key in the keyring, opens its database again and shows an HTML page (WebKitGTK).
# Needs Xvfb, xdotool, ImageMagick, gnome-keyring and D-Bus. Use a user without mail in Rustlook.
# Snap and Flatpak need the session of a real user instead of dbus-run-session.
# Usage: dbus-run-session -- xvfb-run -a -s "-screen 0 1280x900x24" \
#            scripts/test-linux-package.py <screenshot.png> <command to start Rustlook>...
import functools
import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

SERVER = "http://127.0.0.1:8765"
FEED = """<?xml version="1.0"?><rss version="2.0"><channel><title>Package test</title>
<link>http://127.0.0.1/</link><description>x</description>
<item><title>Hello</title><guid>1</guid><pubDate>Sat, 26 Dec 2026 10:00:00 GMT</pubDate>
<description>&lt;p&gt;Hello&lt;/p&gt;</description></item></channel></rss>"""

screenshot, command = sys.argv[1], sys.argv[2:]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def api(method, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    headers = {"content-type": "application/json"}
    request = urllib.request.Request(f"{SERVER}/v1{path}", data, headers, method=method)
    try:
        return json.loads(opener.open(request, timeout=30).read() or "null")
    except urllib.error.HTTPError as e:
        sys.exit(f"{method} {path}: {e.code} {e.read().decode()}")


def shoot():
    subprocess.run(["import", "-window", "root", screenshot], check=True)


def fail(message):
    shoot()
    sys.exit(f"failed: {message}")


def start():
    """Starts Rustlook. The API answers only once the keyring and the database are open."""
    app = subprocess.Popen(command)
    for _ in range(40):
        time.sleep(1)
        if app.poll() is not None:
            fail(f"it exited by itself with code {app.returncode}")
        try:
            opener.open(SERVER + "/health", timeout=5)
            return app
        except OSError:
            pass
    # The terminal commands open the keyring and the database too, and print the error.
    subprocess.run(command + ["token", "list"])
    fail("the API does not answer")


def quit_app():
    """Asks the program itself: the process started here may be only a launcher."""
    subprocess.run(["gapplication", "action", "io.github.valenciaj.Rustlook", "quit"], check=True)


def page_is_drawn():
    """Is there black text in the upper part of the reader? It is empty until WebKit draws."""
    out = subprocess.run(
        ["convert", screenshot, "-crop", "500x120+690+50", "-alpha", "off", "-colorspace", "gray",
         "-threshold", "30%", "-negate", "-format", "%[fx:int(mean*w*h)]", "info:"],
        check=True, capture_output=True, text=True).stdout
    return int(float(out)) > 200


subprocess.run(["gnome-keyring-daemon", "--unlock", "--components=secrets"], input=b"x", check=True,
               stdout=subprocess.DEVNULL)
# Services started by D-Bus (the portals) need the screen too.
subprocess.run(["dbus-update-activation-environment", "--systemd", "--all"])

app = start()
print("ok: starts", flush=True)
server = {"host": "127.0.0.1", "port": 1, "security": "tls", "username": "ana@example.com"}
if not api("GET", "/accounts"):
    api("POST", "/accounts", {"display_name": "Ana", "email": "ana@example.com", "password": "x",
                              "imap": server, "smtp": server})
with tempfile.TemporaryDirectory() as folder:
    pathlib.Path(folder, "feed.xml").write_text(FEED)
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=folder)
    web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    api("POST", "/feeds", {"url": f"http://127.0.0.1:{web.server_port}/feed.xml"})
    web.shutdown()
quit_app()
app.wait(30)

app = start()
assert len(api("GET", "/accounts")) == 1, "the account is not there after a restart"
print("ok: opens its database again with the key of the keyring", flush=True)
time.sleep(4)
subprocess.run(["xdotool", "key", "ctrl+5"], check=True)
time.sleep(3)
shoot()
# The only item, then its page, which WebKit draws in processes of its own.
subprocess.run(["xdotool", "mousemove", "480", "88", "click", "1"], check=True)
for _ in range(20):
    time.sleep(1)
    if app.poll() is not None:
        fail(f"it exited with code {app.returncode} when showing HTML")
    shoot()
    if page_is_drawn():
        break
else:
    fail("the HTML page is not on the screenshot")
print("ok: shows HTML", flush=True)
quit_app()
app.wait(30)
