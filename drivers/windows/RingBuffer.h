#pragma once
#include "Globals.h"
#include "AudioQueue.hpp"

// Owned by the nonpaged adapter, shared by its WaveRT render and capture pins.
class RingBuffer {
    KSPIN_LOCK lock;
    AudioBus queue;
public:
    RingBuffer() { KeInitializeSpinLock(&lock); }
    void SetRunning(bool capture, bool running) {
        KIRQL irql;
        KeAcquireSpinLock(&lock, &irql);
        queue.setRunning(capture, running);
        KeReleaseSpinLock(&lock, irql);
    }
    void Put(const BYTE* src, SIZE_T bytes) {
        KIRQL irql;
        KeAcquireSpinLock(&lock, &irql);
        queue.push(src, bytes);
        KeReleaseSpinLock(&lock, irql);
    }
    void Take(BYTE* dst, SIZE_T bytes) {
        KIRQL irql;
        KeAcquireSpinLock(&lock, &irql);
        queue.pull(dst, bytes);
        KeReleaseSpinLock(&lock, irql);
    }
};
