// The microphones and the sound of the computer. Each stream gives 16 kHz mono.
//
// Core Audio calls `on_sound` on its own thread. That function only copies numbers into a ring: it never waits and
// takes no memory. The worker of Moustache reads the ring.
#import "moustache_mac.h"
#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <CoreAudio/CoreAudio.h>
#include <stdatomic.h>
#include <unistd.h>

static AudioObjectPropertyAddress at(AudioObjectPropertySelector selector, AudioObjectPropertyScope scope) {
    return (AudioObjectPropertyAddress){selector, scope, kAudioObjectPropertyElementMain};
}

static bool read_value(AudioObjectID object, AudioObjectPropertySelector selector, AudioObjectPropertyScope scope, void *out, UInt32 size) {
    AudioObjectPropertyAddress address = at(selector, scope);
    UInt32 got = size;
    return AudioObjectGetPropertyData(object, &address, 0, NULL, &got, out) == noErr && got == size;
}

static NSString *read_text(AudioObjectID object, AudioObjectPropertySelector selector) {
    CFStringRef text = NULL;
    if (!read_value(object, selector, kAudioObjectPropertyScopeGlobal, &text, sizeof text) || !text) return @"";
    return CFBridgingRelease(text);
}

/// The ids in a list of Core Audio.
static NSArray<NSNumber *> *read_objects(AudioObjectPropertySelector selector) {
    AudioObjectPropertyAddress address = at(selector, kAudioObjectPropertyScopeGlobal);
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &address, 0, NULL, &size) != noErr || size == 0) return @[];
    NSMutableData *bytes = [NSMutableData dataWithLength:size];
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, bytes.mutableBytes) != noErr) return @[];
    NSMutableArray *out = [NSMutableArray array];
    const AudioObjectID *ids = bytes.bytes;
    for (UInt32 i = 0; i < size / sizeof(AudioObjectID); i++) [out addObject:@(ids[i])];
    return out;
}

static bool has_input(AudioObjectID device) {
    AudioObjectPropertyAddress address = at(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput);
    UInt32 size = 0;
    return AudioObjectGetPropertyDataSize(device, &address, 0, NULL, &size) == noErr && size > 0;
}

static AudioObjectID standard_device(bool input) {
    AudioObjectID device = kAudioObjectUnknown;
    read_value(kAudioObjectSystemObject, input ? kAudioHardwarePropertyDefaultInputDevice : kAudioHardwarePropertyDefaultOutputDevice,
               kAudioObjectPropertyScopeGlobal, &device, sizeof device);
    return device;
}

/// The chosen microphone, or the one of macOS when that is not there.
static AudioObjectID wanted_microphone(NSString *chosen) {
    if (chosen.length) {
        for (NSNumber *one in read_objects(kAudioHardwarePropertyDevices)) {
            if ([read_text(one.unsignedIntValue, kAudioDevicePropertyDeviceUID) isEqualToString:chosen] && has_input(one.unsignedIntValue)) return one.unsignedIntValue;
        }
    }
    return standard_device(true);
}

/// The microphones: id, tab, name.
int64_t moustache_platform_mac_microphones(uint8_t *out, size_t room) {
    @autoreleasepool {
        NSMutableArray *lines = [NSMutableArray array];
        for (NSNumber *one in read_objects(kAudioHardwarePropertyDevices)) {
            AudioObjectID device = one.unsignedIntValue;
            UInt32 hidden = 0;
            read_value(device, kAudioDevicePropertyIsHidden, kAudioObjectPropertyScopeGlobal, &hidden, sizeof hidden);
            if (hidden || !has_input(device)) continue;
            NSString *uid = moustache_field(read_text(device, kAudioDevicePropertyDeviceUID));
            NSString *name = moustache_field(read_text(device, kAudioObjectPropertyName));
            if (uid.length && name.length && ![uid hasPrefix:@"com.moustache."]) [lines addObject:[NSString stringWithFormat:@"%@\t%@", uid, name]];
        }
        return moustache_give([lines componentsJoinedByString:@"\n"], out, room);
    }
}

/// The device that a stream must use now. 0 when there is none. `source` is 0 for the microphone and 1 for the speakers.
uint32_t moustache_platform_mac_wanted_device(uint32_t source, const uint8_t *chosen, size_t count) {
    @autoreleasepool { return source == 0 ? wanted_microphone(moustache_text(chosen, count)) : standard_device(false); }
}

/// 1 when the microphone is muted, and 0 when it is not. Some microphones have no switch.
int32_t moustache_platform_mac_muted(const uint8_t *chosen, size_t count) {
    @autoreleasepool {
        AudioObjectID device = wanted_microphone(moustache_text(chosen, count));
        if (device == kAudioObjectUnknown) return MOUSTACHE_NOT_FOUND;
        UInt32 muted = 0;
        return read_value(device, kAudioDevicePropertyMute, kAudioObjectPropertyScopeInput, &muted, sizeof muted) ? (muted ? 1 : 0) : MOUSTACHE_NOT_IMPLEMENTED;
    }
}

int32_t moustache_platform_mac_mute(const uint8_t *chosen, size_t count, uint32_t muted) {
    @autoreleasepool {
        AudioObjectID device = wanted_microphone(moustache_text(chosen, count));
        if (device == kAudioObjectUnknown) return MOUSTACHE_NOT_FOUND;
        AudioObjectPropertyAddress address = at(kAudioDevicePropertyMute, kAudioObjectPropertyScopeInput);
        UInt32 value = muted ? 1 : 0;
        return moustache_error(AudioObjectSetPropertyData(device, &address, 0, NULL, sizeof value, &value));
    }
}

/// The programs with sound now: process, tab, bundle. `source` is 0 for programs that record and 1 for programs that play.
int64_t moustache_platform_mac_sound_users(uint32_t source, uint8_t *out, size_t room) {
    @autoreleasepool {
        NSMutableArray *lines = [NSMutableArray array];
        AudioObjectPropertySelector runs = source == 0 ? kAudioProcessPropertyIsRunningInput : kAudioProcessPropertyIsRunningOutput;
        for (NSNumber *one in read_objects(kAudioHardwarePropertyProcessObjectList)) {
            AudioObjectID object = one.unsignedIntValue;
            UInt32 active = 0;
            pid_t process = 0;
            if (!read_value(object, runs, kAudioObjectPropertyScopeGlobal, &active, sizeof active) || !active) continue;
            if (!read_value(object, kAudioProcessPropertyPID, kAudioObjectPropertyScopeGlobal, &process, sizeof process)) continue;
            [lines addObject:[NSString stringWithFormat:@"%d\t%@", process, moustache_field(read_text(object, kAudioProcessPropertyBundleID))]];
        }
        return moustache_give([lines componentsJoinedByString:@"\n"], out, room);
    }
}

// Streams.

typedef struct {
    AudioObjectID device;
    /// Only for the sound of the computer.
    AudioObjectID tap;
    AudioDeviceIOProcID proc;
    AudioConverterRef converter;
    double rate;
    float *ring;
    float *piece;
    /// A power of two.
    uint32_t room;
    _Atomic uint64_t written;
    uint64_t taken;
} moustache_stream;

enum { PIECE = 4096 };

static OSStatus on_sound(AudioObjectID device, const AudioTimeStamp *now, const AudioBufferList *input, const AudioTimeStamp *input_time,
                         AudioBufferList *output, const AudioTimeStamp *output_time, void *context) {
    (void)device; (void)now; (void)input_time; (void)output; (void)output_time;
    moustache_stream *stream = context;
    // The first two channels, in one buffer or in two.
    const float *channels[2] = {NULL, NULL};
    uint32_t steps[2] = {1, 1}, frames = 0, count = 0;
    for (UInt32 b = 0; b < input->mNumberBuffers && count < 2; b++) {
        const AudioBuffer *buffer = &input->mBuffers[b];
        if (!buffer->mData || buffer->mNumberChannels == 0) continue;
        uint32_t here = buffer->mDataByteSize / (uint32_t)(sizeof(float) * buffer->mNumberChannels);
        if (count > 0 && here != frames) continue;
        frames = here;
        for (UInt32 c = 0; c < buffer->mNumberChannels && count < 2; c++) {
            channels[count] = (const float *)buffer->mData + c;
            steps[count++] = buffer->mNumberChannels;
        }
    }
    if (count == 0) return noErr;
    uint64_t place = atomic_load_explicit(&stream->written, memory_order_relaxed);
    for (uint32_t i = 0; i < frames; i++) {
        float sum = channels[0][i * steps[0]];
        if (count == 2) sum = (sum + channels[1][i * steps[1]]) * 0.5f;
        stream->ring[(place + i) & (stream->room - 1)] = sum;
    }
    atomic_store_explicit(&stream->written, place + frames, memory_order_release);
    return noErr;
}

static void close_stream(moustache_stream *stream) {
    if (stream->proc) {
        AudioDeviceStop(stream->device, stream->proc);
        AudioDeviceDestroyIOProcID(stream->device, stream->proc);
    }
    if (stream->tap) {
        if (stream->device) AudioHardwareDestroyAggregateDevice(stream->device);
        AudioHardwareDestroyProcessTap(stream->tap);
    }
    if (stream->converter) AudioConverterDispose(stream->converter);
    free(stream->ring);
    free(stream->piece);
    free(stream);
}

static AudioObjectID own_process_object(void) {
    for (NSNumber *one in read_objects(kAudioHardwarePropertyProcessObjectList)) {
        pid_t process = 0;
        if (read_value(one.unsignedIntValue, kAudioProcessPropertyPID, kAudioObjectPropertyScopeGlobal, &process, sizeof process) && process == getpid()) return one.unsignedIntValue;
    }
    return kAudioObjectUnknown;
}

// A private device that carries the sound of all programs except Moustache. The user still hears everything.
API_AVAILABLE(macos(14.4))
static OSStatus open_tap(moustache_stream *stream) {
    AudioObjectID own = own_process_object();
    CATapDescription *tap = [[CATapDescription alloc] initStereoGlobalTapButExcludeProcesses:own == kAudioObjectUnknown ? @[] : @[ @(own) ]];
    tap.name = @"Moustache";
    tap.privateTap = YES;
    tap.muteBehavior = CATapUnmuted;
    OSStatus status = AudioHardwareCreateProcessTap(tap, &stream->tap);
    if (status != noErr) return status;
    NSDictionary *form = @{
        @kAudioAggregateDeviceNameKey : @"Moustache",
        @kAudioAggregateDeviceUIDKey : [@"com.moustache.tap." stringByAppendingString:NSUUID.UUID.UUIDString],
        @kAudioAggregateDeviceIsPrivateKey : @YES,
        @kAudioAggregateDeviceTapAutoStartKey : @YES,
        @kAudioAggregateDeviceTapListKey : @[ @{@kAudioSubTapUIDKey : tap.UUID.UUIDString, @kAudioSubTapDriftCompensationKey : @YES} ],
    };
    return AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)form, &stream->device);
}

static double rate_of(moustache_stream *stream) {
    if (stream->tap) {
        AudioStreamBasicDescription format = {0};
        if (read_value(stream->tap, kAudioTapPropertyFormat, kAudioObjectPropertyScopeGlobal, &format, sizeof format)) return format.mSampleRate;
    }
    Float64 rate = 0;
    read_value(stream->device, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, &rate, sizeof rate);
    return rate;
}

static AudioStreamBasicDescription mono(double rate) {
    return (AudioStreamBasicDescription){.mSampleRate = rate, .mFormatID = kAudioFormatLinearPCM, .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
                                         .mBytesPerPacket = 4, .mFramesPerPacket = 1, .mBytesPerFrame = 4, .mChannelsPerFrame = 1, .mBitsPerChannel = 32};
}

static _Atomic bool g_ends;

/// Moustache ends, so no worker waits for an answer of the user any more.
void moustache_platform_mac_stop_waiting(void) { atomic_store(&g_ends, true); }

// The first use of the microphone shows the question of macOS. The worker waits for the answer, or for the end.
static bool may_use_microphone(void) {
    AVAuthorizationStatus status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    if (status == AVAuthorizationStatusNotDetermined) {
        dispatch_semaphore_t answered = dispatch_semaphore_create(0);
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) { (void)granted; dispatch_semaphore_signal(answered); }];
        while (!atomic_load(&g_ends) && dispatch_semaphore_wait(answered, dispatch_time(DISPATCH_TIME_NOW, 100 * NSEC_PER_MSEC)) != 0) {}
        status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    }
    return status == AVAuthorizationStatusAuthorized;
}

/// Opens a stream. `source` is 0 for the microphone and 1 for the sound of the computer.
int32_t moustache_platform_mac_sound_open(uint32_t source, const uint8_t *chosen, size_t count, uint64_t *handle) {
    *handle = 0;
    @autoreleasepool {
        if (source == 0 && !may_use_microphone()) return MOUSTACHE_ACCESS_DENIED;
        moustache_stream *stream = calloc(1, sizeof *stream);
        if (!stream) return MOUSTACHE_FAILED;
        OSStatus status = noErr;
        if (source == 0) {
            stream->device = wanted_microphone(moustache_text(chosen, count));
            if (stream->device == kAudioObjectUnknown) { close_stream(stream); return MOUSTACHE_NOT_FOUND; }
        } else if (@available(macOS 14.4, *)) {
            status = open_tap(stream);
        } else {
            status = MOUSTACHE_NOT_IMPLEMENTED;
        }
        if (status == noErr) {
            stream->rate = rate_of(stream);
            if (stream->rate < 8000) status = MOUSTACHE_DEVICE_GONE;
        }
        if (status == noErr) {
            // At least two seconds, as on Windows.
            stream->room = 1u << 16;
            while (stream->room < stream->rate * 2) stream->room <<= 1;
            stream->ring = calloc(stream->room, sizeof(float));
            stream->piece = calloc(PIECE, sizeof(float));
            if (!stream->ring || !stream->piece) status = MOUSTACHE_FAILED;
        }
        if (status == noErr) {
            AudioStreamBasicDescription from = mono(stream->rate), to = mono(16000);
            status = AudioConverterNew(&from, &to, &stream->converter);
        }
        if (status == noErr) {
            UInt32 quality = kAudioConverterQuality_High;
            AudioConverterSetProperty(stream->converter, kAudioConverterSampleRateConverterQuality, sizeof quality, &quality);
            status = AudioDeviceCreateIOProcID(stream->device, on_sound, stream, &stream->proc);
        }
        if (status == noErr) status = AudioDeviceStart(stream->device, stream->proc);
        if (status != noErr) { close_stream(stream); return moustache_error(status); }
        *handle = (uint64_t)(uintptr_t)stream;
        return 0;
    }
}

enum { NO_MORE_NOW = 'more' };

static OSStatus give_sound(AudioConverterRef converter, UInt32 *packets, AudioBufferList *data, AudioStreamPacketDescription **descriptions, void *context) {
    (void)converter; (void)descriptions;
    moustache_stream *stream = context;
    uint64_t written = atomic_load_explicit(&stream->written, memory_order_acquire);
    // A worker that was away too long loses the oldest sound.
    if (written - stream->taken > stream->room) stream->taken = written - stream->room / 2;
    uint32_t count = (uint32_t)MIN((uint64_t)MIN(*packets, PIECE), written - stream->taken);
    for (uint32_t i = 0; i < count; i++) stream->piece[i] = stream->ring[(stream->taken + i) & (stream->room - 1)];
    stream->taken += count;
    data->mNumberBuffers = 1;
    data->mBuffers[0] = (AudioBuffer){.mNumberChannels = 1, .mDataByteSize = count * 4, .mData = stream->piece};
    *packets = count;
    return count == 0 ? NO_MORE_NOW : noErr;
}

/// The next samples at 16 kHz. 0 when there is nothing now, and an error when the device is gone or changed.
int64_t moustache_platform_mac_sound_read(uint64_t handle, float *out, size_t room) {
    if (!handle) return MOUSTACHE_DEVICE_GONE;
    moustache_stream *stream = (moustache_stream *)(uintptr_t)handle;
    UInt32 frames = (UInt32)MIN(room, 65536);
    AudioBufferList list = {.mNumberBuffers = 1, .mBuffers = {{.mNumberChannels = 1, .mDataByteSize = frames * 4, .mData = out}}};
    OSStatus status = AudioConverterFillComplexBuffer(stream->converter, give_sound, stream, &frames, &list, NULL);
    if (status != noErr && status != NO_MORE_NOW) return moustache_error(status);
    if (frames > 0) return frames;
    UInt32 alive = 0;
    if (!read_value(stream->device, kAudioDevicePropertyDeviceIsAlive, kAudioObjectPropertyScopeGlobal, &alive, sizeof alive) || !alive) return MOUSTACHE_DEVICE_GONE;
    return rate_of(stream) == stream->rate ? 0 : MOUSTACHE_DEVICE_GONE;
}

void moustache_platform_mac_sound_close(uint64_t handle) {
    if (!handle) return;
    @autoreleasepool { close_stream((moustache_stream *)(uintptr_t)handle); }
}

// Media files.

@interface MoustacheMedia : NSObject
@property(strong) AVAssetReader *reader;
@property(strong) AVAssetReaderOutput *output;
@property(strong) NSMutableData *left;
@end
@implementation MoustacheMedia
@end

/// Opens the sound of a file. The error is `MOUSTACHE_NOT_IMPLEMENTED` when macOS cannot read this kind of file.
int32_t moustache_platform_mac_media_open(const uint8_t *path, size_t count, uint64_t *handle) {
    *handle = 0;
    @autoreleasepool {
        AVURLAsset *file = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithPath:moustache_text(path, count)] options:nil];
        __block AVAssetTrack *track = nil;
        dispatch_semaphore_t loaded = dispatch_semaphore_create(0);
        [file loadTracksWithMediaType:AVMediaTypeAudio completionHandler:^(NSArray<AVAssetTrack *> *tracks, NSError *error) {
            (void)error;
            track = tracks.firstObject;
            dispatch_semaphore_signal(loaded);
        }];
        dispatch_semaphore_wait(loaded, DISPATCH_TIME_FOREVER);
        if (!track) return MOUSTACHE_NOT_IMPLEMENTED;
        MoustacheMedia *media = [[MoustacheMedia alloc] init];
        media.reader = [AVAssetReader assetReaderWithAsset:file error:NULL];
        media.output = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:track outputSettings:@{
            AVFormatIDKey : @(kAudioFormatLinearPCM), AVSampleRateKey : @16000, AVNumberOfChannelsKey : @1, AVLinearPCMBitDepthKey : @32,
            AVLinearPCMIsFloatKey : @YES, AVLinearPCMIsBigEndianKey : @NO, AVLinearPCMIsNonInterleaved : @NO,
        }];
        if (!media.reader || ![media.reader canAddOutput:media.output]) return MOUSTACHE_NOT_IMPLEMENTED;
        [media.reader addOutput:media.output];
        if (![media.reader startReading]) return MOUSTACHE_NOT_IMPLEMENTED;
        media.left = [NSMutableData data];
        *handle = (uint64_t)(uintptr_t)CFBridgingRetain(media);
        return 0;
    }
}

/// The next samples. 0 at the end of the file.
int64_t moustache_platform_mac_media_read(uint64_t handle, float *out, size_t room) {
    if (!handle) return MOUSTACHE_FAILED;
    @autoreleasepool {
        MoustacheMedia *media = (__bridge MoustacheMedia *)(void *)(uintptr_t)handle;
        while (media.left.length == 0) {
            CMSampleBufferRef sound = [media.output copyNextSampleBuffer];
            if (!sound) return media.reader.status == AVAssetReaderStatusCompleted ? 0 : MOUSTACHE_FAILED;
            CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sound);
            size_t bytes = block ? CMBlockBufferGetDataLength(block) : 0;
            if (bytes > 0) {
                media.left.length = bytes;
                CMBlockBufferCopyDataBytes(block, 0, bytes, media.left.mutableBytes);
            }
            CFRelease(sound);
        }
        size_t bytes = MIN(media.left.length, room * sizeof(float));
        memcpy(out, media.left.bytes, bytes);
        [media.left replaceBytesInRange:NSMakeRange(0, bytes) withBytes:NULL length:0];
        return (int64_t)(bytes / sizeof(float));
    }
}

void moustache_platform_mac_media_close(uint64_t handle) {
    if (!handle) return;
    @autoreleasepool {
        MoustacheMedia *media = CFBridgingRelease((void *)(uintptr_t)handle);
        [media.reader cancelReading];
    }
}
