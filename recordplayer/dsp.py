"""Signal processing. All audio is float32, 48 kHz, shape (frames, 2)."""

import threading

import numpy as np
from scipy.signal import sosfilt

RATE = 48000
BLOCK = 480  # 10 ms
BANDS = (31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000)
EQ_Q = 1.41
EQ_RANGE = 12.0
CEILING = 10 ** (-1 / 20)


def db_to_gain(db):
    return 10 ** (db / 20)


def peaking_sos(gains_db):
    """One RBJ peaking biquad per band. ui/src/eq.ts draws the same maths."""
    w = 2 * np.pi * np.asarray(BANDS) / RATE
    alpha = np.sin(w) / (2 * EQ_Q)
    a = 10 ** (np.asarray(gains_db, float) / 40)
    cos = np.cos(w)
    sos = np.stack(
        [1 + alpha * a, -2 * cos, 1 - alpha * a, 1 + alpha / a, -2 * cos, 1 - alpha / a], axis=1
    )
    return sos / sos[:, 3:4]


def highpass_sos(freq=25.0, q=0.707):
    """Removes turntable rumble and warp wobble."""
    w = 2 * np.pi * freq / RATE
    alpha, cos = np.sin(w) / (2 * q), np.cos(w)
    sos = np.array([[(1 + cos) / 2, -(1 + cos), (1 + cos) / 2, 1 + alpha, -2 * cos, 1 - alpha]])
    return sos / sos[0, 3]


class Limiter:
    """One block of look-ahead, so the gain is already down when a peak arrives."""

    def __init__(self):
        self.held = np.zeros((BLOCK, 2), np.float32)
        self.held_need = 1.0
        self.gain = 1.0

    def process(self, x):
        peak = float(np.abs(x).max(initial=0.0))
        need = min(1.0, CEILING / peak) if peak else 1.0
        end = min(self.held_need, need, self.gain + (1 - self.gain) * 0.05)
        ramp = np.linspace(self.gain, end, len(self.held), dtype=np.float32)[:, None]
        out = self.held * ramp
        self.held, self.held_need, self.gain = x, need, end
        return out


class Chain:
    """Gain, rumble filter, EQ, limiter. Settings may be changed from any thread."""

    def __init__(self):
        self.gain_db = 0.0
        self.rumble = False
        self.mono = False
        self.eq_on = True
        self.eq = [0.0] * len(BANDS)
        self._gain = None
        self._eq = np.zeros(len(BANDS))
        self._sos = peaking_sos(self._eq)
        self._hp = highpass_sos()
        self._zi = np.zeros((len(BANDS), 2, 2))
        self._hp_zi = np.zeros((1, 2, 2))
        self.limiter = Limiter()

    def process(self, x):
        target = db_to_gain(self.gain_db)
        start = target if self._gain is None else self._gain
        x = x * np.linspace(start, target, len(x))[:, None]
        self._gain = target
        if self.mono:
            x = np.repeat(x.mean(axis=1, keepdims=True), 2, axis=1)

        if self.rumble:
            x, self._hp_zi = sosfilt(self._hp, x, axis=0, zi=self._hp_zi)

        # Glide towards the target so dragging a band never clicks.
        want = np.asarray(self.eq if self.eq_on else [0.0] * len(BANDS))
        diff = want - self._eq
        if diff.any():
            self._eq = np.where(np.abs(diff) < 0.05, want, self._eq + diff * 0.25)
            self._sos = peaking_sos(self._eq)
        x, self._zi = sosfilt(self._sos, x, axis=0, zi=self._zi)
        return self.limiter.process(x.astype(np.float32))


class JitterBuffer:
    """FIFO between two devices with separate clocks.

    When the fill level drifts away from the target, each read takes slightly
    more or fewer frames and resamples, instead of dropping audio with a click.
    """

    def __init__(self, target, capacity=RATE):
        self.target = target
        self.buf = np.zeros((capacity, 2), np.float32)
        self.lock = threading.Lock()
        self.clear()

    def clear(self):
        with self.lock:
            self.r = self.w = 0
            self.primed = False
            self.level = float(self.target)
            self.correcting = 0

    def write(self, x):
        cap = len(self.buf)
        with self.lock:
            self.buf[np.arange(self.w, self.w + len(x)) % cap] = x
            self.w += len(x)
            if self.w - self.r > self.target * 4:  # the reader stalled
                self.r = self.w - self.target
                self.level = float(self.target)

    def read(self, n):
        with self.lock:
            have = self.w - self.r
            if not self.primed:
                if have < self.target + n:
                    return np.zeros((n, 2), np.float32)
                self.primed = True
                self.level = float(have)
            self.level += (have - self.level) * 0.05
            # `have` is measured before a read, so it centres on target + n/2.
            off = self.level - (self.target + n / 2)
            if abs(off) > self.target * 0.3:
                self.correcting = 1 if off > 0 else -1
            elif off * self.correcting <= 0:
                self.correcting = 0
            take = n + self.correcting * max(1, n // 400)
            if have < take + 1:
                self.primed = False
                return np.zeros((n, 2), np.float32)
            x = self.buf[np.arange(self.r, self.r + take + 1) % len(self.buf)]
            self.r += take
        if take == n:
            return x[:n]
        pos = np.arange(n) * (take / n)
        i = pos.astype(int)
        f = (pos - i)[:, None].astype(np.float32)
        return x[i] * (1 - f) + x[i + 1] * f


class Spectrum:
    SIZE = 4096
    COUNT = 72

    def __init__(self):
        self.ring = np.zeros(self.SIZE, np.float32)
        self.window = np.hanning(self.SIZE).astype(np.float32)
        self.freqs = np.geomspace(20, 20000, self.COUNT + 1)

    def push(self, x):
        self.ring = np.concatenate([self.ring[len(x):], x.mean(axis=1)])

    def bands(self):
        """Peak level per log-spaced band, in dBFS."""
        mag = np.abs(np.fft.rfft(self.ring * self.window)) * 2 / self.window.sum()
        edges = self.freqs * self.SIZE / RATE
        mid = np.sqrt(edges[:-1] * edges[1:])
        out = np.interp(mid, np.arange(len(mag)), mag)
        for i in range(self.COUNT):
            lo, hi = int(np.ceil(edges[i])), int(np.floor(edges[i + 1])) + 1
            if hi > lo:
                out[i] = max(out[i], mag[lo:hi].max())
        return 20 * np.log10(np.maximum(out, 1e-6))
