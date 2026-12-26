#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <IOKit/IOKitLib.h>
#include <libproc.h>
#include <mach/mach_time.h>
#include <sys/resource.h>
#include <signal.h>

static pid_t pid;
static CGWindowID window;
static SCContentFilter *filter;
static BOOL busy;
static int white = -1;
static CFTimeInterval lastFrame;

static int whitePercent(CGImageRef image) {
    uint8_t pixels[54][96][4];
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    CGContextRef ctx = CGBitmapContextCreate(pixels, 96, 54, 8, sizeof(pixels[0]), space,
                                             kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if (!ctx) return -1;
    CGContextClearRect(ctx, CGRectMake(0, 0, 96, 54));
    CGContextDrawImage(ctx, CGRectMake(0, 0, 96, 54), image);
    CGContextRelease(ctx);
    int count = 0;
    for (int y = 4; y < 50; y++) for (int x = 4; x < 92; x++) {
        const uint8_t *p = pixels[y][x];
        count += p[0] >= 235 && p[1] >= 235 && p[2] >= 235;
    }
    return count * 100 / (46 * 88);
}

static void measureWindow(BOOL capture) {
    CGWindowID found = 0;
    double aspect = 1;
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
    for (NSDictionary *w in windows) {
        if ([w[(id)kCGWindowOwnerPID] intValue] != pid || [w[(id)kCGWindowLayer] intValue] != 0) continue;
        NSDictionary *b = w[(id)kCGWindowBounds];
        if ([b[@"Width"] intValue] >= 640 && [b[@"Height"] intValue] >= 360) {
            found = [w[(id)kCGWindowNumber] unsignedIntValue];
            aspect = [b[@"Height"] doubleValue] / [b[@"Width"] doubleValue];
            break;
        }
    }
    if (window != found) { window = found; filter = nil; white = -1; }
    if (!found || busy || !capture) return;
    busy = YES;
    if (!filter) {
        [SCShareableContent getShareableContentExcludingDesktopWindows:YES onScreenWindowsOnly:YES
            completionHandler:^(SCShareableContent *content, NSError *error) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    for (SCWindow *w in content.windows) {
                        if (found == window && w.windowID == found && w.owningApplication.processID == pid) {
                            filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:w];
                            break;
                        }
                    }
                    busy = NO;
                });
            }];
        return;
    }
    SCStreamConfiguration *cfg = [SCStreamConfiguration new];
    cfg.width = 192;
    cfg.height = MAX(2, (int)round(192 * aspect));
    cfg.showsCursor = NO;
    cfg.ignoreShadowsSingleWindow = YES;
    cfg.scalesToFit = YES;
    [SCScreenshotManager captureImageWithFilter:filter configuration:cfg completionHandler:^(CGImageRef image, NSError *error) {
        int value = image ? whitePercent(image) : -1;
        dispatch_async(dispatch_get_main_queue(), ^{
            if (window == found) { white = value; lastFrame = CFAbsoluteTimeGetCurrent(); }
            busy = NO;
        });
    }];
}

static void resourceCounts(int *assets, int *audio, int *other) {
    struct proc_fdinfo fds[4096];
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, sizeof(fds));
    if (bytes <= 0) { *assets = *audio = *other = -1; return; }
    *assets = *audio = *other = 0;
    for (size_t i = 0; i < (size_t)bytes / sizeof(fds[0]); i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_VNODE) continue;
        struct vnode_fdinfowithpath info;
        if (proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDVNODEPATHINFO, &info, sizeof(info)) != sizeof(info)) continue;
        const char *path = info.pvip.vip_path;
        if (strcasestr(path, "/AssetBundles/")) (*assets)++;
        else if (strcasestr(path, "/AudioAssets/")) (*audio)++;
        else if (strcasestr(path, "/YuanShen_Data/")) (*other)++;
    }
}

static BOOL capture;
static io_service_t gpu;
static mach_timebase_info_data_t tb;

int startup_begin(int game, int screen) {
    @autoreleasepool {
        pid = game;
        window = 0;
        white = -1;
        filter = nil;
        capture = screen && CGPreflightScreenCaptureAccess();
        if (gpu) IOObjectRelease(gpu);
        gpu = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("NVAccel"));
        mach_timebase_info(&tb);
        return capture;
    }
}

int startup_sample(char *out, size_t size) {
    @autoreleasepool {
        static int assets = -1, audio = -1, other = -1;
        static unsigned tick;
        struct rusage_info_v2 u = {0};
        if (proc_pid_rusage(pid, RUSAGE_INFO_V2, (rusage_info_t *)&u)) return 0;
        double cpu = (double)(u.ri_user_time + u.ri_system_time) * tb.numer / tb.denom / 1e9;
        double t = NSDate.date.timeIntervalSince1970;
        measureWindow(capture);
        if (tick++ % 2 == 0) resourceCounts(&assets, &audio, &other);
        NSDictionary *stats = gpu ? CFBridgingRelease(IORegistryEntryCreateCFProperty(gpu, CFSTR("PerformanceStatistics"), NULL, 0)) : nil;
        NSNumber *load = stats[@"GPU Core Utilization %"];
        int value = CFAbsoluteTimeGetCurrent() - lastFrame < 0.55 ? white : -1;
        int n = snprintf(out, size, "%.6f\t%.6f\t%llu\t%llu\t%llu\t%d\t%d\t%d\t%d\t%d\t%d\n", t, cpu,
               u.ri_diskio_bytesread, u.ri_diskio_byteswritten, u.ri_resident_size, assets, audio, other,
               load ? load.intValue : -1, !!window, value);
        return n > 0 && (size_t)n < size;
    }
}

void startup_wait(void) {
    @autoreleasepool {
        [[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.25]];
    }
}
