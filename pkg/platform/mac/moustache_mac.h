// The functions of macOS for `moustache.platform`. `native.blood` in this folder declares each of them.
//
// Blood calls C functions, but AppKit, Core Audio taps and AVFoundation need Objective-C objects and blocks. So
// these files only translate: each function does one thing for the Blood layer, and the rules stay in Blood.
//
// A text goes in as UTF-8 bytes with a length. A text comes out in a buffer, and the answer is its length.
// An answer below zero is an error: one of the codes below, or an OSStatus.
#pragma once
#import <Foundation/Foundation.h>
#include <stdint.h>

// The same numbers as in failure.blood.
#define MOUSTACHE_ACCESS_DENIED (-2147024891)
#define MOUSTACHE_NOT_FOUND (-2147023728)
#define MOUSTACHE_DEVICE_GONE (-2004287484)
#define MOUSTACHE_FAILED (-2147467259)
#define MOUSTACHE_NOT_IMPLEMENTED (-2147467263)

/// The mark on the keys that Moustache itself sends ("MOUS").
#define MOUSTACHE_OWN_KEY 0x4D4F5553LL

static inline NSString *moustache_text(const uint8_t *bytes, size_t count) {
    if (!bytes || count == 0) return @"";
    return [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding] ?: @"";
}

/// Copies as many complete characters as fit.
static inline int64_t moustache_give(NSString *text, uint8_t *out, size_t room) {
    NSUInteger used = 0;
    [text getBytes:out maxLength:room usedLength:&used encoding:NSUTF8StringEncoding options:0
             range:NSMakeRange(0, text.length) remainingRange:NULL];
    return (int64_t)used;
}

/// A text for one field of a list: the separators cannot be in it.
static inline NSString *moustache_field(NSString *text) {
    if (!text) return @"";
    NSCharacterSet *marks = [NSCharacterSet characterSetWithCharactersInString:@"\n\r\t"];
    return [[text componentsSeparatedByCharactersInSet:marks] componentsJoinedByString:@" "];
}

static inline int32_t moustache_error(int32_t status) { return status == 0 ? 0 : (status < 0 ? status : -status); }
