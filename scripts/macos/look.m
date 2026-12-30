// look windows            : the number of real windows of Moustache
// look show               : the text of each control in the window
// look press TEXT         : presses the first button with this text
// look key CODE FLAGS on  : presses a modifier key, and "off" releases it
// look sound NAME         : makes the device with this name the microphone and the speakers of macOS
// LOOK_APP can give the bundle of another application than Moustache.
// Only for the tests on a Mac.
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreAudio/CoreAudio.h>

static id value(AXUIElementRef element, CFStringRef name) {
    CFTypeRef out = NULL;
    return AXUIElementCopyAttributeValue(element, name, &out) == kAXErrorSuccess ? CFBridgingRelease(out) : nil;
}

static NSString *said(AXUIElementRef element) {
    NSMutableArray *parts = [NSMutableArray array];
    for (id name in @[ (__bridge id)kAXTitleAttribute, (__bridge id)kAXDescriptionAttribute, (__bridge id)kAXValueAttribute ]) {
        id one = value(element, (__bridge CFStringRef)name);
        if ([one isKindOfClass:NSString.class] && [one length]) [parts addObject:one];
    }
    return [parts componentsJoinedByString:@" | "];
}

// Shows each control, or presses the first button with `wanted`.
static BOOL walk(AXUIElementRef element, NSString *wanted, int depth) {
    if (depth > 60) return NO;
    NSString *role = value(element, kAXRoleAttribute), *text = said(element);
    if (!wanted && text.length) printf("%s: %s\n", role.UTF8String, text.UTF8String);
    if (wanted && ![role isEqualToString:@"AXStaticText"] && [text containsString:wanted]) {
        if (AXUIElementPerformAction(element, kAXPressAction) == kAXErrorSuccess) return YES;
    }
    for (id child in value(element, kAXChildrenAttribute)) {
        if (walk((__bridge AXUIElementRef)child, wanted, depth + 1)) return YES;
    }
    return NO;
}

static int use_sound(NSString *wanted) {
    AudioObjectPropertyAddress all = {kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
    AudioObjectID devices[64];
    UInt32 size = sizeof devices;
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &all, 0, NULL, &size, devices) != noErr) return 1;
    for (UInt32 i = 0; i < size / sizeof devices[0]; i++) {
        AudioObjectPropertyAddress name = {kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
        CFStringRef text = NULL;
        UInt32 room = sizeof text;
        if (AudioObjectGetPropertyData(devices[i], &name, 0, NULL, &room, &text) != noErr || !text) continue;
        if (![(NSString *)CFBridgingRelease(text) containsString:wanted]) continue;
        AudioObjectPropertyAddress input = {kAudioHardwarePropertyDefaultInputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
        AudioObjectPropertyAddress output = {kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
        OSStatus one = AudioObjectSetPropertyData(kAudioObjectSystemObject, &input, 0, NULL, sizeof devices[i], &devices[i]);
        OSStatus two = AudioObjectSetPropertyData(kAudioObjectSystemObject, &output, 0, NULL, sizeof devices[i], &devices[i]);
        return one != noErr || two != noErr;
    }
    return 1;
}

int main(int count, char **words) {
    @autoreleasepool {
        if (count < 2) return 2;
        NSString *what = @(words[1]);
        if (!AXIsProcessTrusted()) fprintf(stderr, "macOS does not let this test see the window\n");
        if ([what isEqualToString:@"key"] && count == 5) {
            BOOL on = strcmp(words[4], "on") == 0;
            CGEventSourceRef source = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
            CGEventRef event = CGEventCreateKeyboardEvent(source, (CGKeyCode)strtol(words[2], NULL, 0), on);
            CGEventSetType(event, kCGEventFlagsChanged);
            CGEventSetFlags(event, on ? (CGEventFlags)strtoull(words[3], NULL, 0) : 0);
            CGEventPost(kCGHIDEventTap, event);
            usleep(50000);
            return 0;
        }
        if ([what isEqualToString:@"sound"] && count == 3) return use_sound(@(words[2]));
        NSString *bundle = NSProcessInfo.processInfo.environment[@"LOOK_APP"] ?: @"com.moustache.desktop";
        NSRunningApplication *app = [NSRunningApplication runningApplicationsWithBundleIdentifier:bundle].firstObject;
        if (!app) { if ([what isEqualToString:@"windows"]) printf("0\n"); return 1; }
        AXUIElementRef root = AXUIElementCreateApplication(app.processIdentifier);
        int windows = 0;
        BOOL done = NO;
        for (id window in value(root, kAXWindowsAttribute)) {
            // The bar has no close button.
            if (!value((__bridge AXUIElementRef)window, kAXCloseButtonAttribute)) continue;
            windows++;
            if ([what isEqualToString:@"show"]) walk((__bridge AXUIElementRef)window, nil, 0);
            if ([what isEqualToString:@"press"] && count > 2 && !done) done = walk((__bridge AXUIElementRef)window, @(words[2]), 0);
        }
        CFRelease(root);
        if ([what isEqualToString:@"windows"]) printf("%d\n", windows);
        return [what isEqualToString:@"press"] ? !done : 0;
    }
}
