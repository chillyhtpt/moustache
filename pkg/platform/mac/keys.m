// The keys of all programs. macOS turns a slow event tap off, so the tap only asks the rules in Blood.
#import "moustache_mac.h"
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/hid/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#import <IOKit/hidsystem/IOHIDParameter.h>
#include <pthread.h>
#include <stdatomic.h>

enum { KEY_CAPS_LOCK = 0x39 };

/// `key` is a key code of macOS. `down` and `shift` are 0 or 1. The answer is 1 when no other program gets the key.
typedef int32_t (*moustache_key_rule)(uint64_t state, uint32_t key, uint32_t down, uint32_t shift);
/// `signal` is 0 after sleep or a new session, and 1 when the keys are gone.
typedef void (*moustache_key_news)(uint64_t state, uint32_t signal);

static moustache_key_rule g_rule;
static moustache_key_news g_news;
static uint64_t g_state;
static CFMachPortRef g_tap;
static CFRunLoopRef g_loop;
static IOHIDManagerRef g_hid;
static pthread_t g_thread;
static bool g_runs;
static dispatch_semaphore_t g_ready;
static int32_t g_answer;
/// Caps Lock is the dictation key.
static _Atomic bool g_takes_caps;
/// The keyboard itself tells the press and the release of Caps Lock.
static _Atomic bool g_reads_caps;
static _Atomic bool g_shift;
static NSArray *g_watchers;

static bool set_caps_lock(bool on) {
    io_service_t service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching(kIOHIDSystemClass));
    if (!service) return false;
    io_connect_t connection = 0;
    kern_return_t code = IOServiceOpen(service, mach_task_self(), kIOHIDParamConnectType, &connection);
    IOObjectRelease(service);
    if (code != KERN_SUCCESS) return false;
    code = IOHIDSetModifierLockState(connection, kIOHIDCapsLockState, on);
    IOServiceClose(connection);
    return code == KERN_SUCCESS;
}

static bool caps_lock_is_on(void) {
    return (CGEventSourceFlagsState(kCGEventSourceStateHIDSystemState) & kCGEventFlagMaskAlphaShift) != 0;
}

/// Changes Caps Lock as a normal press does.
int32_t moustache_platform_mac_tap_caps(void) { return set_caps_lock(!caps_lock_is_on()) ? 0 : MOUSTACHE_FAILED; }

static void clear_caps_soon(void) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0), ^{ set_caps_lock(false); });
}

// macOS tells only the new state of Caps Lock, and not the release of the key. The keyboard tells both.
static void on_caps(void *context, IOReturn result, void *sender, IOHIDValueRef value) {
    (void)context; (void)result; (void)sender;
    IOHIDElementRef element = IOHIDValueGetElement(value);
    if (IOHIDElementGetUsagePage(element) != kHIDPage_KeyboardOrKeypad || IOHIDElementGetUsage(element) != kHIDUsage_KeyboardCapsLock) return;
    if (!atomic_load(&g_takes_caps)) return;
    uint32_t down = IOHIDValueGetIntegerValue(value) != 0;
    int32_t taken = g_rule(g_state, KEY_CAPS_LOCK, down, atomic_load(&g_shift));
    // Shift and Caps Lock together work as usual, so only our own press is cleared.
    if (taken) clear_caps_soon();
}

// The bits of one key in the flags. The general bits do not tell the left key from the right one.
static uint32_t is_down(int64_t key, CGEventFlags flags) {
    switch (key) {
        case 0x38: return (flags & 0x0002) != 0; // left Shift
        case 0x3C: return (flags & 0x0004) != 0; // right Shift
        case 0x3A: return (flags & 0x0020) != 0; // left Option
        case 0x3D: return (flags & 0x0040) != 0; // right Option
        case 0x37: return (flags & 0x0008) != 0; // left Command
        case 0x36: return (flags & 0x0010) != 0; // right Command
        case 0x3B: return (flags & 0x0001) != 0; // left Control
        case 0x3E: return (flags & 0x2000) != 0; // right Control
        default: return 0;
    }
}

static CGEventRef on_key(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *context) {
    (void)proxy; (void)context;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        if (g_tap) CGEventTapEnable(g_tap, true);
        // A release can be lost while the tap was off.
        g_news(g_state, 0);
        return event;
    }
    if (CGEventGetIntegerValueField(event, kCGEventSourceUserData) == MOUSTACHE_OWN_KEY) return event;
    CGEventFlags flags = CGEventGetFlags(event);
    uint32_t shift = (flags & kCGEventFlagMaskShift) != 0;
    atomic_store(&g_shift, shift != 0);
    int64_t key = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    if (type == kCGEventFlagsChanged && key == KEY_CAPS_LOCK) {
        if (!atomic_load(&g_takes_caps)) return event;
        if (atomic_load(&g_reads_caps)) return shift ? event : NULL;
        // Without the permission for the keyboard there is no release: each press is a short press.
        if ((flags & kCGEventFlagMaskAlphaShift) == 0) return shift ? event : NULL;
        int32_t taken = g_rule(g_state, KEY_CAPS_LOCK, 1, shift);
        g_rule(g_state, KEY_CAPS_LOCK, 0, shift);
        if (!taken) return event;
        clear_caps_soon();
        return NULL;
    }
    if (atomic_load(&g_takes_caps) && !shift && (flags & kCGEventFlagMaskAlphaShift)) CGEventSetFlags(event, flags & ~kCGEventFlagMaskAlphaShift);
    uint32_t down = type == kCGEventFlagsChanged ? is_down(key, flags) : type == kCGEventKeyDown;
    return g_rule(g_state, (uint32_t)key, down, shift) ? NULL : event;
}

static void open_keyboards(void) {
    g_hid = IOHIDManagerCreate(kCFAllocatorDefault, kIOHIDOptionsTypeNone);
    IOHIDManagerSetDeviceMatching(g_hid, (__bridge CFDictionaryRef)@{@kIOHIDDeviceUsagePageKey : @(kHIDPage_GenericDesktop), @kIOHIDDeviceUsageKey : @(kHIDUsage_GD_Keyboard)});
    IOHIDManagerSetInputValueMatching(g_hid, (__bridge CFDictionaryRef)@{@kIOHIDElementUsagePageKey : @(kHIDPage_KeyboardOrKeypad), @kIOHIDElementUsageKey : @(kHIDUsage_KeyboardCapsLock)});
    IOHIDManagerRegisterInputValueCallback(g_hid, on_caps, NULL);
    IOHIDManagerScheduleWithRunLoop(g_hid, CFRunLoopGetCurrent(), kCFRunLoopCommonModes);
    bool may_read = IOHIDCheckAccess(kIOHIDRequestTypeListenEvent) == kIOHIDAccessTypeGranted;
    atomic_store(&g_reads_caps, may_read && IOHIDManagerOpen(g_hid, kIOHIDOptionsTypeNone) == kIOReturnSuccess);
}

static void *key_thread(void *unused) {
    (void)unused;
    pthread_setname_np("moustache-keys");
    pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
    @autoreleasepool {
        CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventKeyUp) | CGEventMaskBit(kCGEventFlagsChanged);
        g_tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault, mask, on_key, NULL);
        if (!g_tap) {
            g_answer = MOUSTACHE_ACCESS_DENIED;
            dispatch_semaphore_signal(g_ready);
            return NULL;
        }
        g_loop = (CFRunLoopRef)CFRetain(CFRunLoopGetCurrent());
        CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, g_tap, 0);
        CFRunLoopAddSource(g_loop, source, kCFRunLoopCommonModes);
        open_keyboards();
        CGEventTapEnable(g_tap, true);
        g_answer = 0;
        dispatch_semaphore_signal(g_ready);
        CFRunLoopRun();
        CGEventTapEnable(g_tap, false);
        IOHIDManagerUnscheduleFromRunLoop(g_hid, g_loop, kCFRunLoopCommonModes);
        IOHIDManagerClose(g_hid, kIOHIDOptionsTypeNone);
        CFRelease(g_hid);
        CFRunLoopRemoveSource(g_loop, source, kCFRunLoopCommonModes);
        CFRelease(source);
        CFMachPortInvalidate(g_tap);
        CFRelease(g_tap);
        g_tap = NULL;
        g_hid = NULL;
    }
    return NULL;
}

/// Starts to listen. `takes_caps` is 1 when Caps Lock is the dictation key.
int32_t moustache_platform_mac_keys_start(uint64_t rule, uint64_t news, uint64_t state, uint32_t takes_caps) {
    if (g_runs) return MOUSTACHE_FAILED;
    g_rule = (moustache_key_rule)(uintptr_t)rule;
    g_news = (moustache_key_news)(uintptr_t)news;
    g_state = state;
    atomic_store(&g_takes_caps, takes_caps != 0);
    g_ready = dispatch_semaphore_create(0);
    if (pthread_create(&g_thread, NULL, key_thread, NULL) != 0) return MOUSTACHE_FAILED;
    dispatch_semaphore_wait(g_ready, DISPATCH_TIME_FOREVER);
    if (g_answer != 0) {
        pthread_join(g_thread, NULL);
        return g_answer;
    }
    g_runs = true;
    if (takes_caps) set_caps_lock(false);
    @autoreleasepool {
        NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
        void (^again)(NSNotification *) = ^(NSNotification *note) {
            (void)note;
            if (g_runs && g_tap) {
                CGEventTapEnable(g_tap, true);
                g_news(g_state, CGEventTapIsEnabled(g_tap) ? 0 : 1);
            }
        };
        g_watchers = @[
            [center addObserverForName:NSWorkspaceDidWakeNotification object:nil queue:nil usingBlock:again],
            [center addObserverForName:NSWorkspaceSessionDidBecomeActiveNotification object:nil queue:nil usingBlock:again],
        ];
    }
    return 0;
}

void moustache_platform_mac_keys_change(uint32_t takes_caps) {
    atomic_store(&g_takes_caps, takes_caps != 0);
    if (takes_caps) set_caps_lock(false);
}

/// 1 when the tap works. macOS turns it off when the user takes the permission away.
uint32_t moustache_platform_mac_keys_work(void) { return g_runs && g_tap && CGEventTapIsEnabled(g_tap); }

/// After this no rule runs any more, so Blood can free the state.
void moustache_platform_mac_keys_stop(void) {
    if (!g_runs) return;
    @autoreleasepool {
        for (id one in g_watchers) [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:one];
        g_watchers = nil;
    }
    g_runs = false;
    // A block runs only inside the loop, so this also works when the loop did not start yet.
    CFRunLoopRef loop = g_loop;
    CFRunLoopPerformBlock(loop, kCFRunLoopCommonModes, ^{ CFRunLoopStop(loop); });
    CFRunLoopWakeUp(loop);
    pthread_join(g_thread, NULL);
    CFRelease(g_loop);
    g_loop = NULL;
}
