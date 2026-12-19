"""Record Player desktop app. Run with --dev to load the UI from the Vite server."""

import ctypes
import logging
import os
import sys
import threading
from logging.handlers import RotatingFileHandler
from pathlib import Path

import webview

from recordplayer.api import Api
from recordplayer.storage import HOME

ROOT = Path(getattr(sys, "_MEIPASS", Path(__file__).parent))


def setup_logging():
    HOME.mkdir(parents=True, exist_ok=True)
    handlers = [RotatingFileHandler(HOME / "app.log", maxBytes=500_000, backupCount=1,
                                    encoding="utf-8")]
    if sys.stderr:
        handlers.append(logging.StreamHandler())
    logging.basicConfig(level=logging.INFO, handlers=handlers,
                        format="%(asctime)s %(levelname)s %(name)s: %(message)s")


def dark_title_bar(window):
    hwnd = window.native.Handle.ToInt64()
    for attribute, value in ((20, 1), (35, 0x00110D0B)):  # dark mode, caption colour (BGR)
        ctypes.windll.dwmapi.DwmSetWindowAttribute(
            ctypes.c_void_p(hwnd), attribute, ctypes.byref(ctypes.c_int(value)), 4)


def already_running():
    """Two copies would both answer chat commands, so show the first one instead."""
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateMutexW(None, False, f"RecordPlayer-{HOME.name}")  # held until the app exits
    if ctypes.get_last_error() != 183:  # ERROR_ALREADY_EXISTS
        return False
    user = ctypes.windll.user32
    user.FindWindowW.restype = ctypes.c_void_p
    hwnd = ctypes.c_void_p(user.FindWindowW(None, "Record Player"))
    if hwnd:
        user.ShowWindow(hwnd, 9)  # SW_RESTORE
        user.SetForegroundWindow(hwnd)
    return True


def quit_app(api):
    """Leave for certain. Closing can stall in the web view, an audio driver, or the network,
    and that would keep a hidden copy running."""
    watchdog = threading.Timer(5, os._exit, (1,))
    watchdog.daemon = True
    watchdog.start()
    api._close()
    logging.shutdown()
    os._exit(0)


def main():
    if already_running():
        return
    setup_logging()
    ctypes.windll.shell32.SetCurrentProcessExplicitAppUserModelID("JaredNimbus.RecordPlayer")
    dev = "--dev" in sys.argv
    url = "http://localhost:5174" if dev else str(ROOT / "ui" / "dist" / "index.html")
    if port := os.environ.get("RECORDPLAYER_DEBUG_PORT"):
        webview.settings["REMOTE_DEBUGGING_PORT"] = int(port)

    # Keep drawing while another window covers this one, so the camera doesn't freeze.
    os.environ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = (
        "--disable-backgrounding-occluded-windows --disable-renderer-backgrounding")

    api = Api()
    screen = webview.screens[0]
    window = webview.create_window("Record Player", url, js_api=api,
                                   width=min(1360, screen.width - 40),
                                   height=min(900, screen.height - 80),
                                   min_size=(1120, 700), background_color="#0b0d11")
    api._window = window
    window.events.before_show += lambda: dark_title_bar(window)
    threading.Thread(target=api._start, daemon=True).start()
    window.events.closing += lambda: threading.Thread(target=quit_app, args=(api,)).start()
    webview.start(icon=str(ROOT / "assets" / "icon.ico"))
    quit_app(api)


if __name__ == "__main__":
    main()
