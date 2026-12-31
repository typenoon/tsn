// tsn:window / tsn:text on macOS. tsn's event loop stays in charge: there is no [NSApp run]. A small thread ticks a pipe
// the loop watches; on each tick the script calls tsn_win_pump, which hands waiting AppKit events to their views, and
// the views only append flat records to a queue the script then drains. No script code ever runs from inside AppKit.
#import <Cocoa/Cocoa.h>
#import <CoreText/CoreText.h>
#import <ImageIO/ImageIO.h>
#import <QuartzCore/QuartzCore.h>
#include <pthread.h>
#include <stdatomic.h>
#include <unistd.h>
#include "tsn_win.h"

typedef struct { int kind; double v[6]; char *text; } Ev;
static Ev *gQ = NULL;
static size_t gQn = 0, gQcap = 0, gQhead = 0;
static char *gLastText = NULL;
static NSWindow *gWindow = nil;
static NSView *gView = nil;
static NSCursor *gCursor = nil;
static int gPipe[2] = { -1, -1 };
static atomic_bool gTickPending = false, gOpen = false;
// Ticks left at the fast rate: input keeps it topped up, so an idle window polls slowly and a busy one every 8 ms.
static atomic_int gBusy = 120;
// Text input: while the program takes text, keys go through the system's input methods first. gMarked is the text
// being composed (not yet chosen), gCaret where the program draws its caret (view points), gKeyEvent the key in hand.
static bool gTextOn = false;
static NSString *gMarked = nil;
static NSRect gCaret;
static NSEvent *gKeyEvent = nil;

static void push(int kind, double a, double b, double c, double d, double e, double f, const char *text) {
  if (gQn == gQcap) { gQcap = gQcap ? gQcap * 2 : 64; gQ = realloc(gQ, gQcap * sizeof(Ev)); }
  gQ[gQn++] = (Ev){ kind, { a, b, c, d, e, f }, text ? strdup(text) : NULL };
  atomic_store(&gBusy, 120);
}

static double mods_of(NSEvent *e) {
  NSEventModifierFlags f = e.modifierFlags;
  return ((f & NSEventModifierFlagShift) ? 1 : 0) | ((f & NSEventModifierFlagControl) ? 2 : 0) |
         ((f & NSEventModifierFlagOption) ? 4 : 0) | ((f & NSEventModifierFlagCommand) ? 8 : 0);
}

@interface TsnView : NSView <NSDraggingDestination, NSTextInputClient>
@end
@implementation TsnView
- (instancetype)initWithFrame:(NSRect)frame {
  if ((self = [super initWithFrame:frame])) {
    self.wantsLayer = YES;
    [self registerForDraggedTypes:@[ NSPasteboardTypeFileURL ]];
    [self addTrackingArea:[[NSTrackingArea alloc] initWithRect:NSZeroRect
                                                       options:NSTrackingMouseMoved | NSTrackingMouseEnteredAndExited | NSTrackingActiveInKeyWindow |
                                                               NSTrackingInVisibleRect | NSTrackingCursorUpdate
                                                         owner:self
                                                      userInfo:nil]];
  }
  return self;
}
- (CALayer *)makeBackingLayer {
  CAMetalLayer *layer = [CAMetalLayer layer];
  layer.opaque = YES;
  layer.contentsGravity = kCAGravityTopLeft;
  return layer;
}
- (void)viewDidChangeEffectiveAppearance {
  [super viewDidChangeEffectiveAppearance];
  push(TSN_EV_APPEARANCE, tsn_win_dark() ? 1 : 0, 0, 0, 0, 0, 0, NULL);
}
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)e { return YES; }
- (void)sync {
  if (!self.window) return;
  CGFloat scale = self.window.backingScaleFactor;
  CGSize px = [self convertSizeToBacking:self.bounds.size];
  if (px.width < 1 || px.height < 1) return;
  CAMetalLayer *layer = (CAMetalLayer *)self.layer;
  layer.contentsScale = scale;
  layer.drawableSize = px;
  push(TSN_EV_RESIZE, px.width, px.height, scale, 0, 0, 0, NULL);
}
- (void)setFrameSize:(NSSize)size { [super setFrameSize:size]; [self sync]; }
- (void)viewDidChangeBackingProperties { [super viewDidChangeBackingProperties]; [self sync]; }
- (void)pointer:(int)kind event:(NSEvent *)e {
  NSPoint q = [self convertPoint:e.locationInWindow fromView:nil];
  CGFloat s = self.window.backingScaleFactor;
  push(TSN_EV_POINTER, kind, q.x * s, q.y * s, (double)e.buttonNumber, (kind == 1 || kind == 2) ? (double)e.clickCount : 0, mods_of(e), NULL);
}
- (void)mouseDown:(NSEvent *)e { [self pointer:1 event:e]; }
- (void)mouseUp:(NSEvent *)e { [self pointer:2 event:e]; }
- (void)rightMouseDown:(NSEvent *)e { [self pointer:1 event:e]; }
- (void)rightMouseUp:(NSEvent *)e { [self pointer:2 event:e]; }
// The middle button and any further ones: buttonNumber says which.
- (void)otherMouseDown:(NSEvent *)e { [self pointer:1 event:e]; }
- (void)otherMouseUp:(NSEvent *)e { [self pointer:2 event:e]; }
- (void)rightMouseDragged:(NSEvent *)e { [self pointer:0 event:e]; }
- (void)otherMouseDragged:(NSEvent *)e { [self pointer:0 event:e]; }
- (void)mouseDragged:(NSEvent *)e { [self pointer:0 event:e]; }
- (void)mouseMoved:(NSEvent *)e { [self pointer:0 event:e]; }
- (void)mouseExited:(NSEvent *)e { [self pointer:3 event:e]; }
- (void)cursorUpdate:(NSEvent *)e { [(gCursor ?: NSCursor.arrowCursor) set]; }
- (void)scrollWheel:(NSEvent *)e {
  NSPoint q = [self convertPoint:e.locationInWindow fromView:nil];
  CGFloat s = self.window.backingScaleFactor;
  CGFloat unit = e.hasPreciseScrollingDeltas ? s : s * 40;
  push(TSN_EV_WHEEL, q.x * s, q.y * s, -e.scrollingDeltaX * unit, -e.scrollingDeltaY * unit, mods_of(e), 0, NULL);
}
- (void)pushKey:(NSEvent *)e {
  const char *name = NULL;
  switch (e.keyCode) {
    case 125: name = "ArrowDown"; break;
    case 126: name = "ArrowUp"; break;
    case 123: name = "ArrowLeft"; break;
    case 124: name = "ArrowRight"; break;
    case 116: name = "PageUp"; break;
    case 121: name = "PageDown"; break;
    case 115: name = "Home"; break;
    case 119: name = "End"; break;
    case 36: case 76: name = "Enter"; break;
    case 49: name = " "; break;
    case 48: name = "Tab"; break;
    case 53: name = "Escape"; break;
    case 51: name = "Backspace"; break;
    case 117: name = "Delete"; break;
  }
  NSString *chars = e.charactersIgnoringModifiers;
  if (!name && chars.length) name = chars.UTF8String;
  if (name) push(TSN_EV_KEY, mods_of(e), e.isARepeat ? 1 : 0, 0, 0, 0, 0, name);
}
- (void)keyDown:(NSEvent *)e {
  // While the program takes text, the input method has the key first: it answers with text (insertText), with text
  // still being composed (setMarkedText), or hands the key back (doCommandBySelector) and it is reported as a key.
  // Command is never theirs; Control only while they are composing (some edit the composition with it).
  NSEventModifierFlags f = e.modifierFlags;
  if (gTextOn && !(f & NSEventModifierFlagCommand) && (gMarked || !(f & NSEventModifierFlagControl))) {
    gKeyEvent = e;
    [self interpretKeyEvents:@[ e ]];
    gKeyEvent = nil;
    return;
  }
  [self pushKey:e];
}
static NSString *plain(id string) { return [string isKindOfClass:NSAttributedString.class] ? [(NSAttributedString *)string string] : (NSString *)string; }
- (void)insertText:(id)string replacementRange:(NSRange)range {
  if (!gTextOn) return;
  NSString *t = plain(string);
  // Text that takes the place of what was just typed (an accent chosen for a held letter): the program's caret is at
  // the end of its text, so the characters to replace are taken back first, as Backspace would.
  if (!gMarked && range.location != NSNotFound) {
    for (NSUInteger i = 0; i < range.length && i < 8; i++) push(TSN_EV_KEY, 0, 0, 0, 0, 0, 0, "Backspace");
  }
  gMarked = nil;
  push(TSN_EV_TEXT, 0, 0, 0, 0, 0, 0, t.UTF8String ?: "");
}
- (void)setMarkedText:(id)string selectedRange:(NSRange)selected replacementRange:(NSRange)range {
  if (!gTextOn) return;
  NSString *t = plain(string);
  gMarked = t.length ? [t copy] : nil;
  push(TSN_EV_COMPOSE, selected.location == NSNotFound ? (double)t.length : (double)selected.location, 0, 0, 0, 0, 0, t.UTF8String ?: "");
}
// The text being composed is taken as it stands.
- (void)unmarkText {
  if (!gMarked || !gTextOn) return;
  NSString *t = gMarked;
  gMarked = nil;
  push(TSN_EV_TEXT, 0, 0, 0, 0, 0, 0, t.UTF8String ?: "");
}
- (void)doCommandBySelector:(SEL)selector {
  NSEvent *e = gKeyEvent;
  gKeyEvent = nil;   // one key is reported once, however many commands it stands for
  if (e) [self pushKey:e];
}
- (BOOL)hasMarkedText { return gMarked != nil; }
- (NSRange)markedRange { return gMarked ? NSMakeRange(0, gMarked.length) : NSMakeRange(NSNotFound, 0); }
- (NSRange)selectedRange { return NSMakeRange(NSNotFound, 0); }
- (NSArray<NSAttributedStringKey> *)validAttributesForMarkedText { return @[]; }
- (NSAttributedString *)attributedSubstringForProposedRange:(NSRange)range actualRange:(NSRangePointer)actual { return nil; }
- (NSUInteger)characterIndexForPoint:(NSPoint)point { return 0; }
// Where the list of candidates goes: by the program's caret.
- (NSRect)firstRectForCharacterRange:(NSRange)range actualRange:(NSRangePointer)actual {
  return [self.window convertRectToScreen:[self convertRect:gCaret toView:nil]];
}
// A drag of files over the view: 1 when it enters, 0 when it leaves or ends, so the program can show where a drop lands.
- (NSDragOperation)draggingEntered:(id<NSDraggingInfo>)sender { push(TSN_EV_DROP, 1, 0, 0, 0, 0, 0, NULL); return NSDragOperationCopy; }
- (void)draggingExited:(id<NSDraggingInfo>)sender { push(TSN_EV_DROP, 0, 0, 0, 0, 0, 0, NULL); }
- (void)draggingEnded:(id<NSDraggingInfo>)sender { push(TSN_EV_DROP, 0, 0, 0, 0, 0, 0, NULL); }
- (BOOL)performDragOperation:(id<NSDraggingInfo>)sender {
  NSArray<NSURL *> *urls = [sender.draggingPasteboard readObjectsForClasses:@[ NSURL.class ]
                                                                    options:@{NSPasteboardURLReadingFileURLsOnlyKey : @YES}];
  for (NSURL *u in urls) push(TSN_EV_OPEN, 0, 0, 0, 0, 0, 0, u.path.fileSystemRepresentation);
  return urls.count > 0;
}
@end

@interface TsnDelegate : NSObject <NSApplicationDelegate, NSWindowDelegate>
@end
@implementation TsnDelegate
- (void)applicationDidFinishLaunching:(NSNotification *)note {
  // Launching is finished; give the main thread back to tsn's loop (the event below makes -run return).
  [NSApp stop:nil];
  [NSApp postEvent:[NSEvent otherEventWithType:NSEventTypeApplicationDefined location:NSZeroPoint modifierFlags:0 timestamp:0
                                  windowNumber:0 context:nil subtype:0 data1:0 data2:0]
           atStart:YES];
}
- (void)application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls {
  for (NSURL *u in urls) push(TSN_EV_OPEN, 0, 0, 0, 0, 0, 0, u.path.fileSystemRepresentation);
}
- (void)menu:(NSMenuItem *)item { push(TSN_EV_MENU, (double)item.tag, 0, 0, 0, 0, 0, NULL); }
- (BOOL)windowShouldClose:(NSWindow *)w { push(TSN_EV_CLOSE, 0, 0, 0, 0, 0, 0, NULL); return NO; }
- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)app {
  push(TSN_EV_CLOSE, 0, 0, 0, 0, 0, 0, NULL);
  return NSTerminateCancel;
}
@end
static TsnDelegate *gDelegate = nil;

static void *tick_main(void *arg) {
  (void)arg;
  while (atomic_load(&gOpen)) {
    int busy = atomic_load(&gBusy);
    if (busy > 0) atomic_store(&gBusy, busy - 1);
    usleep(busy > 0 ? 8000 : 50000);
    if (!atomic_exchange(&gTickPending, true)) { char c = 1; if (write(gPipe[1], &c, 1) < 0) {} }
  }
  return NULL;
}

void *tsn_win_open(double width, double height, const char *title) {
  @autoreleasepool {
    if (gWindow) return (__bridge void *)gView.layer;
    NSApplication *app = NSApplication.sharedApplication;
    app.activationPolicy = NSApplicationActivationPolicyRegular;
    gDelegate = [TsnDelegate new];
    app.delegate = gDelegate;
    [app run];   // returns at once: see applicationDidFinishLaunching

    NSRect frame = NSMakeRect(0, 0, width, height);
    gWindow = [[NSWindow alloc] initWithContentRect:frame
                                          styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable |
                                                    NSWindowStyleMaskResizable
                                            backing:NSBackingStoreBuffered
                                              defer:NO];
    gWindow.title = title ? @(title) : @"";
    gWindow.releasedWhenClosed = NO;
    gWindow.delegate = gDelegate;
    gWindow.minSize = NSMakeSize(320, 200);
    [gWindow center];
    [gWindow setFrameAutosaveName:@"tsn-main"];
    gView = [[TsnView alloc] initWithFrame:frame];
    gWindow.contentView = gView;
    [(TsnView *)gView sync];
    [gWindow makeKeyAndOrderFront:nil];
    [gWindow makeFirstResponder:gView];
    [app activateIgnoringOtherApps:YES];

    if (pipe(gPipe) == 0) {
      atomic_store(&gOpen, true);
      pthread_t t;
      pthread_create(&t, NULL, tick_main, NULL);
      pthread_detach(t);
    }
    return (__bridge void *)gView.layer;
  }
}

int tsn_win_fd(void) { return gPipe[0]; }

int tsn_win_pump(void) {
  @autoreleasepool {
    char buf[16];
    if (gPipe[0] >= 0 && atomic_exchange(&gTickPending, false)) { if (read(gPipe[0], buf, sizeof buf) < 0) {} }
    for (;;) {
      NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny untilDate:nil inMode:NSDefaultRunLoopMode dequeue:YES];
      if (!e) break;
      [NSApp sendEvent:e];
    }
    [NSApp updateWindows];
  }
  return (int)(gQn - gQhead);
}

int tsn_win_event(double v[6], const char **text) {
  free(gLastText); gLastText = NULL;
  if (gQhead == gQn) { gQhead = gQn = 0; *text = NULL; return TSN_EV_NONE; }
  Ev *e = &gQ[gQhead++];
  memcpy(v, e->v, sizeof e->v);
  gLastText = e->text;
  *text = e->text;
  return e->kind;
}

void tsn_win_size(double v[3]) {
  v[0] = v[1] = 0; v[2] = 1;
  if (!gView) return;
  CGSize px = [gView convertSizeToBacking:gView.bounds.size];
  v[0] = px.width; v[1] = px.height; v[2] = gWindow.backingScaleFactor;
}

void tsn_win_set_title(const char *title) { if (gWindow && title) gWindow.title = @(title); }

void tsn_win_set_cursor(int kind) {
  switch (kind) {
    case 1: gCursor = NSCursor.pointingHandCursor; break;
    case 2: gCursor = NSCursor.resizeLeftRightCursor; break;
    case 3: gCursor = NSCursor.IBeamCursor; break;
    case 4: gCursor = NSCursor.resizeUpDownCursor; break;
    default: gCursor = NSCursor.arrowCursor; break;
  }
  if (gWindow) [gCursor set];
}

void tsn_win_copy(const char *text) {
  if (!text) return;
  NSString *s = @(text);
  if (!s) return;
  [NSPasteboard.generalPasteboard clearContents];
  [NSPasteboard.generalPasteboard setString:s forType:NSPasteboardTypeString];
}

char *tsn_win_pick(bool folders, bool files) {
  @autoreleasepool {
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.canChooseDirectories = folders;
    panel.canChooseFiles = files;
    panel.allowsMultipleSelection = NO;
    if ([panel runModal] != NSModalResponseOK || !panel.URL) return NULL;
    return strdup(panel.URL.path.fileSystemRepresentation);
  }
}

void tsn_win_menus(const char *spec) {
  @autoreleasepool {
    if (!NSApp || !spec) return;
    NSMenu *bar = [NSMenu new];
    NSMenu *cur = nil;
    BOOL first = YES;
    for (NSString *line in [@(spec) componentsSeparatedByString:@"\n"]) {
      if (!line.length) continue;
      if (![line hasPrefix:@"\t"]) {
        cur = [[NSMenu alloc] initWithTitle:line];
        NSMenuItem *holder = [NSMenuItem new];
        holder.submenu = cur;
        [bar addItem:holder];
        if (first) {
          // The application menu always can hide and quit.
          [cur addItemWithTitle:[@"Hide " stringByAppendingString:line] action:@selector(hide:) keyEquivalent:@"h"];
          [cur addItem:NSMenuItem.separatorItem];
          [cur addItemWithTitle:[@"Quit " stringByAppendingString:line] action:@selector(terminate:) keyEquivalent:@"q"];
          first = NO;
        }
        continue;
      }
      NSArray<NSString *> *f = [line componentsSeparatedByString:@"\t"];
      if (!cur || f.count < 4) continue;
      if (!f[1].length) { [cur addItem:NSMenuItem.separatorItem]; continue; }
      NSMenuItem *it = [[NSMenuItem alloc] initWithTitle:f[1] action:@selector(menu:) keyEquivalent:f[2]];
      it.target = gDelegate;
      it.tag = f[3].integerValue;
      if (f.count > 4 && [f[4] isEqualToString:@"1"]) it.state = NSControlStateValueOn;
      // items of the application menu go above Hide / Quit
      if (cur == bar.itemArray.firstObject.submenu) [cur insertItem:it atIndex:cur.numberOfItems - 3];
      else [cur addItem:it];
    }
    NSApp.mainMenu = bar;
  }
}

bool tsn_win_dark(void) {
  @autoreleasepool {
    NSAppearance *a = gView ? gView.effectiveAppearance : (NSApp ? NSApp.effectiveAppearance : nil);
    if (!a) return false;
    NSAppearanceName best = [a bestMatchFromAppearancesWithNames:@[ NSAppearanceNameAqua, NSAppearanceNameDarkAqua ]];
    return [best isEqualToString:NSAppearanceNameDarkAqua];
  }
}

void tsn_win_set_appearance(int mode) {
  if (!NSApp) return;
  // nil follows the system; the view reports the change (viewDidChangeEffectiveAppearance)
  NSApp.appearance = mode == 1 ? [NSAppearance appearanceNamed:NSAppearanceNameAqua]
                   : mode == 2 ? [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua] : nil;
}

void tsn_win_text_input(bool on, double x, double y, double w, double h) {
  if (!gView || !gWindow) return;
  @autoreleasepool {
    CGFloat s = gWindow.backingScaleFactor > 0 ? gWindow.backingScaleFactor : 1;
    gCaret = NSMakeRect(x / s, y / s, w / s, h / s);
    if (gTextOn && !on && gMarked) {
      // The program stopped taking text in the middle of a composition: drop it, and tell the program it is gone.
      gMarked = nil;
      [gView.inputContext discardMarkedText];
      push(TSN_EV_COMPOSE, 0, 0, 0, 0, 0, 0, "");
    }
    gTextOn = on;
    if (on) [gView.inputContext invalidateCharacterCoordinates];
  }
}

void tsn_win_move_by(double dx, double dy) {
  if (!gWindow) return;
  NSRect f = gWindow.frame;
  // dy counts down the screen, like the content's own coordinates
  [gWindow setFrameOrigin:NSMakePoint(f.origin.x + dx, f.origin.y - dy)];
}

void tsn_win_close(void) {
  atomic_store(&gOpen, false);
  if (gWindow) { [gWindow orderOut:nil]; gWindow = nil; gView = nil; }
}

// ---- text -------------------------------------------------------------------------------------------------------

enum { MAX_FONTS = 16, PAD = 2 };
typedef struct { CTFontRef font; int ascent, descent; double cell; } Font;
static Font gFonts[MAX_FONTS];

static CTLineRef line_for(Font *f, uint32_t cp) {
  uint32_t c = cp;
  NSString *s = [[NSString alloc] initWithBytes:&c length:4 encoding:NSUTF32LittleEndianStringEncoding] ?: @"�";
  NSDictionary *attrs = @{
    (__bridge id)kCTFontAttributeName : (__bridge id)f->font,
    (__bridge id)kCTForegroundColorAttributeName : (__bridge id)NSColor.whiteColor.CGColor,
  };
  NSAttributedString *as = [[NSAttributedString alloc] initWithString:s attributes:attrs];
  return CTLineCreateWithAttributedString((__bridge CFAttributedStringRef)as);
}

bool tsn_text_font(int i, int kind, double px) {
  @autoreleasepool {
    if (i < 0 || i >= MAX_FONTS || px < 4) return false;
    NSFont *nf;
    switch (kind) {
      case 0: nf = [NSFont monospacedSystemFontOfSize:px weight:NSFontWeightRegular]; break;
      case 1: nf = [NSFont systemFontOfSize:px weight:NSFontWeightRegular]; break;
      case 2: nf = [NSFont systemFontOfSize:px weight:NSFontWeightSemibold]; break;
      case 4: {
        // The system font slanted; upright when it has no such face.
        NSFont *base = [NSFont systemFontOfSize:px weight:NSFontWeightRegular];
        NSFontDescriptor *slanted = [base.fontDescriptor fontDescriptorWithSymbolicTraits:NSFontDescriptorTraitItalic];
        nf = [NSFont fontWithDescriptor:slanted size:px] ?: base;
        break;
      }
      default: nf = [NSFont monospacedSystemFontOfSize:px weight:NSFontWeightSemibold]; break;
    }
    if (gFonts[i].font) CFRelease(gFonts[i].font);
    gFonts[i].font = (CTFontRef)CFBridgingRetain(nf);
    gFonts[i].ascent = (int)ceil(CTFontGetAscent(gFonts[i].font));
    gFonts[i].descent = (int)ceil(CTFontGetDescent(gFonts[i].font));
    CTLineRef line = line_for(&gFonts[i], 'M');
    gFonts[i].cell = CTLineGetTypographicBounds(line, NULL, NULL, NULL);
    CFRelease(line);
    return true;
  }
}

double tsn_text_metric(int i, int which) {
  if (i < 0 || i >= MAX_FONTS || !gFonts[i].font) return 0;
  switch (which) {
    case 0: return gFonts[i].ascent;
    case 1: return gFonts[i].descent;
    case 2: return gFonts[i].cell;
    default: return PAD;
  }
}

uint8_t *tsn_text_glyph(int i, uint32_t cp, double *advance, int *width, int *height) {
  @autoreleasepool {
    if (i < 0 || i >= MAX_FONTS || !gFonts[i].font) return NULL;
    Font *f = &gFonts[i];
    CTLineRef line = line_for(f, cp);
    *advance = CTLineGetTypographicBounds(line, NULL, NULL, NULL);
    int w = (int)ceil(*advance) + PAD * 2, h = f->ascent + f->descent + PAD * 2;
    if (w < 1) w = 1;
    uint8_t *rgba = calloc((size_t)w * h, 4);
    CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(rgba, w, h, 8, (size_t)w * 4, cs, kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(cs);
    if (ctx) {
      CGContextSetShouldSmoothFonts(ctx, false);
      CGContextSetShouldAntialias(ctx, true);
      CGContextSetAllowsFontSubpixelPositioning(ctx, false);
      CGContextSetShouldSubpixelPositionFonts(ctx, false);
      CGContextSetTextPosition(ctx, PAD, PAD + f->descent);
      CTLineDraw(line, ctx);
      CGContextRelease(ctx);
    }
    CFRelease(line);
    *width = w; *height = h;
    return rgba;
  }
}

// ---- images -----------------------------------------------------------------------------------------------------

uint8_t *tsn_win_image(const char *path, int maxSide, int *width, int *height) {
  @autoreleasepool {
    *width = *height = 0;
    if (!path || maxSide < 1) return NULL;
    NSURL *url = [NSURL fileURLWithPath:@(path)];
    CGImageSourceRef src = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
    if (!src) return NULL;
    // The thumbnail path decodes straight to the wanted size and applies the orientation stored in the file.
    NSDictionary *opts = @{
      (id)kCGImageSourceCreateThumbnailFromImageAlways : @YES,
      (id)kCGImageSourceCreateThumbnailWithTransform : @YES,
      (id)kCGImageSourceThumbnailMaxPixelSize : @(maxSide),
    };
    CGImageRef img = CGImageSourceCreateThumbnailAtIndex(src, 0, (__bridge CFDictionaryRef)opts);
    CFRelease(src);
    if (!img) return NULL;
    size_t w = CGImageGetWidth(img), h = CGImageGetHeight(img);
    if (w < 1 || h < 1) { CGImageRelease(img); return NULL; }
    uint8_t *rgba = calloc(w * h, 4);
    CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = rgba ? CGBitmapContextCreate(rgba, w, h, 8, w * 4, cs, kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big) : NULL;
    CGColorSpaceRelease(cs);
    if (!ctx) { free(rgba); CGImageRelease(img); return NULL; }
    CGContextDrawImage(ctx, CGRectMake(0, 0, w, h), img);
    CGContextRelease(ctx);
    CGImageRelease(img);
    *width = (int)w;
    *height = (int)h;
    return rgba;
  }
}
