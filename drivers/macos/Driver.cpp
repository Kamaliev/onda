#include "Timeline.hpp"
#include <aspl/Driver.hpp>
#include <CoreAudio/AudioServerPlugIn.h>

namespace {
class VirtualMic final : public aspl::ControlRequestHandler, public aspl::IORequestHandler {
    Timeline audio;
public:
    OSStatus OnStartIO() override {
        audio.reset();
        return noErr;
    }
    void OnReadClientInput(const std::shared_ptr<aspl::Client>&,
        const std::shared_ptr<aspl::Stream>&, Float64, Float64 time,
        void* data, UInt32 bytes) override {
        audio.read(int64_t(time), static_cast<int16_t*>(data), bytes / sizeof(int16_t));
    }
    void OnWriteMixedOutput(const std::shared_ptr<aspl::Stream>&,
        Float64, Float64 time, const void* data, UInt32 bytes) override {
        audio.write(int64_t(time), static_cast<const int16_t*>(data), bytes / sizeof(int16_t));
    }
};

auto createDriver() {
    auto context = std::make_shared<aspl::Context>();
    aspl::DeviceParameters p;
    p.Name = "Onda Mic";
    p.Manufacturer = "Onda";
    p.DeviceUID = "local.rustcuster.microphone.v1";
    p.ModelUID = "local.rustcuster.virtual";
    p.SampleRate = 48000;
    p.ChannelCount = 1;
    p.CanBeDefaultForSystemSounds = false;
    p.ZeroTimeStampPeriod = 4096;
    auto device = std::make_shared<aspl::Device>(context, p);
    device->AddStreamAsync(aspl::Direction::Input);
    device->AddStreamAsync(aspl::Direction::Output);
    auto mic = std::make_shared<VirtualMic>();
    device->SetControlHandler(mic);
    device->SetIOHandler(mic);
    auto plugin = std::make_shared<aspl::Plugin>(context);
    plugin->AddDevice(device);
    return std::make_shared<aspl::Driver>(context, plugin);
}
}

extern "C" void* RustCusterFactory(CFAllocatorRef, CFUUIDRef type) {
    if (!type || !CFEqual(type, kAudioServerPlugInTypeUUID)) return nullptr;
    static const auto driver = createDriver();
    return driver->GetReference();
}
