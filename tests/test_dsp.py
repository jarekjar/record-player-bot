import unittest

import numpy as np

from recordplayer.dsp import BANDS, BLOCK, CEILING, RATE, Chain, JitterBuffer, Spectrum


def sine(freq, seconds=1.0, level=0.1):
    t = np.arange(int(RATE * seconds)) / RATE
    return np.repeat((level * np.sin(2 * np.pi * freq * t))[:, None], 2, axis=1).astype(np.float32)


def run(chain, x):
    return np.concatenate([chain.process(x[i:i + BLOCK]) for i in range(0, len(x), BLOCK)])


def level_db(x):
    return 20 * np.log10(np.sqrt(np.mean(x[len(x) // 2:] ** 2)))


class ChainTest(unittest.TestCase):
    def test_each_band_moves_its_own_frequency(self):
        for i, freq in enumerate(BANDS):
            for gain in (-9, 9):
                with self.subTest(freq=freq, gain=gain):
                    chain = Chain()
                    chain.eq = [gain if j == i else 0 for j in range(len(BANDS))]
                    x = sine(freq)
                    self.assertAlmostEqual(level_db(run(chain, x)) - level_db(x), gain, delta=0.3)

    def test_bypass_and_rumble(self):
        chain = Chain()
        chain.eq, chain.eq_on = [12] * 10, False
        self.assertAlmostEqual(level_db(run(chain, sine(1000))), level_db(sine(1000)), delta=0.05)
        chain = Chain()
        chain.rumble = True
        self.assertLess(level_db(run(chain, sine(8, 2))) - level_db(sine(8, 2)), -15)

    def test_limiter_never_overshoots(self):
        x = np.random.default_rng(1).normal(0, 0.1, (RATE, 2)).astype(np.float32)
        x[20000:20010] = 8
        x[30000:36000] *= 30
        self.assertLessEqual(np.abs(run(Chain(), x)).max(), CEILING + 1e-5)


class JitterBufferTest(unittest.TestCase):
    def test_absorbs_clock_drift_without_gaps(self):
        for ppm in (-500, 500):
            with self.subTest(ppm=ppm):
                buf, x = JitterBuffer(2880), sine(440, 122, 0.5)
                out, due, pos = [], 0.0, 0
                for _ in range(6000):
                    due += 960 * (1 + ppm / 1e6)
                    while pos + 480 <= due:
                        buf.write(x[pos:pos + 480])
                        pos += 480
                    out.append(buf.read(960))
                y = np.concatenate(out)[RATE:, 0]
                # A gap or splice would jump further than the sine's own slope.
                self.assertLess(np.abs(np.diff(y)).max(), 0.5 * 2 * np.pi * 440 / RATE * 1.1)
                self.assertGreater(np.sqrt(np.mean(y**2)), 0.35)


class SpectrumTest(unittest.TestCase):
    def test_peak_lands_in_the_right_band(self):
        for freq in (60, 1000, 10000):
            s, x = Spectrum(), sine(freq, 0.2, 0.5)
            for i in range(0, len(x), BLOCK):
                s.push(x[i:i + BLOCK])
            bands = s.bands()
            i = int(np.argmax(bands))
            self.assertTrue(s.freqs[i] * 0.85 < freq < s.freqs[i + 1] * 1.15, (freq, i))
            self.assertAlmostEqual(bands[i], -6, delta=1.5)


if __name__ == "__main__":
    unittest.main()
