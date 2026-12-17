// Compile against the macOS SDK to check Rust's ABI from outside the plugin.
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef AudioServerPlugInDriverRef Driver;
typedef AudioObjectPropertyAddress Address;
static AudioObjectID device, input, output;
static unsigned notifications;

static OSStatus changed(AudioServerPlugInHostRef host, AudioObjectID id, UInt32 count,
                        const Address *addresses) {
    assert(host && id == input && count == 1);
    assert(addresses[0].mSelector == kAudioStreamPropertyIsActive);
    notifications++;
    return 0;
}

static void read_property(Driver driver, AudioObjectID id, UInt32 selector,
                          UInt32 scope, UInt32 size, void *data) {
    Address address = {selector, scope, kAudioObjectPropertyElementMain};
    assert((*driver)->HasProperty(driver, id, 0, &address));
    UInt32 bytes = 0;
    assert(!(*driver)->GetPropertyDataSize(driver, id, 0, &address, 0, NULL, &bytes));
    assert(bytes == size);
    bytes = 0;
    assert(!(*driver)->GetPropertyData(driver, id, 0, &address, 0, NULL, size, &bytes, data));
    assert(bytes == size);
}

static UInt32 number(Driver driver, AudioObjectID id, UInt32 selector, UInt32 scope) {
    UInt32 value;
    read_property(driver, id, selector, scope, sizeof(value), &value);
    return value;
}

static void properties(Driver driver) {
    const UInt32 global = kAudioObjectPropertyScopeGlobal;
    const UInt32 in = kAudioObjectPropertyScopeInput, out = kAudioObjectPropertyScopeOutput;
    const AudioObjectID plugin = kAudioObjectPlugInObject;
    device = number(driver, plugin, kAudioPlugInPropertyDeviceList, global);
    assert(number(driver, device, kAudioObjectPropertyClass, global) == kAudioDeviceClassID);
    CFStringRef uid;
    read_property(driver, device, kAudioDevicePropertyDeviceUID, global, sizeof(uid), &uid);
    assert(CFEqual(uid, CFSTR("io.insen.microphone")));
    Address lookup = {kAudioPlugInPropertyTranslateUIDToDevice, global, 0};
    UInt32 translated = 0, bytes = 0;
    assert(!(*driver)->GetPropertyData(driver, plugin, 0, &lookup, sizeof(uid), &uid,
                                      sizeof(translated), &bytes, &translated));
    assert(bytes == sizeof(translated) && translated == device);
    CFRelease(uid);
    uid = CFSTR("unrelated.device");
    assert(!(*driver)->GetPropertyData(driver, plugin, 0, &lookup, sizeof(uid), &uid,
                                      sizeof(translated), &bytes, &translated));
    assert(translated == kAudioObjectUnknown);
    assert(number(driver, device, kAudioDevicePropertyDeviceCanBeDefaultDevice, in) == 1);
    assert(number(driver, device, kAudioDevicePropertyDeviceCanBeDefaultDevice, out) == 0);
    assert(number(driver, device, kAudioDevicePropertyDeviceCanBeDefaultSystemDevice, out) == 0);
    input = number(driver, device, kAudioDevicePropertyStreams, in);
    output = number(driver, device, kAudioDevicePropertyStreams, out);
    assert(input != output);
    assert(number(driver, input, kAudioStreamPropertyDirection, global) == 1);
    assert(number(driver, output, kAudioStreamPropertyDirection, global) == 0);
    AudioStreamBasicDescription a, b;
    read_property(driver, input, kAudioStreamPropertyVirtualFormat, global, sizeof(a), &a);
    read_property(driver, output, kAudioStreamPropertyPhysicalFormat, global, sizeof(b), &b);
    assert(!memcmp(&a, &b, sizeof(a)));
    assert(a.mSampleRate == 48000 && a.mChannelsPerFrame == 2 && a.mBytesPerFrame == 8);
    assert(a.mFormatID == kAudioFormatLinearPCM && a.mFormatFlags == kAudioFormatFlagsNativeFloatPacked);
    Address active = {kAudioStreamPropertyIsActive, global, 0};
    Boolean writable = false;
    assert(!(*driver)->IsPropertySettable(driver, input, 0, &active, &writable) && writable);
    for (UInt32 state = 0; state <= 1; ++state) {
        assert(!(*driver)->SetPropertyData(driver, input, 0, &active, 0, NULL, sizeof(state), &state));
        assert(number(driver, input, kAudioStreamPropertyIsActive, global) == state);
    }
    assert(notifications == 2);
}

static void perform(Driver driver, UInt32 client, UInt32 operation,
                    const AudioServerPlugInIOCycleInfo *cycle, float *frames) {
    AudioObjectID stream = operation == kAudioServerPlugInIOOperationReadInput ? input : output;
    Boolean supported, inPlace;
    assert(!(*driver)->WillDoIOOperation(driver, device, client, operation, &supported, &inPlace));
    assert(supported && inPlace);
    assert(!(*driver)->BeginIOOperation(driver, device, client, operation, 4, cycle));
    assert(!(*driver)->DoIOOperation(driver, device, stream, client, operation, 4, cycle, frames, NULL));
    assert(!(*driver)->EndIOOperation(driver, device, client, operation, 4, cycle));
}

static void loopback(Driver driver) {
    const UInt32 read = kAudioServerPlugInIOOperationReadInput;
    const UInt32 write = kAudioServerPlugInIOOperationWriteMix;
    const UInt32 global = kAudioObjectPropertyScopeGlobal;
    UInt32 period = number(driver, device, kAudioDevicePropertyZeroTimeStampPeriod, global);
    assert(period >= 10923);
    assert(!(*driver)->StartIO(driver, device, 1));
    assert(!(*driver)->StartIO(driver, device, 2));
    Float64 sample;
    UInt64 host, seed;
    assert(!(*driver)->GetZeroTimeStamp(driver, device, 1, &sample, &host, &seed));
    assert(host && seed && sample >= 0 && (UInt64)sample % period == 0);

    float signal[] = {1, -1, 0.5f, -0.5f, 0.125f, -0.125f, 0, 0.3f};
    float silence[8] = {0}, buffer[8] = {1};
    AudioServerPlugInIOCycleInfo cycle = {0};
    cycle.mInputTime.mSampleTime = 100;
    cycle.mOutputTime.mSampleTime = period - 2;
    perform(driver, 1, read, &cycle, buffer);
    assert(!memcmp(buffer, silence, sizeof(buffer)));
    perform(driver, 1, write, &cycle, signal);
    cycle.mInputTime.mSampleTime = period - 2;
    cycle.mOutputTime.mSampleTime += 4;
    for (int i = 1; i <= 2; ++i) {
        memset(buffer, 0, sizeof(buffer));
        perform(driver, i, read, &cycle, buffer);
        assert(!memcmp(buffer, signal, sizeof(buffer)));
    }
    assert(!(*driver)->StopIO(driver, device, 1));
    assert(number(driver, device, kAudioDevicePropertyDeviceIsRunning, global));
    cycle.mInputTime.mSampleTime += period;
    perform(driver, 2, read, &cycle, buffer);
    assert(!memcmp(buffer, silence, sizeof(buffer)));
    assert(!(*driver)->StopIO(driver, device, 2));
    assert(!number(driver, device, kAudioDevicePropertyDeviceIsRunning, global));

    assert(!(*driver)->StartIO(driver, device, 1));
    cycle.mInputTime.mSampleTime = period - 2;
    memset(buffer, 0xff, sizeof(buffer));
    perform(driver, 1, read, &cycle, buffer);
    assert(!memcmp(buffer, silence, sizeof(buffer)));
    assert(!(*driver)->StopIO(driver, device, 1));
}

int main(int argc, char **argv) {
    assert(argc == 2);
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)argv[1],
                                                          strlen(argv[1]), true);
    assert(url);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    assert(plugin);
    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    assert(factories && CFArrayGetCount(factories) == 1);
    CFUUIDRef factory = CFArrayGetValueAtIndex(factories, 0);
    Driver driver = CFPlugInInstanceCreate(NULL, factory, kAudioServerPlugInTypeUUID);
    if (!driver) {
        CFErrorRef error = NULL;
        CFBundleRef bundle = CFPlugInGetBundle(plugin);
        if (!CFBundleLoadExecutableAndReturnError(bundle, &error) && error) {
            CFShow(error);
            CFRelease(error);
        }
        fprintf(stderr, "Factory failed to create driver. Entry point: %p\n",
                CFBundleGetFunctionPointerForName(bundle, CFSTR("Insen_Create")));
        return 1;
    }
    void *interface = NULL;
    assert(!(*driver)->QueryInterface(driver, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID),
                                      &interface));
    assert(interface == driver && (*driver)->Release(driver) == 1);
    AudioServerPlugInHostInterface host = {.PropertiesChanged = changed};
    assert(!(*driver)->Initialize(driver, &host));
    properties(driver);
    loopback(driver);
    assert((*driver)->Release(driver) == 0);
    CFRelease(factories);
    CFRelease(plugin);
    CFRelease(url);
    puts("Insen HAL smoke test passed (CFPlugIn, properties, two clients, wraparound, silence, restart)");
}
