#include "Timeline.hpp"
#include <array>
#include <cassert>
#include <CoreAudio/AudioServerPlugIn.h>
#include <dlfcn.h>
int main(int argc, char** argv) {
    Timeline audio;
    audio.reset();
    std::array<int16_t,480> input{}, output{};
    for(int i=0;i<480;i++) input[i]=i-240;
    for(int t : {-50, 16300, 48000}) {
        audio.write(t,input.data(),480);
        audio.read(t,output.data(),160);
        audio.read(t+160,output.data()+160,320);
        assert(output==input);
        audio.read(t,output.data(),480);
        assert(output==input);
        audio.read(t+16384,output.data(),480);
        for(auto sample: output) assert(sample==0);
    }
    audio.reset();
    audio.read(48000,output.data(),480);
    for(auto sample: output) assert(sample==0);
    assert(argc==2);
    auto handle=dlopen(argv[1],RTLD_NOW);
    assert(handle);
    auto factory=reinterpret_cast<CFPlugInFactoryFunction>(dlsym(handle,"RustCusterFactory"));
    assert(factory && !factory(nullptr,nullptr));
    auto driver=static_cast<AudioServerPlugInDriverRef>(factory(nullptr,kAudioServerPlugInTypeUUID));
    assert(driver && *driver);
    auto& api=**driver;
    auto property=[&](AudioObjectID id, UInt32 selector, UInt32 scope, auto& value){
        AudioObjectPropertyAddress addr{selector,scope,0};
        UInt32 size=0;
        assert(api.GetPropertyData(driver,id,0,&addr,0,nullptr,sizeof(value),&size,&value)==noErr);
        assert(size==sizeof(value));
    };
    AudioObjectID device=0, capture=0, render=0;
    property(kAudioObjectPlugInObject,kAudioPlugInPropertyDeviceList,kAudioObjectPropertyScopeGlobal,device);
    property(device,kAudioDevicePropertyStreams,kAudioObjectPropertyScopeInput,capture);
    property(device,kAudioDevicePropertyStreams,kAudioObjectPropertyScopeOutput,render);
    assert(capture && render && capture!=render);
    for(auto id : {capture, render}) {
        AudioStreamBasicDescription fmt{};
        property(id,kAudioStreamPropertyPhysicalFormat,kAudioObjectPropertyScopeGlobal,fmt);
        assert(fmt.mChannelsPerFrame==1 && fmt.mSampleRate==48000 && fmt.mBytesPerFrame==2);
    }
    AudioServerPlugInIOCycleInfo cycle{};
    cycle.mOutputTime.mSampleTime=8192;
    cycle.mInputTime.mSampleTime=8192;
    assert(api.StartIO(driver,device,1)==noErr);
    assert(api.DoIOOperation(driver,device,render,1,kAudioServerPlugInIOOperationWriteMix,480,&cycle,input.data(),nullptr)==noErr);
    assert(api.DoIOOperation(driver,device,capture,1,kAudioServerPlugInIOOperationReadInput,480,&cycle,output.data(),nullptr)==noErr);
    assert(input==output);
    assert(api.StopIO(driver,device,1)==noErr);
    assert(api.StartIO(driver,device,1)==noErr);
    assert(api.DoIOOperation(driver,device,capture,1,kAudioServerPlugInIOOperationReadInput,480,&cycle,output.data(),nullptr)==noErr);
    for(auto sample: output) assert(sample==0);
    assert(api.StopIO(driver,device,1)==noErr);
}
