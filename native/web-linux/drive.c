/* What the server does in a tab for an agent, for the tabs of tabs.c. It is worked out in the app
 * (client/src/browser/driver.rs): this carries words to a script in a world of its own and back, gives
 * the page a press and a key as the person's, and takes its picture.
 *
 * A page that such a tab opens is one too.
 *
 * In:  reply <n> <question> <text>, run <n> <number> <body of a function>,
 *      point <n> <move|down|up> <x> <y> <button> <held> <clicks> <modifiers>,
 *      key <n> <down> <sign, or GDK's name> <number> <modifiers>, picture <n> <number>, kill <n>
 * Out: said <n> <question> <text>, ran <n> <number> <went well> <text>,
 *      pictured <n> <number> <PNG in base64, or nothing> */

#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <string.h>

#include "web.h"

#define WORLD "talia-driver"
#define PORT "taliaDriver"
#define DRIVE "talia-drive"
/* Questions of a tab that are open. Each of its frames has one, and what it says has one until the
 * app has it. */
#define MOST_QUESTIONS 4096
#define LONGEST_WORDS (64 * 1024 * 1024)
/* Frames whose tab is remembered, and signs of a name. */
#define MOST_FRAMES 8192
#define LONGEST_NAME 64
/* Two presses are one double click only where the agent says so. */
#define APART 1000

/* A page's new tab has the scripts and the ways to here of the page's own (since WebKitGTK 2.46 whatever
 * it is made with), and nothing says of which tab words are. So each frame has a name that nobody
 * guesses, and one that is not known yet is asked to load an address with it: of a load the tab is known. */
typedef struct {
  WebKitUserContentManager *content;
  /* The tabs by number, and the number of the tab of a frame by its name. */
  GHashTable *tabs, *frames;
  /* Frames that are being asked, and their words. */
  GHashTable *asked;
  GQueue held;
  gboolean was_shared;
} Ways;

typedef struct {
  char *frame, *text;
  WebKitScriptMessageReply *reply;
} Held;

struct Drive {
  guint number;
  WebKitWebView *view;
  Ways *ways;
  GHashTable *questions;
  guint asked;
  /* The last one who pressed or typed was the agent, and that is being done now. */
  gboolean is_agents, acts;
  Opens opens;
  /* When the last press was, if with Shift, in whichever frame; else 0. */
  gint64 shifted;
};

typedef struct {
  guint tab;
  char *number;
} Asked;

static void drop_held(gpointer data) {
  Held *held = data;
  g_free(held->frame);
  g_free(held->text);
  webkit_script_message_reply_unref(held->reply);
  g_free(held);
}

static gboolean hears(Drive *drive, const char *text, WebKitScriptMessageReply *reply) {
  if (g_hash_table_size(drive->questions) >= MOST_QUESTIONS) return FALSE;
  char *question = g_strdup_printf("%u", ++drive->asked);
  g_hash_table_insert(drive->questions, GUINT_TO_POINTER(drive->asked),
                      webkit_script_message_reply_ref(reply));
  tell("said", drive->number, question, text, NULL);
  g_free(question);
  return TRUE;
}

static void answer(WebKitScriptMessageReply *to, const char *text) {
  /* One for all: WebKitGTK 2.50 ends the program after a few that come and go. */
  static JSCContext *context;
  if (!context) context = jsc_context_new();
  JSCValue *value = jsc_value_new_string(context, text);
  webkit_script_message_reply_return_value(to, value);
  g_object_unref(value);
}

static void knows(Ways *ways, const char *frame, guint number) {
  if (g_hash_table_size(ways->frames) >= MOST_FRAMES) g_hash_table_remove_all(ways->frames);
  g_hash_table_insert(ways->frames, g_strdup(frame), GUINT_TO_POINTER(number));
}

/* {"of":"<name>", … as page.js says it. */
static char *frame_of(const char *text) {
  const char *start = "{\"of\":\"";
  if (!g_str_has_prefix(text, start)) return NULL;
  text += strlen(start);
  const char *end = strchr(text, '"');
  return end && end - text <= LONGEST_NAME ? g_strndup(text, end - text) : NULL;
}

/* {"of":"<name>","opens":"tab"} before the page's script opens one, and "none" after that; "window" where
 * Shift makes one of whatever is opened. */
static gboolean is_opening(const char *text, const char *frame, Opens *what) {
  char *start = g_strconcat("{\"of\":\"", frame, "\",\"opens\":\"", NULL);
  gboolean is = g_str_has_prefix(text, start);
  const char *word = is ? text + strlen(start) : "";
  *what = !strcmp(word, "tab\"}") ? OPENS_TAB : !strcmp(word, "window\"}") ? OPENS_WINDOW : OPENS_UNSAID;
  g_free(start);
  return is;
}

static gboolean said(WebKitUserContentManager *of, JSCValue *words, WebKitScriptMessageReply *reply,
                     gpointer data) {
  Ways *ways = data;
  if (!jsc_value_is_string(words)) return FALSE;
  char *text = jsc_value_to_string(words);
  char *frame = strlen(text) <= LONGEST_WORDS ? frame_of(text) : NULL;
  gboolean is_kept = FALSE;
  if (frame && !ways->was_shared && !g_hash_table_contains(ways->frames, frame)) {
    GHashTableIter each;
    gpointer number;
    g_hash_table_iter_init(&each, ways->tabs);
    if (g_hash_table_iter_next(&each, &number, NULL)) knows(ways, frame, GPOINTER_TO_UINT(number));
  }
  gpointer number;
  gboolean is_known = frame && g_hash_table_lookup_extended(ways->frames, frame, NULL, &number);
  Drive *drive = is_known ? g_hash_table_lookup(ways->tabs, number) : NULL;
  Opens what;
  if (frame && is_opening(text, frame, &what)) {
    /* Of a frame that is not known yet it counts for nothing: then the new page is the person's. */
    if (drive) drive->opens = what;
    answer(reply, "[]");
    is_kept = TRUE;
  } else if (is_known) {
    is_kept = drive && hears(drive, text, reply);
  } else if (frame && g_str_has_suffix(text, "\"waits\":true}") &&
             !g_hash_table_contains(ways->asked, frame)) {
    if (g_hash_table_size(ways->asked) >= MOST_FRAMES) g_hash_table_remove_all(ways->asked);
    g_hash_table_add(ways->asked, g_strdup(frame));
    /* It waits anew after that. */
    answer(reply, "[{\"do\":\"name\"}]");
    is_kept = TRUE;
  } else if (frame) {
    if (g_queue_get_length(&ways->held) >= MOST_QUESTIONS) drop_held(g_queue_pop_head(&ways->held));
    Held *held = g_new(Held, 1);
    *held = (Held){g_strdup(frame), g_strdup(text), webkit_script_message_reply_ref(reply)};
    g_queue_push_tail(&ways->held, held);
    is_kept = TRUE;
  }
  g_free(frame);
  g_free(text);
  return is_kept;
}

void drive_named(Drive *drive, const char *frame) {
  if (!drive || !frame || strlen(frame) > LONGEST_NAME) return;
  Ways *ways = drive->ways;
  /* Any page can load such an address. */
  if (!g_hash_table_remove(ways->asked, frame)) return;
  knows(ways, frame, drive->number);
  for (GList *at = ways->held.head, *next; at; at = next) {
    next = at->next;
    Held *held = at->data;
    if (strcmp(held->frame, frame)) continue;
    hears(drive, held->text, held->reply);
    g_queue_delete_link(&ways->held, at);
    drop_held(held);
  }
}

static gboolean shifts(GtkWidget *view, GdkEvent *event, gpointer data) {
  GdkModifierType state = 0;
  if (gdk_event_get_state(event, &state) && state & GDK_SHIFT_MASK)
    ((Drive *)data)->shifted = g_get_monotonic_time();
  return FALSE;
}

static gboolean acted(GtkWidget *view, GdkEvent *event, gpointer data) {
  Drive *drive = data;
  drive->is_agents = drive->acts;
  drive->shifted = 0;
  return shifts(view, event, data);
}

/* A menu that an agent's press opens would lie over the page until the person closes it. */
gboolean drive_is_agents(const Drive *drive) { return drive && drive->is_agents; }

Opens drive_opens(Drive *drive) {
  Opens what = drive->opens;
  if (what == OPENS_TAB) drive->opens = OPENS_UNSAID;
  return drive->shifted ? OPENS_WINDOW : what;
}

void drive_leaves(Drive *drive) { drive->opens = OPENS_UNSAID; }

/* The list of a <select>, which would stay open as a menu does. An agent chooses without it. */
static gboolean lists(WebKitWebView *view, WebKitOptionMenu *menu, GdkEvent *event, GdkRectangle *at,
                      gpointer data) {
  if (!drive_is_agents(data)) return FALSE;
  webkit_option_menu_close(menu);
  return TRUE;
}

static gboolean ends_drag(gpointer view) {
  g_signal_emit_by_name(view, "drag-end", NULL);
  return G_SOURCE_REMOVE;
}

/* The engine calls this one instead of GTK's. Nothing of a page is carried away by an agent, whatever its
 * script makes of the press: page.js drops it within the page. And what begins without the person's pointer
 * over the window has no surface to begin from, which ends the whole program (gdkdnd-wayland.c). */
GdkDragContext *gtk_drag_begin_with_coordinates(GtkWidget *view, GtkTargetList *kinds, GdkDragAction actions,
                                                gint button, GdkEvent *event, gint x, gint y) {
  GdkSeat *seat = gdk_display_get_default_seat(gtk_widget_get_display(view));
  GdkDevice *pointer = seat ? gdk_seat_get_pointer(seat) : NULL;
  if (drive_is_agents(g_object_get_data(G_OBJECT(view), DRIVE)) || !pointer ||
      !gdk_device_get_window_at_position(pointer, NULL, NULL)) {
    g_idle_add_full(G_PRIORITY_HIGH, ends_drag, g_object_ref(view), g_object_unref);
    return NULL;
  }
  GdkDragContext *(*begin)(GtkWidget *, GtkTargetList *, GdkDragAction, gint, GdkEvent *, gint, gint);
  *(void **)&begin = dlsym(RTLD_NEXT, "gtk_drag_begin_with_coordinates");
  return begin(view, kinds, actions, button, event, x, y);
}

static void act(Drive *drive, GdkEvent *event) {
  drive->acts = TRUE;
  gtk_widget_event(GTK_WIDGET(drive->view), event);
  drive->acts = FALSE;
  gdk_event_free(event);
}

static Ways *ways_new(WebKitUserContentManager *content, const char *page, const char *console) {
  Ways *ways = g_new0(Ways, 1);
  ways->content = g_object_ref(content);
  ways->tabs = g_hash_table_new(g_direct_hash, g_direct_equal);
  ways->frames = g_hash_table_new_full(g_str_hash, g_str_equal, g_free, NULL);
  ways->asked = g_hash_table_new_full(g_str_hash, g_str_equal, g_free, NULL);
  g_queue_init(&ways->held);
  webkit_user_content_manager_register_script_message_handler_with_reply(content, PORT, WORLD);
  g_signal_connect(content, "script-message-with-reply-received::" PORT, G_CALLBACK(said), ways);
  WebKitUserScript *script = webkit_user_script_new_for_world(
      page, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES, WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, WORLD,
      NULL, NULL);
  webkit_user_content_manager_add_script(content, script);
  webkit_user_script_unref(script);
  script = webkit_user_script_new(console, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
                                  WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
  webkit_user_content_manager_add_script(content, script);
  webkit_user_script_unref(script);
  return ways;
}

static void ways_free(Ways *ways) {
  g_signal_handlers_disconnect_by_data(ways->content, ways);
  webkit_user_content_manager_unregister_script_message_handler_in_world(ways->content, PORT, WORLD);
  webkit_user_content_manager_remove_all_scripts(ways->content);
  g_queue_clear_full(&ways->held, drop_held);
  g_hash_table_destroy(ways->tabs);
  g_hash_table_destroy(ways->frames);
  g_hash_table_destroy(ways->asked);
  g_object_unref(ways->content);
  g_free(ways);
}

WebKitUserContentManager *drive_content(const Drive *drive) { return drive->ways->content; }

Drive *drive_new(guint number, WebKitWebView *view, WebKitUserContentManager *content,
                 const char *page, const char *console, const Drive *opener) {
  Drive *drive = g_new0(Drive, 1);
  drive->number = number;
  drive->view = view;
  drive->ways = opener ? opener->ways : ways_new(content, page, console);
  drive->ways->was_shared |= opener != NULL;
  g_hash_table_insert(drive->ways->tabs, GUINT_TO_POINTER(number), drive);
  drive->questions = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL,
                                           (GDestroyNotify)webkit_script_message_reply_unref);
  g_signal_connect(view, "button-press-event", G_CALLBACK(acted), drive);
  g_signal_connect(view, "button-release-event", G_CALLBACK(shifts), drive);
  g_signal_connect(view, "key-press-event", G_CALLBACK(acted), drive);
  g_signal_connect(view, "show-option-menu", G_CALLBACK(lists), drive);
  g_object_set_data(G_OBJECT(view), DRIVE, drive);
  return drive;
}

void drive_free(Drive *drive) {
  if (!drive) return;
  g_signal_handlers_disconnect_by_data(drive->view, drive);
  g_object_set_data(G_OBJECT(drive->view), DRIVE, NULL);
  g_hash_table_destroy(drive->questions);
  g_hash_table_remove(drive->ways->tabs, GUINT_TO_POINTER(drive->number));
  if (!g_hash_table_size(drive->ways->tabs)) ways_free(drive->ways);
  g_free(drive);
}

static void reply(Drive *drive, const char *question, const char *text) {
  gpointer key = GUINT_TO_POINTER(strtoul(question, NULL, 10));
  WebKitScriptMessageReply *to = g_hash_table_lookup(drive->questions, key);
  if (!to) return;
  answer(to, text);
  g_hash_table_remove(drive->questions, key);
}

static Asked *asks(Drive *drive, const char *number) {
  Asked *asked = g_new(Asked, 1);
  *asked = (Asked){drive->number, g_strdup(number)};
  return asked;
}

static void answered(Asked *asked) {
  g_free(asked->number);
  g_free(asked);
}

static void ran(GObject *of, GAsyncResult *result, gpointer data) {
  Asked *asked = data;
  GError *error = NULL;
  JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(of), result,
                                                                          &error);
  char *text = value && jsc_value_is_string(value) ? jsc_value_to_string(value) : NULL;
  tell("ran", asked->tab, asked->number, text ? "1" : "0",
       text ? text : error ? error->message : "The page did not answer", NULL);
  g_free(text);
  g_clear_object(&value);
  g_clear_error(&error);
  answered(asked);
}

static cairo_status_t writes(void *to, const unsigned char *bytes, unsigned int count) {
  g_byte_array_append(to, bytes, count);
  return CAIRO_STATUS_SUCCESS;
}

static void pictured(GObject *of, GAsyncResult *result, gpointer data) {
  Asked *asked = data;
  cairo_surface_t *picture =
      webkit_web_view_get_snapshot_finish(WEBKIT_WEB_VIEW(of), result, NULL);
  GByteArray *png = g_byte_array_new();
  if (picture) {
    cairo_surface_write_to_png_stream(picture, writes, png);
    cairo_surface_destroy(picture);
  }
  char *text = g_base64_encode(png->data, png->len);
  tell("pictured", asked->tab, asked->number, text, NULL);
  g_free(text);
  g_byte_array_unref(png);
  answered(asked);
}

/* A page knows a press by the time of the event. */
static guint32 now(gboolean is_apart) {
  static gint64 last;
  gint64 time = g_get_monotonic_time() / 1000;
  last = MAX(last + (is_apart ? APART : 1), time);
  return last;
}

static GdkModifierType held(guint modifiers) {
  return (modifiers & 1 ? GDK_MOD1_MASK : 0) | (modifiers & 2 ? GDK_CONTROL_MASK : 0) |
         (modifiers & 4 ? GDK_META_MASK | GDK_SUPER_MASK : 0) | (modifiers & 8 ? GDK_SHIFT_MASK : 0);
}

/* An agent's page is as one that is looked at, wherever the person is. */
static GdkWindow *with_focus(Drive *drive) {
  GtkWidget *view = GTK_WIDGET(drive->view);
  GdkWindow *window = gtk_widget_get_window(view);
  GtkWidget *top = gtk_widget_get_toplevel(view);
  if (!window || gtk_window_has_toplevel_focus(GTK_WINDOW(top))) return window;
  gtk_widget_grab_focus(view);
  GdkEvent *event = gdk_event_new(GDK_FOCUS_CHANGE);
  event->focus_change.window = g_object_ref(window);
  event->focus_change.in = TRUE;
  gtk_widget_event(view, event);
  gdk_event_free(event);
  return window;
}

static GdkSeat *seat(void) { return gdk_display_get_default_seat(gdk_display_get_default()); }

static void point(Drive *drive, char **with) {
  GdkWindow *window = with_focus(drive);
  GdkDevice *device = gdk_seat_get_pointer(seat());
  if (!window || !device) return;
  double by = webkit_web_view_get_zoom_level(drive->view);
  double x = g_ascii_strtod(with[1], NULL) * by, y = g_ascii_strtod(with[2], NULL) * by;
  int left, top;
  gdk_window_get_origin(window, &left, &top);
  guint buttons = strtoul(with[4], NULL, 10);
  GdkModifierType state = held(strtoul(with[6], NULL, 10));
  static const guint of_web[] = {1, 2, 3};
  guint button = of_web[MIN(strtoul(with[3], NULL, 10), 2)];
  if (!strcmp(with[0], "move")) {
    GdkEvent *event = gdk_event_new(GDK_MOTION_NOTIFY);
    state |= (buttons & 1 ? GDK_BUTTON1_MASK : 0) | (buttons & 4 ? GDK_BUTTON2_MASK : 0) |
             (buttons & 2 ? GDK_BUTTON3_MASK : 0);
    event->motion.window = g_object_ref(window);
    event->motion.time = now(FALSE);
    event->motion.x = x;
    event->motion.y = y;
    event->motion.x_root = left + x;
    event->motion.y_root = top + y;
    event->motion.state = state;
    gdk_event_set_device(event, device);
    gtk_widget_event(GTK_WIDGET(drive->view), event);
    gdk_event_free(event);
    return;
  }
  gboolean is_down = !strcmp(with[0], "down");
  GdkEvent *event = gdk_event_new(is_down ? GDK_BUTTON_PRESS : GDK_BUTTON_RELEASE);
  event->button.window = g_object_ref(window);
  event->button.time = now(is_down && strtoul(with[5], NULL, 10) < 2);
  event->button.x = x;
  event->button.y = y;
  event->button.x_root = left + x;
  event->button.y_root = top + y;
  event->button.button = button;
  event->button.state = is_down ? state : state | (GDK_BUTTON1_MASK << (button - 1));
  gdk_event_set_device(event, device);
  act(drive, event);
}

static void key(Drive *drive, char **with) {
  GdkWindow *window = with_focus(drive);
  GdkDevice *device = gdk_seat_get_keyboard(seat());
  if (!window || !device) return;
  gboolean is_down = !strcmp(with[0], "1");
  GdkEvent *event = gdk_event_new(is_down ? GDK_KEY_PRESS : GDK_KEY_RELEASE);
  event->key.window = g_object_ref(window);
  event->key.time = now(FALSE);
  event->key.state = held(strtoul(with[3], NULL, 10));
  event->key.keyval = g_utf8_strlen(with[1], -1) == 1 ? gdk_unicode_to_keyval(g_utf8_get_char(with[1]))
                                                      : gdk_keyval_from_name(with[1]);
  event->key.hardware_keycode = strtoul(with[2], NULL, 10);
  event->key.is_modifier = strstr(with[1], "Shift_") || strstr(with[1], "Control_") ||
                           strstr(with[1], "Alt_") || strstr(with[1], "Super_");
  gdk_event_set_device(event, device);
  act(drive, event);
}

gboolean drive_told(Drive *drive, const char *what, guint count, char **with) {
#define IS(name, fields) (!strcmp(what, name) && count >= (fields))
  if (IS("reply", 2)) {
    reply(drive, with[0], with[1]);
  } else if (IS("run", 2)) {
    /* A script may do what a press may. */
    drive->is_agents = TRUE;
    /* And is of no press, unless there was one right now that the page still has to do with. */
    if (g_get_monotonic_time() - drive->shifted > G_USEC_PER_SEC) drive->shifted = 0;
    webkit_web_view_call_async_javascript_function(drive->view, with[1], -1, NULL, NULL, NULL, NULL,
                                                   ran, asks(drive, with[0]));
  } else if (IS("point", 7)) {
    point(drive, with);
  } else if (IS("key", 4)) {
    key(drive, with);
  } else if (IS("picture", 1)) {
    webkit_web_view_get_snapshot(drive->view, WEBKIT_SNAPSHOT_REGION_VISIBLE,
                                 WEBKIT_SNAPSHOT_OPTIONS_NONE, NULL, pictured, asks(drive, with[0]));
  } else if (!strcmp(what, "kill")) {
    webkit_web_view_terminate_web_process(drive->view);
  } else {
    return FALSE;
  }
#undef IS
  return TRUE;
}
