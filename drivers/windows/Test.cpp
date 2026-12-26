#include "AudioQueue.hpp"
#include <cassert>
#include <array>
int main() {
    AudioQueue q;
    std::array<unsigned char, 22000> samples{}, out{};
    for (size_t i=0;i<samples.size();++i) samples[i]=static_cast<unsigned char>(i*31);
    q.push(samples.data(), 16000);
    q.pull(out.data(), 8000);
    assert(!memcmp(samples.data(),out.data(),8000));
    q.push(samples.data()+16000,6000);
    q.pull(out.data(),out.size());
    assert(!memcmp(samples.data()+8000,out.data(),14000));
    for(size_t i=14000;i<out.size();++i) assert(!out[i]);
    q.push(samples.data(),samples.size());
    q.pull(out.data(),19200);
    assert(!memcmp(samples.data()+2800,out.data(),19200));
    q.push(samples.data(),4096);
    q.clear();
    q.pull(out.data(),out.size());
    for(auto byte: out) assert(!byte);

    AudioBus bus;
    for (bool captureFirst : {true, false}) {
        bus.setRunning(captureFirst, true);
        bus.push(samples.data(), 1920);
        bus.setRunning(!captureFirst, true);
        out.fill(1);
        bus.pull(out.data(), 1920);
        for (size_t i = 0; i < 1920; ++i) assert(!out[i]);
        bus.push(samples.data(), 1920);
        bus.setRunning(captureFirst, true);
        bus.pull(out.data(), 1920);
        assert(!memcmp(samples.data(), out.data(), 1920));
        bus.push(samples.data(), 1920);
        bus.setRunning(captureFirst, false);
        bus.setRunning(captureFirst, true);
        bus.pull(out.data(), 1920);
        for (size_t i = 0; i < 1920; ++i) assert(!out[i]);
        bus.setRunning(false, false);
        bus.setRunning(true, false);
    }
    // Two hours of 10 ms packets, with both ring wrap and repeated pauses.
    bus.setRunning(true, true);
    bus.setRunning(false, true);
    for (size_t i = 0; i < 720000; ++i) {
        const size_t offset = (i * 4) % 16000;
        const auto* src = samples.data() + offset;
        bus.push(src, 1920);
        if (i % 997 == 0) {
            bus.setRunning(false, false);
            bus.pull(out.data(), 1920);
            for (size_t j = 0; j < 1920; ++j) assert(!out[j]);
            bus.setRunning(false, true);
        } else {
            bus.pull(out.data(), 1920);
            assert(!memcmp(src, out.data(), 1920));
        }
    }
}
