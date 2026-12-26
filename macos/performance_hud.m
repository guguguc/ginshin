// A click-through macOS companion to DXVK's in-game FPS counter.
#import <Cocoa/Cocoa.h>
#import <IOKit/IOKitLib.h>
#import <mach/mach.h>
#include <unistd.h>

static NSString *cpuLoad(void) {
    static host_cpu_load_info_data_t last;
    static BOOL ready;
    static mach_port_t host;
    if (!host) host = mach_host_self();
    host_cpu_load_info_data_t now;
    mach_msg_type_number_t count = HOST_CPU_LOAD_INFO_COUNT;
    if (host_statistics(host, HOST_CPU_LOAD_INFO,
                        (host_info_t)&now, &count) != KERN_SUCCESS) return @"--";
    uint64_t total = 0;
    for (int i = 0; i < CPU_STATE_MAX; i++) total += now.cpu_ticks[i] - last.cpu_ticks[i];
    unsigned idle = now.cpu_ticks[CPU_STATE_IDLE] - last.cpu_ticks[CPU_STATE_IDLE];
    last = now;
    if (!ready || !total) { ready = YES; return @"--"; }
    return [NSString stringWithFormat:@"%.0f%%", 100.0 * (total - idle) / total];
}

static NSString *gpuLoad(io_service_t gpu) {
    if (!gpu) return @"--";
    NSDictionary *stats = CFBridgingRelease(IORegistryEntryCreateCFProperty(
        gpu, CFSTR("PerformanceStatistics"), kCFAllocatorDefault, 0));
    NSNumber *value = stats[@"GPU Core Utilization %"] ?: stats[@"Device Utilization %"];
    if (![value isKindOfClass:NSNumber.class] || value.doubleValue < 0 || value.doubleValue > 100)
        return @"--";
    return [NSString stringWithFormat:@"%.0f%%", value.doubleValue];
}

// Window bounds and owner PID are available without screen recording permission.
static CGRect gameBounds(void) {
    NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (![app.executableURL.lastPathComponent hasPrefix:@"wine"]) return CGRectZero;
    NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    CGRect best = CGRectZero;
    for (NSDictionary *item in windows) {
        if ([item[(id)kCGWindowOwnerPID] intValue] != app.processIdentifier ||
            [item[(id)kCGWindowLayer] intValue] != 0) continue;
        CGRect frame;
        if (CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)item[(id)kCGWindowBounds], &frame)
            && frame.size.width >= 600 && frame.size.height >= 360
            && frame.size.width * frame.size.height > best.size.width * best.size.height) best = frame;
    }
    return best;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        pid_t parent = getppid();
        io_service_t gpu = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("NVAccel"));
        if (!gpu) gpu = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOAccelerator"));
        cpuLoad();
        if (argc == 2 && !strcmp(argv[1], "--sample")) {
            usleep(600000);
            printf("CPU %s  GPU %s\n", cpuLoad().UTF8String, gpuLoad(gpu).UTF8String);
            if (gpu) IOObjectRelease(gpu);
            return 0;
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        NSPanel *hud = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 194, 28)
            styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        hud.opaque = NO;
        hud.hidesOnDeactivate = NO;
        hud.ignoresMouseEvents = YES;
        hud.backgroundColor = [NSColor colorWithWhite:0.04 alpha:0.75];
        hud.level = NSStatusWindowLevel;
        hud.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
            NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
        NSTextField *text = [NSTextField labelWithString:@""];
        text.frame = NSMakeRect(0, 4, 194, 20);
        text.alignment = NSTextAlignmentCenter;
        text.font = [NSFont monospacedSystemFontOfSize:15 weight:NSFontWeightSemibold];
        text.textColor = NSColor.whiteColor;
        [hud.contentView addSubview:text];
        [NSTimer scheduledTimerWithTimeInterval:0.5 repeats:YES block:^(NSTimer * __unused timer) {
            if (getppid() != parent) { [NSApp terminate:nil]; return; }
            NSString *cpu = cpuLoad();
            CGRect bounds = gameBounds();
            if (CGRectIsEmpty(bounds)) { if (hud.visible) [hud orderOut:nil]; return; }
            text.stringValue = [NSString stringWithFormat:@"GPU %@   CPU %@", gpuLoad(gpu), cpu];
            CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame) - CGRectGetMinY(bounds);
            [hud setFrameTopLeftPoint:NSMakePoint(CGRectGetMaxX(bounds) - 210, top - 42)];
            if (!hud.visible) [hud orderFrontRegardless];
        }];
        [NSApp run];
        if (gpu) IOObjectRelease(gpu);
    }
    return 0;
}
