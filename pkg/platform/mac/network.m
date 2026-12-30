// One HTTPS download. macOS checks the certificate of the server and uses the proxy of the user.
#import "moustache_mac.h"

/// More bytes than this do not wait in memory.
enum { MOST_WAITING = 4 << 20 };

@interface MoustacheDownload : NSObject <NSURLSessionDataDelegate>
@property(strong) NSCondition *change;
@property(strong) NSMutableData *waiting;
@property(strong) NSURLSession *session;
@property(strong) NSURLSessionDataTask *task;
@property NSInteger status;
@property NSInteger error;
@property BOOL answered;
@property BOOL ended;
@property BOOL paused;
@end

@implementation MoustacheDownload
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task willPerformHTTPRedirection:(NSHTTPURLResponse *)response
        newRequest:(NSURLRequest *)request completionHandler:(void (^)(NSURLRequest *))next {
    (void)session; (void)task; (void)response;
    next([request.URL.scheme.lowercaseString isEqualToString:@"https"] ? request : nil);
}
- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveResponse:(NSURLResponse *)response
 completionHandler:(void (^)(NSURLSessionResponseDisposition))next {
    (void)session; (void)task;
    [self.change lock];
    self.status = [response isKindOfClass:NSHTTPURLResponse.class] ? ((NSHTTPURLResponse *)response).statusCode : 0;
    self.answered = YES;
    [self.change broadcast];
    [self.change unlock];
    next(NSURLSessionResponseAllow);
}
- (void)URLSession:(NSURLSession *)session dataTask:(NSURLSessionDataTask *)task didReceiveData:(NSData *)data {
    (void)session;
    [self.change lock];
    [self.waiting appendData:data];
    if (self.waiting.length > MOST_WAITING && !self.paused) {
        self.paused = YES;
        [task suspend];
    }
    [self.change broadcast];
    [self.change unlock];
}
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    (void)session; (void)task;
    [self.change lock];
    self.error = error.code;
    self.ended = YES;
    [self.change broadcast];
    [self.change unlock];
}
@end

/// Waits for the answer of the server. `status` gets the HTTP status. An error is a code of `NSURLError`.
int32_t moustache_platform_mac_fetch_open(const uint8_t *url, size_t count, uint64_t from, uint64_t *handle, uint32_t *status) {
    *handle = 0;
    *status = 0;
    @autoreleasepool {
        NSURL *address = [NSURL URLWithString:moustache_text(url, count)];
        if (![address.scheme.lowercaseString isEqualToString:@"https"]) return NSURLErrorBadURL;
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:address];
        request.cachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
        // The sizes and the hashes are of the file as it is on the server.
        [request setValue:@"identity" forHTTPHeaderField:@"Accept-Encoding"];
        [request setValue:@"*/*" forHTTPHeaderField:@"Accept"];
        [request setValue:@"Moustache/1" forHTTPHeaderField:@"User-Agent"];
        if (from > 0) [request setValue:[NSString stringWithFormat:@"bytes=%llu-", from] forHTTPHeaderField:@"Range"];
        MoustacheDownload *download = [[MoustacheDownload alloc] init];
        download.change = [[NSCondition alloc] init];
        download.waiting = [NSMutableData data];
        NSURLSessionConfiguration *form = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        form.timeoutIntervalForRequest = 30;
        form.timeoutIntervalForResource = 24 * 3600;
        download.session = [NSURLSession sessionWithConfiguration:form delegate:download delegateQueue:nil];
        download.task = [download.session dataTaskWithRequest:request];
        [download.task resume];
        [download.change lock];
        while (!download.answered && !download.ended) [download.change wait];
        *status = (uint32_t)download.status;
        NSInteger error = download.answered ? 0 : (download.error ?: NSURLErrorUnknown);
        [download.change unlock];
        if (error != 0) {
            [download.session invalidateAndCancel];
            return (int32_t)error;
        }
        *handle = (uint64_t)(uintptr_t)CFBridgingRetain(download);
        return 0;
    }
}

/// Waits for the next bytes. 0 at the end.
int64_t moustache_platform_mac_fetch_read(uint64_t handle, uint8_t *out, size_t room) {
    if (!handle) return NSURLErrorNetworkConnectionLost;
    @autoreleasepool {
        MoustacheDownload *download = (__bridge MoustacheDownload *)(void *)(uintptr_t)handle;
        [download.change lock];
        while (download.waiting.length == 0 && !download.ended) [download.change wait];
        size_t count = MIN(download.waiting.length, room);
        if (count > 0) {
            memcpy(out, download.waiting.bytes, count);
            [download.waiting replaceBytesInRange:NSMakeRange(0, count) withBytes:NULL length:0];
        }
        if (download.paused && download.waiting.length < MOST_WAITING / 2) {
            download.paused = NO;
            [download.task resume];
        }
        NSInteger error = count == 0 ? download.error : 0;
        [download.change unlock];
        return error != 0 ? (int64_t)error : (int64_t)count;
    }
}

void moustache_platform_mac_fetch_close(uint64_t handle) {
    if (!handle) return;
    @autoreleasepool {
        MoustacheDownload *download = CFBridgingRelease((void *)(uintptr_t)handle);
        [download.session invalidateAndCancel];
    }
}
