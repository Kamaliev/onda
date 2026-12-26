#pragma once
#include <atomic>
#include <cstdint>

// One output mix, many independent readers. Each mono sample carries the
// low 48 bits of its HAL sample time so silence never replays old audio.
class Timeline {
    static constexpr uint64_t count = 16384;
    static constexpr uint64_t mask = (uint64_t{1} << 48) - 1;
    static_assert(std::atomic<uint64_t>::is_always_lock_free);
    std::atomic<uint64_t> slots[count]{};
public:
    void reset() {
        for(auto& slot : slots) slot.store(0, std::memory_order_relaxed);
    }
    void write(int64_t start, const int16_t* in, uint32_t n) {
        for(uint32_t i=0; i<n; ++i) {
            uint64_t t = uint64_t(start) + i;
            slots[t % count].store((t << 16) | uint16_t(in[i]), std::memory_order_relaxed);
        }
    }
    void read(int64_t start, int16_t* out, uint32_t n) const {
        for(uint32_t i=0; i<n; ++i) {
            uint64_t t = uint64_t(start) + i;
            auto sample = slots[t % count].load(std::memory_order_relaxed);
            out[i] = (sample >> 16) == (t & mask) ? int16_t(sample) : 0;
        }
    }
};
