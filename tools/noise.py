#!/usr/bin/env python3
"""Writes EldenQuality/shaders/rays/noise.bin: 64 x 64 blue noise, four independent 16-bit channels (void and cluster)."""
import numpy as np

N, SIGMA = 64, 1.9
rng = np.random.default_rng(7)
x = np.minimum(np.arange(N), N - np.arange(N)).astype(np.float64)
kernel = np.exp(-(x[:, None] ** 2 + x[None, :] ** 2) / (2 * SIGMA ** 2))


def shifted(i):
    return np.roll(np.roll(kernel, i // N, 0), i % N, 1).ravel()


def channel():
    start = N * N // 10
    on = np.zeros(N * N, bool)
    on[rng.choice(N * N, start, replace=False)] = True
    energy = sum(shifted(i) for i in np.flatnonzero(on))
    while True:
        cluster = np.argmax(np.where(on, energy, -np.inf))
        on[cluster] = False
        energy -= shifted(cluster)
        void = np.argmin(np.where(on, np.inf, energy))
        on[void] = True
        energy += shifted(void)
        if void == cluster:
            break
    rank = np.zeros(N * N)
    first, e = on.copy(), energy.copy()
    for r in range(start - 1, -1, -1):
        i = np.argmax(np.where(first, e, -np.inf))
        first[i] = False
        e -= shifted(i)
        rank[i] = r
    for r in range(start, N * N):
        i = np.argmin(np.where(on, np.inf, energy))
        on[i] = True
        energy += shifted(i)
        rank[i] = r
    return (rank + 0.5) / (N * N)


data = np.stack([channel() for _ in range(4)], -1).reshape(N, N, 4)
(data * 65535 + 0.5).astype('<u2').tofile('EldenQuality/shaders/rays/noise.bin')
