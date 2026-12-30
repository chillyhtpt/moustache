// The window with the focus, the clipboard, the keys that Moustache sends, the menu bar and the file windows.
#import "moustache_mac.h"
#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <unistd.h>

// Other applications, through the accessibility functions.

static CFTypeRef copy_value(AXUIElementRef element, CFStringRef name) {
    CFTypeRef value = NULL;
    return AXUIElementCopyAttributeValue(element, name, &value) == kAXErrorSuccess ? value : NULL;
}

static NSString *text_value(AXUIElementRef element, CFStringRef name) {
    id value = CFBridgingRelease(copy_value(element, name));
    if ([value isKindOfClass:NSString.class]) return value;
    if ([value isKindOfClass:NSURL.class]) return [(NSURL *)value absoluteString];
    return @"";
}

// An application that does not answer must not stop Moustache.
static AXUIElementRef open_application(pid_t process) {
    AXUIElementRef application = AXUIElementCreateApplication(process);
    if (application) AXUIElementSetMessagingTimeout(application, 0.25f);
    return application;
}

/// The application in front: process, bundle, name, title and web address, one on each line.
int64_t moustache_platform_mac_front(uint8_t *out, size_t room) {
    @autoreleasepool {
        NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
        if (!front || front.processIdentifier <= 0) return MOUSTACHE_NOT_FOUND;
        NSString *title = @"", *address = @"";
        AXUIElementRef application = open_application(front.processIdentifier);
        if (application) {
            CFTypeRef window = copy_value(application, kAXFocusedWindowAttribute);
            if (window) {
                title = text_value((AXUIElementRef)window, kAXTitleAttribute);
                address = text_value((AXUIElementRef)window, kAXDocumentAttribute);
                CFRelease(window);
            }
            CFRelease(application);
        }
        NSString *all = [@[
            [NSString stringWithFormat:@"%d", front.processIdentifier], moustache_field(front.bundleIdentifier),
            moustache_field(front.localizedName), moustache_field(title), moustache_field(address)
        ] componentsJoinedByString:@"\n"];
        return moustache_give(all, out, room);
    }
}

int32_t moustache_platform_mac_front_process(void) {
    @autoreleasepool { return NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier; }
}

int32_t moustache_platform_mac_own_process(void) { return getpid(); }

/// Asks macOS to bring an application to the front. 0 when the application is gone.
uint32_t moustache_platform_mac_bring(int32_t process) {
    @autoreleasepool {
        NSRunningApplication *application = [NSRunningApplication runningApplicationWithProcessIdentifier:process];
        if (!application || application.terminated) return 0;
        return [application activateWithOptions:0] ? 1 : 0;
    }
}

/// The titles of the windows of some applications: bundle, tab, title. `bundles` has one bundle on each line.
int64_t moustache_platform_mac_windows(const uint8_t *bundles, size_t count, uint8_t *out, size_t room) {
    @autoreleasepool {
        NSSet *wanted = [NSSet setWithArray:[moustache_text(bundles, count) componentsSeparatedByString:@"\n"]];
        NSMutableArray *lines = [NSMutableArray array];
        for (NSRunningApplication *one in NSWorkspace.sharedWorkspace.runningApplications) {
            if (!one.bundleIdentifier || ![wanted containsObject:one.bundleIdentifier]) continue;
            AXUIElementRef application = open_application(one.processIdentifier);
            if (!application) continue;
            id windows = CFBridgingRelease(copy_value(application, kAXWindowsAttribute));
            if ([windows isKindOfClass:NSArray.class]) {
                for (id window in (NSArray *)windows) {
                    NSString *title = moustache_field(text_value((__bridge AXUIElementRef)window, kAXTitleAttribute));
                    if (title.length) [lines addObject:[NSString stringWithFormat:@"%@\t%@", one.bundleIdentifier, title]];
                }
            }
            CFRelease(application);
        }
        return moustache_give([lines componentsJoinedByString:@"\n"], out, room);
    }
}

// The clipboard.

/// The length of the text on the clipboard, also when `out` is too small. `MOUSTACHE_NOT_FOUND` when it has no text.
int64_t moustache_platform_mac_clipboard(uint8_t *out, size_t room) {
    @autoreleasepool {
        NSString *text = [NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString];
        if (!text) return MOUSTACHE_NOT_FOUND;
        NSUInteger length = [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
        if (length <= room) moustache_give(text, out, room);
        return (int64_t)length;
    }
}

/// The answer is the number of the clipboard after the change, or an error.
int64_t moustache_platform_mac_set_clipboard(const uint8_t *text, size_t count) {
    @autoreleasepool {
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        if (![board setString:moustache_text(text, count) forType:NSPasteboardTypeString]) return MOUSTACHE_FAILED;
        return board.changeCount;
    }
}

int64_t moustache_platform_mac_clipboard_number(void) {
    @autoreleasepool { return NSPasteboard.generalPasteboard.changeCount; }
}

/// Presses and releases one key. `command` is 1 to hold Command. The mark keeps the keys away from the event tap.
int32_t moustache_platform_mac_press(uint32_t key, uint32_t command) {
    if (!AXIsProcessTrusted()) return MOUSTACHE_ACCESS_DENIED;
    CGEventSourceRef source = CGEventSourceCreate(kCGEventSourceStatePrivate);
    if (!source) return MOUSTACHE_FAILED;
    int32_t answer = 0;
    for (int down = 1; down >= 0; down--) {
        CGEventRef event = CGEventCreateKeyboardEvent(source, (CGKeyCode)key, down == 1);
        if (!event) { answer = MOUSTACHE_FAILED; break; }
        CGEventSetFlags(event, command ? kCGEventFlagMaskCommand : 0);
        CGEventSetIntegerValueField(event, kCGEventSourceUserData, MOUSTACHE_OWN_KEY);
        CGEventPost(kCGSessionEventTap, event);
        CFRelease(event);
        usleep(8000);
    }
    CFRelease(source);
    return answer;
}

// The menu bar. All of this runs on the main thread.

enum { TRAY_NOTHING = 0, TRAY_OPEN = 1, TRAY_END = 2, TRAY_CHOICE = 10 };

@interface MoustacheTray : NSObject
@property(strong) NSStatusItem *item;
@property(strong) NSMutableArray<NSNumber *> *events;
@property(strong) NSData *icon;
@end

@implementation MoustacheTray
- (void)add:(uint32_t)event {
    @synchronized(self) { [self.events addObject:@(event)]; }
}
- (void)choose:(NSMenuItem *)sender { [self add:TRAY_CHOICE + (uint32_t)sender.tag]; }
- (void)open:(NSNotification *)note { (void)note; [self add:TRAY_OPEN]; }
- (void)end:(NSNotification *)note { (void)note; [self add:TRAY_END]; }
- (void)quit:(id)sender { (void)sender; [self add:TRAY_END]; }
// A click on the icon in the Dock, or a second start through the Finder.
- (void)reopen:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply { (void)event; (void)reply; [self add:TRAY_OPEN]; }
@end

static MoustacheTray *g_tray;

static NSString *note_name(BOOL end) {
    NSString *own = NSBundle.mainBundle.bundleIdentifier ?: @"com.moustache.desktop";
    return [own stringByAppendingString:end ? @".end" : @".open"];
}

static NSMenuItem *quit_item(NSMenu *menu) {
    for (NSMenuItem *one in menu.itemArray) {
        if ([one.keyEquivalent isEqualToString:@"q"]) return one;
        NSMenuItem *below = one.submenu ? quit_item(one.submenu) : nil;
        if (below) return below;
    }
    return nil;
}

static MoustacheTray *tray(void) {
    if (g_tray) return g_tray;
    g_tray = [[MoustacheTray alloc] init];
    g_tray.events = [NSMutableArray array];
    NSDistributedNotificationCenter *center = NSDistributedNotificationCenter.defaultCenter;
    [center addObserver:g_tray selector:@selector(open:) name:note_name(NO) object:nil suspensionBehavior:NSNotificationSuspensionBehaviorDeliverImmediately];
    [center addObserver:g_tray selector:@selector(end:) name:note_name(YES) object:nil suspensionBehavior:NSNotificationSuspensionBehaviorDeliverImmediately];
    return g_tray;
}

/// `menu` has one choice on each line: number, tab, text. A line with "-" is a separator.
int32_t moustache_platform_mac_tray_show(const uint8_t *png, size_t png_count, const uint8_t *tip, size_t tip_count,
                                         const uint8_t *menu, size_t menu_count) {
    if (!NSThread.isMainThread) return MOUSTACHE_FAILED;
    @autoreleasepool {
        [NSApplication sharedApplication];
        MoustacheTray *mine = tray();
        if (!mine.item) mine.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
        if (!mine.item.button) return MOUSTACHE_FAILED;
        NSImage *image = png_count ? [[NSImage alloc] initWithData:[NSData dataWithBytes:png length:png_count]] : nil;
        image.size = NSMakeSize(18, 18);
        mine.item.button.image = image;
        if (!image) mine.item.button.title = @"M";
        mine.item.button.toolTip = moustache_text(tip, tip_count);
        [mine.item.button setAccessibilityLabel:moustache_text(tip, tip_count)];
        NSMenu *list = [[NSMenu alloc] init];
        list.autoenablesItems = NO;
        for (NSString *line in [moustache_text(menu, menu_count) componentsSeparatedByString:@"\n"]) {
            if ([line isEqualToString:@"-"]) { [list addItem:NSMenuItem.separatorItem]; continue; }
            NSRange tab = [line rangeOfString:@"\t"];
            if (tab.location == NSNotFound) continue;
            NSMenuItem *choice = [[NSMenuItem alloc] initWithTitle:[line substringFromIndex:tab.location + 1] action:@selector(choose:) keyEquivalent:@""];
            choice.tag = [line substringToIndex:tab.location].integerValue;
            choice.target = mine;
            [list addItem:choice];
        }
        mine.item.menu = list;
        // Command+Q must save the data and end, as "Quit Moustache" does.
        NSMenuItem *quit = quit_item(NSApp.mainMenu);
        quit.target = mine;
        quit.action = @selector(quit:);
        [NSAppleEventManager.sharedAppleEventManager setEventHandler:mine andSelector:@selector(reopen:reply:) forEventClass:kCoreEventClass andEventID:kAEReopenApplication];
        return 0;
    }
}

/// 0 is nothing, 1 is open, 2 is end, and 10 or more is a choice.
uint32_t moustache_platform_mac_tray_next(void) {
    if (!g_tray) return TRAY_NOTHING;
    @autoreleasepool {
        @synchronized(g_tray) {
            NSNumber *first = g_tray.events.firstObject;
            if (!first) return TRAY_NOTHING;
            [g_tray.events removeObjectAtIndex:0];
            return first.unsignedIntValue;
        }
    }
}

void moustache_platform_mac_tray_hide(void) {
    if (!g_tray || !NSThread.isMainThread) return;
    @autoreleasepool {
        [NSDistributedNotificationCenter.defaultCenter removeObserver:g_tray];
        if (g_tray.item) [NSStatusBar.systemStatusBar removeStatusItem:g_tray.item];
        g_tray = nil;
    }
}

/// Tells the first copy to open its window, or to end.
void moustache_platform_mac_tell_first(uint32_t end) {
    @autoreleasepool {
        [NSDistributedNotificationCenter.defaultCenter postNotificationName:note_name(end != 0) object:nil userInfo:nil deliverImmediately:YES];
    }
}

/// With a window Moustache is in the Dock. Without one it is only in the menu bar.
void moustache_platform_mac_dock(uint32_t visible) {
    if (!NSThread.isMainThread) return;
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:visible ? NSApplicationActivationPolicyRegular : NSApplicationActivationPolicyAccessory];
        if (visible) [NSApp activateIgnoringOtherApps:YES];
    }
}

// The file windows. A worker calls these and waits, and the window runs on the main thread.

static int64_t show_panel(NSSavePanel * (^make)(void), uint8_t *out, size_t room) {
    __block NSString *path = nil;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{
        NSSavePanel *panel = make();
        [NSApp activateIgnoringOtherApps:YES];
        [panel beginWithCompletionHandler:^(NSModalResponse answer) {
            if (answer == NSModalResponseOK) path = panel.URL.path;
            dispatch_semaphore_signal(done);
        }];
    });
    dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
    return path ? moustache_give(path, out, room) : 0;
}

/// The path of a file that is there. `kind` is 0 for sound and 1 for text. An empty answer means that the user cancelled.
int64_t moustache_platform_mac_choose_file(uint32_t kind, uint8_t *out, size_t room) {
    if (NSThread.isMainThread) return MOUSTACHE_FAILED;
    @autoreleasepool {
        return show_panel(^NSSavePanel * {
            NSOpenPanel *panel = [NSOpenPanel openPanel];
            panel.canChooseDirectories = NO;
            panel.allowsMultipleSelection = NO;
            panel.allowedContentTypes = kind == 0 ? @[ UTTypeAudio, UTTypeAudiovisualContent ] : @[ UTTypePlainText, UTTypeCommaSeparatedText ];
            return panel;
        }, out, room);
    }
}

/// The path for a new Markdown file. macOS asks before it replaces a file.
int64_t moustache_platform_mac_new_file(const uint8_t *name, size_t count, uint8_t *out, size_t room) {
    if (NSThread.isMainThread) return MOUSTACHE_FAILED;
    @autoreleasepool {
        NSString *wanted = moustache_text(name, count);
        return show_panel(^NSSavePanel * {
            NSSavePanel *panel = [NSSavePanel savePanel];
            panel.nameFieldStringValue = wanted;
            panel.canCreateDirectories = YES;
            return panel;
        }, out, room);
    }
}
