#pragma once
#include <stddef.h>
#include <string.h>

// The WDK wrapper serializes calls. Every transfer contains complete stereo
// PCM16 frames. A late capture client receives only the most recent audio.
class AudioQueue {
    static constexpr size_t capacity = 19200; // 100 ms at 48 kHz
    unsigned char data[capacity];
    size_t head = 0;
    size_t used = 0;

    static size_t smaller(size_t a, size_t b) { return a < b ? a : b; }
public:
    void clear() { head = used = 0; }
    void push(const unsigned char* src, size_t bytes) {
        bytes -= bytes % 4;
        if (bytes > capacity) {
            src += bytes - capacity;
            bytes = capacity;
        }
        const size_t tail = (head + used) % capacity;
        const size_t first = smaller(bytes, capacity - tail);
        memcpy(data + tail, src, first);
        memcpy(data, src + first, bytes - first);
        used += bytes;
        if (used > capacity) {
            head = (head + used - capacity) % capacity;
            used = capacity;
        }
    }
    void pull(unsigned char* dst, size_t bytes) {
        const size_t take = smaller(used, bytes - bytes % 4);
        const size_t first = smaller(take, capacity - head);
        memcpy(dst, data + head, first);
        memcpy(dst + first, data, take - first);
        memset(dst + take, 0, bytes - take);
        head = (head + take) % capacity;
        used -= take;
    }
};

// One render pin and one capture pin share the queue. Access to this class
// is serialized by RingBuffer, including the state transitions.
class AudioBus {
    AudioQueue queue;
    bool captureRunning = false;
    bool renderRunning = false;
public:
    void setRunning(bool capture, bool running) {
        bool& pin = capture ? captureRunning : renderRunning;
        if (pin != running) {
            queue.clear();
            pin = running;
        }
    }
    void push(const unsigned char* src, size_t bytes) {
        if (renderRunning && captureRunning) queue.push(src, bytes);
    }
    void pull(unsigned char* dst, size_t bytes) {
        if (renderRunning && captureRunning) queue.pull(dst, bytes);
        else memset(dst, 0, bytes);
    }
};
