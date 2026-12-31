// The native half of tsn:window and tsn:text (rt/tsn2_win.h): one AppKit window whose content is a Metal layer, its
// input as a queue of flat records, and glyphs from the system's fonts. Everything is called on the main thread.
#ifndef TSN_WIN_H
#define TSN_WIN_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

enum { TSN_EV_NONE = 0, TSN_EV_POINTER = 1, TSN_EV_WHEEL = 2, TSN_EV_KEY = 3, TSN_EV_MENU = 4, TSN_EV_RESIZE = 5, TSN_EV_OPEN = 6, TSN_EV_CLOSE = 7, TSN_EV_DROP = 8, TSN_EV_APPEARANCE = 9, TSN_EV_TEXT = 10, TSN_EV_COMPOSE = 11 };

/** Open the window. Returns its CAMetalLayer (NULL on failure). */
void *tsn_win_open(double width, double height, const char *title);
/** A descriptor that becomes readable when events may be waiting (a steady tick while the window is open). */
int tsn_win_fd(void);
/** Let AppKit handle what is waiting; input lands in the queue. Returns the number of queued events. */
int tsn_win_pump(void);
/** Take the oldest event: its kind, six numbers and (key name, opened path) a NUL-terminated string valid until the next call. */
int tsn_win_event(double v[6], const char **text);
/** Size of the content in pixels and the pixels per point. */
void tsn_win_size(double v[3]);
void tsn_win_set_title(const char *title);
void tsn_win_set_cursor(int kind);
void tsn_win_copy(const char *text);
/** A modal open panel; a malloc'd path or NULL. */
char *tsn_win_pick(bool folders, bool files);
/** Menus: lines of "title" (a menu) and "\ttitle\tkey\tid" (an item; an empty title is a separator; a fifth field "1" gives the item a check mark). */
void tsn_win_menus(const char *spec);
/** Move the window by a number of points (dy grows downwards). */
void tsn_win_move_by(double dx, double dy);
/** Whether the window is drawn dark (the system's setting, or what tsn_win_set_appearance chose). */
bool tsn_win_dark(void);
/** 0 follows the system, 1 light, 2 dark. A change is reported as a TSN_EV_APPEARANCE event (v[0]: 1 when dark). */
void tsn_win_set_appearance(int mode);
/** Whether the program takes text now, and the caret's box in pixels of the content. While it does, keys pass through
    the system's input methods: text comes as TSN_EV_TEXT, text still being composed as TSN_EV_COMPOSE (v[0]: the caret
    inside it, in UTF-16 units; an empty string ends the composition), and keys they do not use as TSN_EV_KEY. */
void tsn_win_text_input(bool on, double x, double y, double w, double h);
void tsn_win_close(void);
/** Decode an image file (PNG, JPEG, GIF, WebP, HEIC, ...) to premultiplied RGBA8 rows, top first, scaled down so
    neither side exceeds maxSide; the caller frees. NULL when the file is not an image the system can read. */
uint8_t *tsn_win_image(const char *path, int maxSide, int *width, int *height);

bool tsn_text_font(int font, int kind, double px);
double tsn_text_metric(int font, int which);
/** One glyph as premultiplied white RGBA8 rows, top first; the caller frees. */
uint8_t *tsn_text_glyph(int font, uint32_t codepoint, double *advance, int *width, int *height);
#endif
