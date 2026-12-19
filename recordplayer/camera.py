"""Shows the app's own window as a webcam, through the OBS virtual camera."""

import ctypes
import logging
import threading
import time
from ctypes import wintypes

log = logging.getLogger(__name__)
WIDTH, HEIGHT, FPS = 1920, 1080, 30
DEVICE = "OBS Virtual Camera"


def client_area(hwnd, width, height):
    """Where the page sits in a captured frame, leaving out the title bar and borders."""
    user, dwm = ctypes.windll.user32, ctypes.windll.dwmapi
    hwnd = wintypes.HWND(hwnd)
    outer, inner, origin = wintypes.RECT(), wintypes.RECT(), wintypes.POINT()
    dwm.DwmGetWindowAttribute(hwnd, 9, ctypes.byref(outer), ctypes.sizeof(outer))  # visible bounds
    user.GetClientRect(hwnd, ctypes.byref(inner))
    user.ClientToScreen(hwnd, ctypes.byref(origin))
    if inner.right < 1 or inner.bottom < 1 or outer.right <= outer.left:  # minimized
        return None
    scale = width / (outer.right - outer.left)
    x = max(0, round((origin.x - outer.left) * scale))
    y = max(0, round((origin.y - outer.top) * scale))
    return x, y, min(width, x + round(inner.right * scale)), min(height, y + round(inner.bottom * scale))


def fit(page, canvas, flip=False):
    """Scale the page into the 16:9 picture and fill the rest with its edge colour."""
    import cv2

    page = cv2.cvtColor(page, cv2.COLOR_BGRA2BGR)
    if flip:
        page = cv2.flip(page, 1)
    h, w = page.shape[:2]
    scale = min(WIDTH / w, HEIGHT / h)
    w, h = round(w * scale), round(h * scale)
    x, y = (WIDTH - w) // 2, (HEIGHT - h) // 2
    canvas[:] = page[2, 2]
    cv2.resize(page, (w, h), dst=canvas[y:y + h, x:x + w], interpolation=cv2.INTER_LINEAR)


class WindowCamera:
    def __init__(self):
        self.on = False
        self.flip = False
        self.error = None
        self._stop = threading.Event()
        self._thread = None
        self._page = None

    def start(self, hwnd):
        if self.on:
            return
        self.error, self._page = None, None
        self._stop.clear()
        opened = threading.Event()
        self._thread = threading.Thread(target=self._run, args=(hwnd, opened), name="camera", daemon=True)
        self._thread.start()
        opened.wait(10)
        if self.error:
            raise RuntimeError(self.error)

    def stop(self):
        self._stop.set()
        if self._thread:
            self._thread.join(5)

    def _run(self, hwnd, opened):
        control = None
        try:
            import numpy as np
            import pyvirtualcam

            try:
                camera = pyvirtualcam.Camera(WIDTH, HEIGHT, FPS, device=DEVICE,
                                             fmt=pyvirtualcam.PixelFormat.BGR)
            except RuntimeError as e:
                log.warning("Virtual camera: %s", e)
                raise RuntimeError("Couldn't open the OBS virtual camera. Install OBS Studio if you don't have "
                                   "it, and stop the virtual camera in OBS if it's running.") from e
            with camera:
                control = self._capture(hwnd)
                self.on = True
                opened.set()
                canvas = np.zeros((HEIGHT, WIDTH, 3), np.uint8)
                drawn = None
                while not self._stop.is_set():
                    page = self._page
                    if page is not None and page is not drawn:
                        fit(page, canvas, self.flip)
                        drawn = page
                    camera.send(canvas)
                    camera.sleep_until_next_frame()
        except Exception as e:
            log.exception("Camera")
            self.error = str(e)
        finally:
            self.on = False
            if control:
                control.stop()
            opened.set()

    def _capture(self, hwnd):
        from windows_capture import WindowsCapture

        capture = WindowsCapture(window_hwnd=hwnd, cursor_capture=False, draw_border=False)
        last = 0.0

        @capture.event
        def on_frame_arrived(frame, _control):
            nonlocal last
            now = time.monotonic()
            if now - last < 0.8 / FPS:  # the window may redraw faster than the camera runs
                return
            last = now
            area = client_area(hwnd, frame.width, frame.height)
            if area:
                x0, y0, x1, y1 = area
                self._page = frame.frame_buffer[y0:y1, x0:x1].copy()

        @capture.event
        def on_closed():
            self._stop.set()

        return capture.start_free_threaded()
