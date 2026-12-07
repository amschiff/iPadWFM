#import <AppKit/AppKit.h>
#include <math.h>
extern void meter_key(int key);
extern void meter_size(int rows, int columns);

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
        case NSUpArrowFunctionKey: meter_key('k'); break;
        case NSDownArrowFunctionKey: meter_key('j'); break;
        case 27: case 127: meter_key('b'); break;
        case ' ': case 'k': case 'j': case 'b': case 13: meter_key(c); break;
        default: [super keyDown:e];
    }
}
@end

@interface MeterApp : NSObject <NSApplicationDelegate,NSWindowDelegate>
@property(strong) NSWindow *window;
@property(strong) MeterView *view;
@end
static MeterApp *app;
static NSString *latest;
static size_t rowCount, selectedRow, pageCount;
static bool detailView;
static void showText(void) {
    if (app.view && latest) {
        app.view.string = latest;
        app.view.font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular];
        app.view.textColor = NSColor.textColor;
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
- (void)showAbout:(id)sender {
    NSBundle *bundle = NSBundle.mainBundle;
    NSString *version = [bundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
    NSString *date = [bundle objectForInfoDictionaryKey:@"MeterBuildDate"];
    NSString *credit = @"Written by Allan M. Schiffman <ams@commerce.net> and OpenAI GPT-6.2 Astra, at the request of Emily Witkin.";
    NSString *notice = @"This program may be used by anyone without limitation. No warranty, expressed or implied.";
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
    [NSApp orderFrontStandardAboutPanelWithOptions:@{
        NSAboutPanelOptionApplicationName:@"iPad Wi-Fi Meter",
        NSAboutPanelOptionApplicationIcon:NSApp.applicationIconImage,
        NSAboutPanelOptionApplicationVersion:version,
        NSAboutPanelOptionVersion:[@"Build date " stringByAppendingString:date],
        NSAboutPanelOptionCredits:text
    }];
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
    NSApp.mainMenu = bar;
}
- (void)windowWillClose:(NSNotification *)n {
    if (n.object == self.window) [NSApp terminate:nil];
}
- (void)windowDidResize:(NSNotification *)n {
    if (!self.view) return;
    NSFont *font = self.view.font;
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
    [self windowDidResize:nil]; showText();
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
        NSString *frame = [NSString stringWithUTF8String:text];
        dispatch_async(dispatch_get_main_queue(), ^{ latest = frame; rowCount=rows; selectedRow=cursor; pageCount=pages; detailView=detail; showText(); });
    }
}
