// Permissions, the start at login, the window, the colors, other programs, and the checks of an update.
#import "moustache_mac.h"
#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <CommonCrypto/CommonDigest.h>
#import <IOKit/hid/IOHIDLib.h>
#import <Security/Security.h>
#import <ServiceManagement/ServiceManagement.h>
#include <spawn.h>
#include <sys/file.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

// Runs a program of macOS and waits. The answer is its exit code, or -1.
static int run(const char *path, char *const arguments[]) {
    pid_t child = 0;
    if (posix_spawn(&child, path, NULL, NULL, arguments, environ) != 0) return -1;
    int status = 0;
    while (waitpid(child, &status, 0) < 0) { if (errno != EINTR) return -1; }
    return WIFEXITED(status) ? WEXITSTATUS(status) : -1;
}

/// The folder for the data of applications in the profile of the user.
int64_t moustache_platform_mac_data_folder(uint8_t *out, size_t room) {
    @autoreleasepool {
        NSString *path = NSSearchPathForDirectoriesInDomains(NSApplicationSupportDirectory, NSUserDomainMask, YES).firstObject;
        return path ? moustache_give(path, out, room) : MOUSTACHE_NOT_FOUND;
    }
}

uint64_t moustache_platform_mac_processors(void) { return (uint64_t)NSProcessInfo.processInfo.activeProcessorCount; }

/// Milliseconds since the start of the computer, without the time in sleep. The lower 32 bits.
uint32_t moustache_platform_mac_ticks(void) { return (uint32_t)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1000000ull); }

int64_t moustache_platform_mac_languages(uint8_t *out, size_t room) {
    @autoreleasepool { return moustache_give([NSLocale.preferredLanguages componentsJoinedByString:@"\n"], out, room); }
}

// One copy. The lock goes away with the process, also after a crash.

static int g_lock = -1;

/// 1 when this is the first copy, 0 when another copy has the lock.
int32_t moustache_platform_mac_lock(const uint8_t *path, size_t count) {
    @autoreleasepool {
        if (g_lock >= 0) return 1;
        int file = open(moustache_text(path, count).fileSystemRepresentation, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
        if (file < 0) return MOUSTACHE_FAILED;
        if (flock(file, LOCK_EX | LOCK_NB) != 0) {
            close(file);
            return errno == EWOULDBLOCK ? 0 : MOUSTACHE_FAILED;
        }
        g_lock = file;
        return 1;
    }
}

void moustache_platform_mac_unlock(void) {
    if (g_lock >= 0) close(g_lock);
    g_lock = -1;
}

// Permissions.

/// 0 is not decided, 1 is allowed and 2 is refused. `which` is 0 for the microphone, 1 for the control of other
/// applications, and 2 for the keys. macOS has no function that tells the permission for the system sound.
int32_t moustache_platform_mac_access(uint32_t which) {
    @autoreleasepool {
        if (which == 0) {
            switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
                case AVAuthorizationStatusAuthorized: return 1;
                case AVAuthorizationStatusNotDetermined: return 0;
                default: return 2;
            }
        }
        if (which == 1) return AXIsProcessTrusted() ? 1 : 2;
        switch (IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)) {
            case kIOHIDAccessTypeGranted: return 1;
            case kIOHIDAccessTypeDenied: return 2;
            default: return 0;
        }
    }
}

static void open_settings(NSString *part) {
    NSString *address = [@"x-apple.systempreferences:com.apple.preference.security?" stringByAppendingString:part];
    [NSWorkspace.sharedWorkspace openURL:[NSURL URLWithString:address]];
}

// An ad-hoc signature changes with each version. The list then shows the old entry as on, but it does not count. Only
// the entry of Moustache itself goes away, and macOS makes a new one.
static void forget_old_entry(const char *service) {
    NSString *own = NSBundle.mainBundle.bundleIdentifier;
    if (own.length == 0) return;
    char *const arguments[] = {"tccutil", "reset", (char *)service, (char *)own.UTF8String, NULL};
    run("/usr/bin/tccutil", arguments);
}

/// Asks for a permission, and opens the page of the settings when macOS does not ask a second time.
void moustache_platform_mac_ask(uint32_t which) {
    @autoreleasepool {
        if (which == 0) {
            if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] == AVAuthorizationStatusNotDetermined) {
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) { (void)granted; }];
            } else {
                open_settings(@"Privacy_Microphone");
            }
        } else if (which == 1) {
            if (!AXIsProcessTrusted()) {
                forget_old_entry("Accessibility");
                AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)@{(__bridge NSString *)kAXTrustedCheckOptionPrompt : @YES});
            }
            open_settings(@"Privacy_Accessibility");
        } else if (which == 2) {
            if (IOHIDCheckAccess(kIOHIDRequestTypeListenEvent) != kIOHIDAccessTypeGranted) {
                forget_old_entry("ListenEvent");
                IOHIDRequestAccess(kIOHIDRequestTypeListenEvent);
            }
            open_settings(@"Privacy_ListenEvent");
        } else {
            open_settings(@"Privacy_AudioCapture");
        }
    }
}

// Start at login.

/// 1 is on and 0 is off. 2 means that the user must allow it in the settings.
int32_t moustache_platform_mac_login_item(void) {
    @autoreleasepool {
        switch (SMAppService.mainAppService.status) {
            case SMAppServiceStatusEnabled: return 1;
            case SMAppServiceStatusRequiresApproval: return 2;
            default: return 0;
        }
    }
}

int32_t moustache_platform_mac_set_login_item(uint32_t on) {
    @autoreleasepool {
        NSError *error = nil;
        BOOL done = on ? [SMAppService.mainAppService registerAndReturnError:&error] : [SMAppService.mainAppService unregisterAndReturnError:&error];
        if (done) return 0;
        return error.code == 0 ? MOUSTACHE_FAILED : moustache_error((int32_t)error.code);
    }
}

/// Whether macOS started this program at login. Then no window opens. Ask this after the first event.
uint32_t moustache_platform_mac_from_login(void) {
    @autoreleasepool {
        NSAppleEventDescriptor *event = NSAppleEventManager.sharedAppleEventManager.currentAppleEvent;
        return event.eventID == kAEOpenApplication && [event paramDescriptorForKeyword:keyAEPropData].enumCodeValue == keyAELaunchedAsLogInItem;
    }
}

// The window.

uint32_t moustache_platform_mac_is_dark(void) {
    @autoreleasepool {
        return [[NSUserDefaults.standardUserDefaults stringForKey:@"AppleInterfaceStyle"] isEqualToString:@"Dark"] ? 1 : 0;
    }
}

/// `action` is 0 for the Dock, 1 for the full size, and 2 to show the window before the others.
void moustache_platform_mac_window(const uint8_t *title, size_t count, uint32_t action) {
    @autoreleasepool {
        NSString *wanted = moustache_text(title, count);
        for (NSWindow *window in NSApp.windows) {
            if (![window.title isEqualToString:wanted] || [window isKindOfClass:NSPanel.class]) continue;
            if (action == 0) [window miniaturize:nil];
            if (action == 1) [window zoom:nil];
            if (action == 2) {
                if (window.miniaturized) [window deminiaturize:nil];
                [NSApp activateIgnoringOtherApps:YES];
                [window makeKeyAndOrderFront:nil];
            }
            return;
        }
    }
}

// Other programs.

/// Opens a folder, a page of the settings or an application. `argument` can be empty. A new copy starts when this
/// application already runs.
int32_t moustache_platform_mac_open(const uint8_t *place, size_t count, const uint8_t *argument, size_t argument_count) {
    @autoreleasepool {
        NSString *what = moustache_text(place, count);
        NSString *with = moustache_text(argument, argument_count);
        if (what.length == 0) return MOUSTACHE_NOT_FOUND;
        int code;
        if (with.length > 0) {
            char *const arguments[] = {"open", "-n", (char *)what.UTF8String, "--args", (char *)with.UTF8String, NULL};
            code = run("/usr/bin/open", arguments);
        } else {
            char *const arguments[] = {"open", (char *)what.UTF8String, NULL};
            code = run("/usr/bin/open", arguments);
        }
        return code == 0 ? 0 : MOUSTACHE_FAILED;
    }
}

/// Without the shutdown code of the libraries. All data is in its files.
void moustache_platform_mac_end_now(void) { _exit(0); }

// SHA-256 and ECDSA P-256.

uint64_t moustache_platform_mac_hash_begin(void) {
    CC_SHA256_CTX *hash = malloc(sizeof(CC_SHA256_CTX));
    if (hash) CC_SHA256_Init(hash);
    return (uint64_t)(uintptr_t)hash;
}

void moustache_platform_mac_hash_add(uint64_t hash, const uint8_t *bytes, size_t count) {
    // The length is a 32-bit number in this function of macOS.
    while (hash && count > 0) {
        CC_LONG part = count > 0x40000000 ? 0x40000000 : (CC_LONG)count;
        CC_SHA256_Update((CC_SHA256_CTX *)(uintptr_t)hash, bytes, part);
        bytes += part;
        count -= part;
    }
}

/// Also frees the hash. Without room for 32 bytes it only frees.
int32_t moustache_platform_mac_hash_end(uint64_t hash, uint8_t *out, size_t room) {
    if (!hash) return MOUSTACHE_FAILED;
    CC_SHA256_CTX *mine = (CC_SHA256_CTX *)(uintptr_t)hash;
    if (room >= CC_SHA256_DIGEST_LENGTH) CC_SHA256_Final(out, mine);
    free(mine);
    return room >= CC_SHA256_DIGEST_LENGTH ? 0 : MOUSTACHE_FAILED;
}

/// `key` is x and y, and `signature` is r and s, 32 bytes each. The answer is 1 for a correct signature.
uint32_t moustache_platform_mac_is_signed(const uint8_t *bytes, size_t count, const uint8_t *key, size_t key_count,
                                          const uint8_t *signature, size_t signature_count) {
    if (key_count != 64 || signature_count != 64) return 0;
    @autoreleasepool {
        NSMutableData *point = [NSMutableData dataWithBytes:"\x04" length:1];
        [point appendBytes:key length:64];
        NSDictionary *form = @{
            (__bridge id)kSecAttrKeyType : (__bridge id)kSecAttrKeyTypeECSECPrimeRandom,
            (__bridge id)kSecAttrKeyClass : (__bridge id)kSecAttrKeyClassPublic,
            (__bridge id)kSecAttrKeySizeInBits : @256,
        };
        SecKeyRef public_key = SecKeyCreateWithData((__bridge CFDataRef)point, (__bridge CFDictionaryRef)form, NULL);
        if (!public_key) return 0;
        // macOS wants the DER form of r and s.
        NSMutableData *numbers = [NSMutableData data];
        for (int half = 0; half < 2; half++) {
            const uint8_t *at = signature + half * 32;
            int left = 32;
            while (left > 1 && *at == 0) { at++; left--; }
            BOOL needs_zero = (*at & 0x80) != 0;
            uint8_t head[3] = {0x02, (uint8_t)(left + (needs_zero ? 1 : 0)), 0};
            [numbers appendBytes:head length:needs_zero ? 3 : 2];
            [numbers appendBytes:at length:(NSUInteger)left];
        }
        uint8_t head[2] = {0x30, (uint8_t)numbers.length};
        NSMutableData *der = [NSMutableData dataWithBytes:head length:2];
        [der appendData:numbers];
        NSData *body = [NSData dataWithBytes:bytes length:count];
        Boolean valid = SecKeyVerifySignature(public_key, kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
                                              (__bridge CFDataRef)body, (__bridge CFDataRef)der, NULL);
        CFRelease(public_key);
        return valid ? 1 : 0;
    }
}
