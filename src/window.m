/*
 * AppKit frontend for the Rust traffic meter.
 * All views, menus, and attributed text belong to the main thread. Rust's
 * capture worker submits copied frames through meter_frame; native input
 * callbacks send events back without touching the accounting state.
 */
#import <AppKit/AppKit.h>
#include <math.h>
extern void meter_key(int key);
extern void meter_size(int rows, int columns);
extern const char *meter_help(void);
extern const char *meter_licenses(void);

@interface MeterView : NSTextView
@end
@implementation MeterView
- (BOOL)acceptsFirstResponder { return YES; }
- (void)keyDown:(NSEvent *)e {
    NSString *s = e.charactersIgnoringModifiers;
    if (!s.length) return;
    unichar c = [s characterAtIndex:0];
    if ((e.modifierFlags & NSEventModifierFlagControl) && (c == 'c' || c == 3)) {
        [NSApp terminate:nil]; return;
    }
    switch(c) {
        case '?': [NSApp sendAction:@selector(showHelp:) to:NSApp.delegate from:self]; break;
        case NSUpArrowFunctionKey: meter_key('k'); break;
        case NSDownArrowFunctionKey: meter_key('j'); break;
        case 27: case 127: meter_key('b'); break;
        case ' ': case 'k': case 'j': case 'b': case 13: meter_key(c); break;
        default: [super keyDown:e];
    }
}
@end

@interface MeterApp : NSObject <NSApplicationDelegate,NSWindowDelegate,NSMenuDelegate>
@property(strong) NSWindow *window;
@property(strong) MeterView *view;
@property(strong) NSWindow *helpWindow;
@property(strong) NSWindow *licensesWindow;
@property(strong) NSWindow *aboutWindow;
@property(strong) NSMenu *helpMenu;
@end
static MeterApp *app;
static NSString *latest;
static size_t rowCount, selectedRow, pageCount;
static bool detailView;
// Apply presentation styles to a whole replacement frame; counters stay monospace.
static void showText(void) {
    if (app.view && latest) {
        NSMutableAttributedString *frame = [[NSMutableAttributedString alloc] initWithString:latest
            attributes:@{NSFontAttributeName:[NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular],
                         NSForegroundColorAttributeName:NSColor.textColor}];
        NSRange title = [latest lineRangeForRange:NSMakeRange(0,0)];
        [frame addAttribute:NSFontAttributeName value:[NSFont boldSystemFontOfSize:14] range:title];
        [latest enumerateSubstringsInRange:NSMakeRange(0,latest.length)
            options:NSStringEnumerationByLines usingBlock:^(NSString *line, NSRange range, NSRange enclosing, BOOL *stop) {
                (void)enclosing;
                (void)stop;
                if ([line containsString:@"Process (MiB)"] || [line containsString:@"Remote IP (MiB)"]) {
                    [frame addAttribute:NSFontAttributeName
                        value:[NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightSemibold] range:range];
                } else if ([line hasPrefix:@"Page "]) {
                    NSFont *italic = [NSFontManager.sharedFontManager
                        convertFont:[NSFont systemFontOfSize:12] toHaveTrait:NSItalicFontMask];
                    [frame addAttributes:@{NSFontAttributeName:italic,
                        NSForegroundColorAttributeName:NSColor.secondaryLabelColor} range:range];
                }
            }];
        [app.view.textStorage setAttributedString:frame];
    }
}
@implementation MeterApp
static NSMenu *addMenu(NSMenu *bar, NSString *title) {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:title];
    [bar addItemWithTitle:title action:nil keyEquivalent:@""].submenu = menu;
    return menu;
}
static void addCommand(NSMenu *menu, NSString *title, NSString *key, NSInteger command) {
    NSMenuItem *item = [menu addItemWithTitle:title action:@selector(navigate:) keyEquivalent:key];
    item.target = app;
    item.tag = command;
    item.keyEquivalentModifierMask = 0;
}
- (void)navigate:(NSMenuItem *)sender { meter_key((int)sender.tag); }
- (void)menuNeedsUpdate:(NSMenu *)menu {
    if (menu != self.helpMenu) return;
    // Keep Help limited to our own commands, including on macOS seed releases
    // that automatically inject an Apple feedback command. No private API or
    // localized system-title matching is needed.
    for (NSMenuItem *item in [menu.itemArray copy]) {
        if (item.action != @selector(showHelp:) && item.action != @selector(showLicenses:)) {
            [menu removeItem:item];
        }
    }
}
- (void)menuWillOpen:(NSMenu *)menu { [self menuNeedsUpdate:menu]; }
- (BOOL)validateMenuItem:(NSMenuItem *)item {
    if (item.action != @selector(navigate:)) return YES;
    if (!self.window.isKeyWindow) return NO;
    switch (item.tag) {
        case ' ': return pageCount > 1 || rowCount > 0;
        case 'k': return selectedRow > 0;
        case 'j': return selectedRow + 1 < rowCount;
        case 13: return !detailView && rowCount > 0;
        case 'b': return detailView;
        default: return NO;
    }
}
- (NSWindow *)documentWindow:(NSString *)title text:(NSString *)text size:(NSSize)size {
    // Keep the offline documents selectable, scrollable, and reusable after close.
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,size.width,size.height)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    window.title = title;
    window.releasedWhenClosed = NO;
    window.contentMinSize = NSMakeSize(420,260);
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:window.contentView.bounds];
    scroll.autoresizingMask = NSViewWidthSizable|NSViewHeightSizable;
    scroll.hasVerticalScroller = YES;
    NSTextView *textView = [[NSTextView alloc] initWithFrame:scroll.contentView.bounds];
    textView.editable = NO;
    textView.richText = NO;
    textView.font = [NSFont systemFontOfSize:13];
    textView.textColor = NSColor.textColor;
    textView.textContainerInset = NSMakeSize(16,16);
    textView.verticallyResizable = YES;
    textView.horizontallyResizable = NO;
    textView.autoresizingMask = NSViewWidthSizable;
    textView.textContainer.widthTracksTextView = YES;
    textView.string = text;
    [textView.textStorage addAttribute:NSFontAttributeName
        value:[NSFont boldSystemFontOfSize:14]
        range:[text lineRangeForRange:NSMakeRange(0,0)]];
    scroll.documentView = textView;
    window.contentView = scroll;
    [window center];
    return window;
}
- (void)showHelp:(id)sender {
    if (!self.helpWindow) {
        self.helpWindow = [self documentWindow:@"iPad Wi-Fi Meter Help"
            text:[NSString stringWithUTF8String:meter_help()] size:NSMakeSize(640,440)];
    }
    [self.helpWindow makeKeyAndOrderFront:nil];
}
- (void)showLicenses:(id)sender {
    if (!self.licensesWindow) {
        self.licensesWindow = [self documentWindow:@"Third-Party Licenses"
            text:[NSString stringWithUTF8String:meter_licenses()] size:NSMakeSize(760,540)];
    }
    [self.licensesWindow makeKeyAndOrderFront:nil];
}
- (void)showAbout:(id)sender {
    if (self.aboutWindow) {
        [self.aboutWindow makeKeyAndOrderFront:nil];
        return;
    }
    NSBundle *bundle = NSBundle.mainBundle;
    NSString *version = [bundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"] ?: @"0.1.0";
    NSString *date = [bundle objectForInfoDictionaryKey:@"MeterBuildDate"] ?: @"Local build";
    NSString *credit = @"Written by Allan M. Schiffman <ams@commerce.net> and OpenAI GPT-6.2 Astra, at the request of Emily Witkin.";
    NSString *notice = @"MIT License · Copyright © 2026 Allan M. Schiffman.\nProvided without warranty.";
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.alignment = NSTextAlignmentCenter;
    style.lineSpacing = 2;
    style.paragraphSpacing = 8;
    NSMutableAttributedString *text = [[NSMutableAttributedString alloc]
        initWithString:[NSString stringWithFormat:@"%@\n%@", credit, notice]
        attributes:@{NSFontAttributeName:[NSFont systemFontOfSize:12],
                     NSForegroundColorAttributeName:NSColor.labelColor,
                     NSParagraphStyleAttributeName:style}];
    [text addAttribute:NSLinkAttributeName value:[NSURL URLWithString:@"mailto:ams@commerce.net"]
        range:[text.string rangeOfString:@"ams@commerce.net"]];
    [text addAttribute:NSForegroundColorAttributeName value:NSColor.secondaryLabelColor
        range:[text.string rangeOfString:notice]];
    self.aboutWindow = [[NSPanel alloc] initWithContentRect:NSMakeRect(0,0,440,350)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable
        backing:NSBackingStoreBuffered defer:NO];
    self.aboutWindow.title = @"About iPad Wi-Fi Meter";
    self.aboutWindow.releasedWhenClosed = NO;
    NSView *content = self.aboutWindow.contentView;
    NSImageView *icon = [[NSImageView alloc] initWithFrame:NSMakeRect(184,266,72,72)];
    icon.image = NSApp.applicationIconImage;
    [content addSubview:icon];
    NSTextField *title = [NSTextField labelWithString:@"iPad Wi-Fi Meter"];
    title.font = [NSFont boldSystemFontOfSize:18];
    title.alignment = NSTextAlignmentCenter;
    title.frame = NSMakeRect(20,232,400,26);
    [content addSubview:title];
    NSTextField *build = [NSTextField labelWithString:
        [NSString stringWithFormat:@"Version %@ · Build date %@", version, date]];
    build.alignment = NSTextAlignmentCenter;
    build.textColor = NSColor.secondaryLabelColor;
    build.frame = NSMakeRect(20,204,400,20);
    [content addSubview:build];
    NSTextView *credits = [[NSTextView alloc] initWithFrame:NSMakeRect(24,64,392,128)];
    credits.editable = NO;
    credits.drawsBackground = NO;
    [credits.textStorage setAttributedString:text];
    [content addSubview:credits];
    NSButton *licenses = [NSButton buttonWithTitle:@"Third-Party Licenses…"
        target:self action:@selector(showLicenses:)];
    licenses.bordered = NO;
    licenses.attributedTitle = [[NSAttributedString alloc] initWithString:licenses.title
        attributes:@{NSForegroundColorAttributeName:NSColor.linkColor,
                     NSUnderlineStyleAttributeName:@(NSUnderlineStyleSingle)}];
    licenses.frame = NSMakeRect(100,22,240,28);
    [content addSubview:licenses];
    [self.aboutWindow center];
    [self.aboutWindow makeKeyAndOrderFront:nil];
}
- (void)installMenus {
    NSMenu *bar = [NSMenu new];
    NSMenu *application = addMenu(bar, @"iPad Wi-Fi Meter");
    [application addItemWithTitle:@"About iPad Wi-Fi Meter" action:@selector(showAbout:) keyEquivalent:@""].target = self;
    [application addItem:NSMenuItem.separatorItem];
    NSMenu *services = [[NSMenu alloc] initWithTitle:@"Services"];
    [application addItemWithTitle:@"Services" action:nil keyEquivalent:@""].submenu = services;
    NSApp.servicesMenu = services;
    [application addItem:NSMenuItem.separatorItem];
    [application addItemWithTitle:@"Hide iPad Wi-Fi Meter" action:@selector(hide:) keyEquivalent:@"h"];
    NSMenuItem *hideOthers = [application addItemWithTitle:@"Hide Others" action:@selector(hideOtherApplications:) keyEquivalent:@"h"];
    hideOthers.keyEquivalentModifierMask = NSEventModifierFlagOption | NSEventModifierFlagCommand;
    [application addItemWithTitle:@"Show All" action:@selector(unhideAllApplications:) keyEquivalent:@""];
    [application addItem:NSMenuItem.separatorItem];
    [application addItemWithTitle:@"Quit iPad Wi-Fi Meter" action:@selector(terminate:) keyEquivalent:@"q"];
    NSMenu *edit = addMenu(bar, @"Edit");
    [edit addItemWithTitle:@"Copy" action:@selector(copy:) keyEquivalent:@"c"];
    [edit addItemWithTitle:@"Select All" action:@selector(selectAll:) keyEquivalent:@"a"];
    NSMenu *view = addMenu(bar, @"View");
    addCommand(view, @"Next Page", @" ", ' ');
    [view addItem:NSMenuItem.separatorItem];
    addCommand(view, @"Select Previous Row", @"\uF700", 'k');
    addCommand(view, @"Select Next Row", @"\uF701", 'j');
    addCommand(view, @"Show Remote Addresses", @"\r", 13);
    addCommand(view, @"Back to Processes", @"\033", 'b');
    NSMenu *window = addMenu(bar, @"Window");
    [window addItemWithTitle:@"Minimize" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [window addItemWithTitle:@"Zoom" action:@selector(performZoom:) keyEquivalent:@""];
    [window addItemWithTitle:@"Close Window" action:@selector(performClose:) keyEquivalent:@"w"];
    [window addItem:NSMenuItem.separatorItem];
    [window addItemWithTitle:@"Bring All to Front" action:@selector(arrangeInFront:) keyEquivalent:@""];
    NSApp.windowsMenu = window;
    NSMenu *help = addMenu(bar, @"Help");
    self.helpMenu = help;
    help.delegate = self;
    NSMenuItem *helpItem = [help addItemWithTitle:@"iPad Wi-Fi Meter Help"
        action:@selector(showHelp:) keyEquivalent:@"?"];
    helpItem.target = self;
    helpItem.keyEquivalentModifierMask = 0;
    [help addItemWithTitle:@"Third-Party Licenses…"
        action:@selector(showLicenses:) keyEquivalent:@""].target = self;
    NSApp.helpMenu = help;
    NSApp.mainMenu = bar;
}
- (void)windowWillClose:(NSNotification *)n {
    if (n.object == self.window) [NSApp terminate:nil];
}
- (void)windowDidResize:(NSNotification *)n {
    if (!self.view) return;
    NSFont *font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular];
    CGFloat line = [self.view.layoutManager defaultLineHeightForFont:font];
    CGFloat col = [@"0" sizeWithAttributes:@{NSFontAttributeName:font}].width;
    meter_size((int)floor((self.view.bounds.size.height-20)/line),
               (int)floor((self.view.bounds.size.width-30)/col));
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)a { return YES; }
- (void)applicationDidFinishLaunching:(NSNotification *)n {
    [self installMenus];
    self.window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,920,510)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskMiniaturizable|NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    self.window.releasedWhenClosed = NO;
    self.window.title = @"iPad Wi-Fi Meter";
    self.window.contentMinSize = NSMakeSize(660,230);
    self.view = [[MeterView alloc] initWithFrame:self.window.contentView.bounds];
    self.view.editable = NO; self.view.selectable = YES; self.view.richText = NO;
    self.view.textContainerInset = NSMakeSize(10,10);
    self.view.font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular];
    self.view.autoresizingMask = NSViewWidthSizable|NSViewHeightSizable;
    self.window.contentView = self.view;
    self.window.delegate = self;
    [self.window center]; [self.window makeKeyAndOrderFront:nil];
    [self.window makeFirstResponder:self.view];
    [self windowDidResize:[NSNotification notificationWithName:NSWindowDidResizeNotification object:self.window]];
    showText();
    [NSApp activateIgnoringOtherApps:YES];
}
@end
void meter_window(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        app = [MeterApp new]; NSApp.delegate = app;
        [NSApp run];
    }
}
void meter_frame(const char *text, size_t rows, size_t cursor, size_t pages, bool detail) {
    @autoreleasepool {
        // Copy while Rust's CString is still valid, before the asynchronous hop.
        NSString *frame = [NSString stringWithUTF8String:text];
        dispatch_async(dispatch_get_main_queue(), ^{ latest = frame; rowCount=rows; selectedRow=cursor; pageCount=pages; detailView=detail; showText(); });
    }
}
