"""Capture, processing, and playback through Windows WASAPI."""

import ctypes
import logging
import time
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import sounddevice as sd

from .dsp import BLOCK, RATE, Chain, JitterBuffer, Spectrum, db_to_gain

log = logging.getLogger(__name__)


def _db(x):
    return 20 * float(np.log10(max(float(x), 1e-5)))


class AudioEngine:
    def __init__(self):
        self.chain = Chain()
        self.spectrum = Spectrum()
        self.discord_buffer = JitterBuffer(target=RATE * 60 // 1000)
        self.monitor_buffer = JitterBuffer(target=RATE * 30 // 1000)
        self.inputs, self.outputs, self._ids = [], [], {}
        self.input = self.output = None
        self.input_error = self.output_error = None
        self.monitor_on = False
        self.monitor_volume = 0.7
        self.discord_on = False
        self.tap = None  # also receives every input block
        self.ready = False
        self._in = self._out = None
        self._last_block = 0.0
        self._rms = np.zeros(2)
        self._in_peak = 0.0
        self._out_peak = 0.0
        # PortAudio and COM need device calls to stay on one thread.
        self._thread = ThreadPoolExecutor(1, "audio-control", initializer=self._init_thread)

    @staticmethod
    def _init_thread():
        ctypes.windll.ole32.CoInitializeEx(None, 0)

    def _call(self, fn, *args):
        return self._thread.submit(fn, *args).result()

    # Devices

    def refresh(self):
        """Rescan devices (PortAudio caches the list) and reopen what was in use."""
        self._call(self._refresh)

    def _refresh(self):
        self._close("_in")
        self._close("_out")
        sd._terminate()
        sd._initialize()
        self._scan()
        self._open_input()
        if self.monitor_on:
            self._open_output()
        self.ready = True

    def _scan(self):
        ids, inputs, outputs = {}, [], []
        for api in sd.query_hostapis():
            if "WASAPI" not in api["name"]:
                continue
            for i in api["devices"]:
                d = sd.query_devices(i)
                kind, names = ("in", inputs) if d["max_input_channels"] else ("out", outputs)
                if (kind, d["name"]) not in ids:
                    ids[kind, d["name"]] = i
                    names.append(d["name"])
            if self.input is None and api["default_input_device"] >= 0:
                self.input = sd.query_devices(api["default_input_device"])["name"]
            if self.output is None and api["default_output_device"] >= 0:
                self.output = sd.query_devices(api["default_output_device"])["name"]
        self._ids, self.inputs, self.outputs = ids, inputs, outputs

    def set_input(self, name):
        self.input = name
        self._call(self._open_input)

    def set_output(self, name):
        self.output = name
        if self.monitor_on:
            self._call(self._open_output)

    def set_monitor(self, on):
        self.monitor_on = on
        if on:
            self._call(self._open_output)
        else:
            self._call(self._close, "_out")

    def _close(self, attr):
        stream = getattr(self, attr)
        setattr(self, attr, None)
        if stream:
            try:
                stream.close()
            except sd.PortAudioError as e:
                log.warning("Closing %s: %s", attr, e)

    def _open(self, kind, name, cls, callback):
        if not name:
            raise RuntimeError("No device selected.")
        index = self._ids.get((kind, name))
        if index is None:
            raise RuntimeError(f"{name} isn't connected.")
        info = sd.query_devices(index)
        channels = min(2, info["max_input_channels" if kind == "in" else "max_output_channels"])
        stream = cls(
            device=index, samplerate=RATE, blocksize=BLOCK, channels=channels, dtype="float32",
            latency="low", callback=callback, extra_settings=sd.WasapiSettings(auto_convert=True),
        )
        try:
            stream.start()
        except Exception:
            stream.close()
            raise
        return stream

    def _open_input(self):
        self._close("_in")
        try:
            self._last_block = time.monotonic()
            self._in = self._open("in", self.input, sd.InputStream, self._on_input)
            self.input_error = None
        except Exception as e:
            log.warning("Input: %s", e)
            self.input_error = self._explain(e)

    def _open_output(self):
        self._close("_out")
        self.monitor_buffer.clear()
        try:
            self._out = self._open("out", self.output, sd.OutputStream, self._on_output)
            self.output_error = None
        except Exception as e:
            log.warning("Output: %s", e)
            self.output_error = self._explain(e)
            self.monitor_on = False

    @staticmethod
    def _explain(e):
        if isinstance(e, sd.PortAudioError):
            return "Windows couldn't open this device. Another app may be using it."
        return str(e)

    # Real-time callbacks

    def _on_input(self, data, frames, _time, status):
        self._last_block = time.monotonic()
        x = data if data.shape[1] == 2 else np.repeat(data, 2, axis=1)
        if self.tap:
            self.tap(x)
        self._in_peak = max(self._in_peak, float(np.abs(x).max()) * db_to_gain(self.chain.gain_db))
        y = self.chain.process(x)
        if self.discord_on:
            self.discord_buffer.write(y)
        if self.monitor_on:
            self.monitor_buffer.write(y)
        # About 65 ms of averaging here; the needle adds the rest of the VU ballistics.
        self._rms += (np.mean(y * y, axis=0) - self._rms) * 0.15
        self._out_peak = max(self._out_peak, float(np.abs(y).max()))
        self.spectrum.push(y)

    def _on_output(self, out, frames, _time, status):
        y = self.monitor_buffer.read(frames) * self.monitor_volume**2
        out[:] = y if out.shape[1] == 2 else y.mean(axis=1, keepdims=True)

    # UI

    @property
    def input_ok(self):
        return self._in is not None and time.monotonic() - self._last_block < 1

    def frame(self):
        if not self.input_ok:
            return None
        in_peak, out_peak = self._in_peak, self._out_peak
        self._in_peak = self._out_peak = 0.0
        return {
            "rms": [_db(v**0.5) for v in self._rms],
            "inPeak": _db(in_peak),
            "outPeak": _db(out_peak),
            "limiting": self.chain.limiter.gain < 0.98,
            "spectrum": [round(float(v), 1) for v in self.spectrum.bands()],
        }

    def state(self):
        error = self.input_error
        if self.ready and not error and not self.input_ok:
            error = f"{self.input} stopped sending audio."
        return {
            "inputs": self.inputs, "outputs": self.outputs,
            "input": self.input, "output": self.output,
            "inputError": error, "outputError": self.output_error,
            "monitor": self.monitor_on, "monitorVolume": self.monitor_volume,
            "gain": self.chain.gain_db, "mono": self.chain.mono, "rumble": self.chain.rumble,
            "eq": list(self.chain.eq), "eqOn": self.chain.eq_on,
        }

    def close(self):
        self._call(self._close, "_in")
        self._call(self._close, "_out")
