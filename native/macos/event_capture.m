#import "../video/event_capture.h"
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <CoreGraphics/CoreGraphics.h>
#import <math.h>

API_AVAILABLE(macos(12.3))
@interface NexDeskStreamOutput : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
  CVPixelBufferRef latest;
  CVPixelBufferRef mapped;
  BOOL ended;
  BOOL invalidate;
  CGRect bounds;
  uint32_t displayID;
  NSTimeInterval nextModeCheck;
}
@property(nonatomic, strong) NSCondition *condition;
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic, strong) SCStreamConfiguration *config;
@property(nonatomic, strong) dispatch_queue_t queue;
@end

static BOOL validSize(size_t w, size_t h) {
  return w >= 2 && h >= 2 && w <= 8192 && h <= 8192 && w*h <= 8192ULL*4320;
}

@implementation NexDeskStreamOutput
- (void)dealloc {
  if (mapped) { CVPixelBufferUnlockBaseAddress(mapped,kCVPixelBufferLock_ReadOnly); CVPixelBufferRelease(mapped); }
  if (latest) CVPixelBufferRelease(latest);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
  [self.condition lock]; ended = YES; [self.condition signal]; [self.condition unlock];
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
  if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample)) return;
  NSArray *attachments = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
  NSDictionary *info = attachments.firstObject;
  NSNumber *status = info[SCStreamFrameInfoStatus];
  if (!status || status.integerValue == SCFrameStatusIdle) return;
  CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sample);
  if (status.integerValue != SCFrameStatusComplete || !image) {
    [self.condition lock];
    invalidate = YES;
    if (latest) { CVPixelBufferRelease(latest); latest = NULL; }
    [self.condition signal]; [self.condition unlock];
    return;
  }
  // Render the chosen source at its backing resolution after a mode change.
  // A window's contentScale changes when SCK scales it into the configured output.
  size_t w = self.config.width, h = self.config.height;
  if (displayID) {
    const NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    if (now >= nextModeCheck) {
      nextModeCheck = now + 0.5;
      CGDisplayModeRef mode = CGDisplayCopyDisplayMode(displayID);
      if (mode) { w = CGDisplayModeGetPixelWidth(mode); h = CGDisplayModeGetPixelHeight(mode); CGDisplayModeRelease(mode); }
    }
  } else {
    CGRect content;
    CFDictionaryRef rect = (__bridge CFDictionaryRef)info[SCStreamFrameInfoContentRect];
    CGFloat scale = [info[SCStreamFrameInfoScaleFactor] doubleValue];
    CGFloat contentScale = [info[SCStreamFrameInfoContentScale] doubleValue];
    if (rect && scale > 0 && contentScale > 0 && CGRectMakeWithDictionaryRepresentation(rect, &content)) {
      w = lround(content.size.width * scale / contentScale);
      h = lround(content.size.height * scale / contentScale);
    }
  }
  if (validSize(w,h) && (self.config.width != w || self.config.height != h)) {
    self.config.width = w; self.config.height = h;
    [stream updateConfiguration:self.config completionHandler:^(NSError *error) {
      if (error) { [self.condition lock]; self->ended = YES; [self.condition signal]; [self.condition unlock]; }
    }];
  }
  [self.condition lock];
  if (latest) CVPixelBufferRelease(latest);
  latest = CVPixelBufferRetain(image); invalidate = NO;
  [self.condition signal]; [self.condition unlock];
}
@end

static void *openStream(uint32_t kind, uint64_t id, BOOL cursor) API_AVAILABLE(macos(12.3));
static void *openStream(uint32_t kind, uint64_t id, BOOL cursor) {
  if (id > UINT32_MAX || kind > 1) return NULL;
  dispatch_semaphore_t ready = dispatch_semaphore_create(0);
  __block SCShareableContent *content;
  [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *result, NSError *error) {
    content = result; dispatch_semaphore_signal(ready);
  }];
  if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)) || !content) return NULL;
  SCContentFilter *filter = nil;
  NexDeskStreamOutput *output = [NexDeskStreamOutput new];
  output.condition = [NSCondition new];
  output.queue = dispatch_queue_create("nexdesk.capture.frames",
      dispatch_queue_attr_make_with_autorelease_frequency(DISPATCH_QUEUE_SERIAL,
                                                          DISPATCH_AUTORELEASE_FREQUENCY_WORK_ITEM));
  size_t w = 0, h = 0;
  if (kind == 0) {
    for (SCDisplay *display in content.displays) if (display.displayID == id) {
      filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
      output->displayID = display.displayID; output->bounds = display.frame;
      CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display.displayID);
      if (mode) { w = CGDisplayModeGetPixelWidth(mode); h = CGDisplayModeGetPixelHeight(mode); CGDisplayModeRelease(mode); }
      break;
    }
  } else {
    for (SCWindow *window in content.windows) if (window.windowID == id) {
      filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:window];
      output->bounds = window.frame;
      CGFloat scale = 1;
      if (@available(macOS 14.0, *)) scale = filter.pointPixelScale;
      w = lround(window.frame.size.width * scale); h = lround(window.frame.size.height * scale);
      break;
    }
  }
  if (!filter || !validSize(w,h)) return NULL;
  SCStreamConfiguration *config = [SCStreamConfiguration new];
  config.width = w; config.height = h; config.pixelFormat = kCVPixelFormatType_32BGRA;
  config.showsCursor = cursor; config.queueDepth = 3;
  config.minimumFrameInterval = CMTimeMake(1, 120);
  config.colorSpaceName = kCGColorSpaceSRGB;
  output.config = config;
  SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:output];
  if (![stream addStreamOutput:output type:SCStreamOutputTypeScreen sampleHandlerQueue:output.queue error:NULL]) return NULL;
  __block NSError *startError;
  [stream startCaptureWithCompletionHandler:^(NSError *error) { startError = error; dispatch_semaphore_signal(ready); }];
  if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC)) || startError) {
    [stream stopCaptureWithCompletionHandler:nil];
    [stream removeStreamOutput:output type:SCStreamOutputTypeScreen error:NULL];
    return NULL;
  }
  output.stream = stream;
  return (__bridge_retained void *)output;
}

void *nexdesk_capture_open(uint32_t kind, uint64_t id, uint32_t cursor) {
  @autoreleasepool {
    @try { if (@available(macOS 12.3, *)) return openStream(kind, id, cursor != 0); }
    @catch (NSException *exception) { return NULL; }
  }
  return NULL;
}
int32_t nexdesk_capture_wait(void *handle, uint32_t timeout, NexDeskDesktopFrame *frame) {
  @autoreleasepool {
    if (@available(macOS 12.3, *)) {
      NexDeskStreamOutput *s = (__bridge NexDeskStreamOutput *)handle;
      [s.condition lock];
      NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:timeout / 1000.0];
      while (!s->ended && !s->latest && !s->invalidate && [s.condition waitUntilDate:deadline]) {}
      CVPixelBufferRef next = s->latest;
      s->latest = NULL;
      int result = s->ended ? -2 : s->invalidate ? 2 : next ? 1 : 0;
      s->invalidate = NO;
      [s.condition unlock];
      if (result != 1) { if (next) CVPixelBufferRelease(next); return result; }
      if (s->mapped) { CVPixelBufferUnlockBaseAddress(s->mapped,kCVPixelBufferLock_ReadOnly); CVPixelBufferRelease(s->mapped); s->mapped = NULL; }
      if (CVPixelBufferGetPixelFormatType(next) != kCVPixelFormatType_32BGRA ||
          CVPixelBufferLockBaseAddress(next, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        CVPixelBufferRelease(next); return -1;
      }
      s->mapped = next;
      CGRect bounds = s->displayID ? CGDisplayBounds(s->displayID) : s->bounds;
      *frame = (NexDeskDesktopFrame){CVPixelBufferGetBaseAddress(next), (uint32_t)CVPixelBufferGetWidth(next),
        (uint32_t)CVPixelBufferGetHeight(next), (uint32_t)CVPixelBufferGetBytesPerRow(next),
        (int32_t)bounds.origin.x, (int32_t)bounds.origin.y};
      return 1;
    }
  }
  return -1;
}
void nexdesk_capture_close(void *handle) {
  @autoreleasepool {
    if (@available(macOS 12.3, *)) {
      NexDeskStreamOutput *output = (__bridge_transfer NexDeskStreamOutput *)handle;
      SCStream *stream = output.stream;
      output.stream = nil;
      [stream removeStreamOutput:output type:SCStreamOutputTypeScreen error:NULL];
      [stream stopCaptureWithCompletionHandler:nil];
    }
  }
}
