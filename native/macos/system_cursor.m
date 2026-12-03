#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <math.h>
#import <stdlib.h>

// AppKit can return a bitmap for a standard cursor whose template is vector
// artwork or uses a different backing scale. Compare visible pixels and the
// normalized hot spot, independently of TIFF encoding, DPI, or metadata.
static NSData *signature(NSCursor *cursor) {
  NSImage *image = cursor.image;
  if (!image || image.size.width <= 0 || image.size.height <= 0) return nil;
  CGImageRef cg = [image CGImageForProposedRect:NULL context:nil hints:nil];
  if (!cg) return nil;
  enum { edge = 32 };
  uint8_t rgba[edge * edge * 4] = {};
  CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
  if (!rgb) return nil;
  CGContextRef ctx = CGBitmapContextCreate(rgba, edge, edge, 8, edge * 4, rgb,
      kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
  CGColorSpaceRelease(rgb);
  if (!ctx) return nil;
  CGContextDrawImage(ctx, CGRectMake(0, 0, edge, edge), cg);
  CGContextRelease(ctx);
  uint8_t mask[edge * edge + 2];
  for (size_t i = 0; i < edge * edge; ++i) {
    const uint8_t *p = rgba + i * 4;
    mask[i] = p[3] < 48 ? 0 : p[0] + p[1] + p[2] > (3 * p[3]) / 2 ? 2 : 1;
  }
  mask[edge * edge] = (uint8_t)fmin(31, fmax(0, lround(31 * cursor.hotSpot.x / image.size.width)));
  mask[edge * edge + 1] = (uint8_t)fmin(31, fmax(0, lround(31 * cursor.hotSpot.y / image.size.height)));
  return [NSData dataWithBytes:mask length:sizeof(mask)];
}

static NSUInteger matchSignature(NSData *sample, NSArray<NSData *> *images) {
  const uint8_t *pixels = sample.bytes;
  NSUInteger best = NSNotFound, bestError = NSUIntegerMax;
  for (NSUInteger i = 0; i < images.count; ++i) {
    NSData *reference = images[i];
    if (reference.length != sample.length || sample.length < 3) continue;
    const uint8_t *other = reference.bytes;
    NSUInteger size = reference.length - 2;
    if (abs(pixels[size] - other[size]) > 2 || abs(pixels[size+1] - other[size+1]) > 2) continue;
    NSUInteger error = 0, visible = 0;
    for (NSUInteger j = 0; j < size; ++j) {
      visible += pixels[j] != 0 || other[j] != 0;
      error += pixels[j] != other[j];
    }
    if (visible && error * 12 <= visible && error < bestError) { bestError = error; best = i; }
  }
  return best;
}

// AppKit returns a snapshot for another application's cursor. Compare the image
// when the system does not return one of our process's singleton objects.
static int shape(void) {
  if (!CGCursorIsVisible()) return 11;
  NSCursor *current = NSCursor.currentSystemCursor;
  if (!current) return -1;
  static NSArray<NSCursor *> *standards;
  static NSArray<NSNumber *> *codes;
  static NSArray<NSData *> *images;
  static dispatch_once_t once;
  dispatch_once(&once, ^{
    NSMutableArray *c = [@[NSCursor.arrowCursor, NSCursor.IBeamCursor, NSCursor.IBeamCursorForVerticalLayout,
      NSCursor.pointingHandCursor, NSCursor.openHandCursor, NSCursor.closedHandCursor,
      NSCursor.crosshairCursor, NSCursor.resizeUpDownCursor, NSCursor.resizeDownCursor,
      NSCursor.resizeUpCursor, NSCursor.resizeLeftRightCursor, NSCursor.resizeLeftCursor,
      NSCursor.resizeRightCursor, NSCursor.operationNotAllowedCursor] mutableCopy];
    NSMutableArray *k = [@[@0,@1,@1,@2,@2,@2,@4,@5,@5,@5,@6,@6,@6,@10] mutableCopy];
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 150000
    if (@available(macOS 15.0, *)) {
      [c addObject:[NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopLeft inDirections:NSCursorFrameResizeDirectionsAll]];
      [c addObject:[NSCursor frameResizeCursorFromPosition:NSCursorFrameResizePositionTopRight inDirections:NSCursorFrameResizeDirectionsAll]];
      [k addObjectsFromArray:@[@7,@8]];
    }
#endif
    standards = [c copy]; codes = [k copy];
    NSMutableArray *representations = [NSMutableArray new];
    for (NSCursor *cursor in c) [representations addObject:signature(cursor) ?: [NSData data]];
    images = [representations copy];
  });
  NSUInteger index = [standards indexOfObjectIdenticalTo:current];
  if (index != NSNotFound) return codes[index].intValue;
  NSData *image = signature(current);
  if (!image) return 0;
  static NSData *previous;
  static int last;
  if (![image isEqualToData:previous]) {
    previous = image;
    index = matchSignature(image, images);
    last = index == NSNotFound ? 0 : codes[index].intValue;
  }
  return last;
}

static int sampleOnMain(void) {
  @autoreleasepool {
    @try { return shape(); }
    @catch (NSException *exception) { return -1; }
  }
}

int nexdesk_system_cursor(void) {
  @autoreleasepool {
    if (NSThread.isMainThread) return sampleOnMain();
    __block int value = -1;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_main_queue(), ^{ value = sampleOnMain(); dispatch_semaphore_signal(done); });
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC))) return -1;
    return value;
  }
}

// The headless agent runs Tokio off the main thread. Keep the main dispatch
// queue serviceable for AppKit and ScreenCaptureKit without opening a window.
void nexdesk_run_agent_loop(void) {
  @autoreleasepool {
    [NSRunLoop.currentRunLoop addPort:[NSPort port] forMode:NSDefaultRunLoopMode];
    CFRunLoopRun();
  }
}
void nexdesk_stop_agent_loop(void) {
  dispatch_async(dispatch_get_main_queue(), ^{ CFRunLoopStop(CFRunLoopGetMain()); });
}
