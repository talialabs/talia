/* What the server does in a tab for an agent, for the tabs of tabs.c. It is worked out in the app
 * (client/src/browser/driver.rs): this carries words to a script in a world of its own and back, gives
 * the page a press and a key as the person's, and takes its picture.
 *
 * In:  reply <n> <question> <text>, run <n> <number> <body of a function>,
 *      point <n> <move|down|up> <x> <y> <button> <held> <clicks> <modifiers>,
 *      key <n> <down> <sign, or GDK's name> <number> <modifiers>, picture <n> <number>, kill <n>
 * Out: said <n> <question> <text>, ran <n> <number> <went well> <text>,
 *      pictured <n> <number> <PNG in base64, or nothing> */

#include <stdlib.h>
#include <string.h>

#include "web.h"

#define WORLD "talia-driver"
#define PORT "taliaDriver"
/* Questions of a tab that are open. Each of its frames has one, and what it says has one until the
 * app has it. */
#define MOST_QUESTIONS 4096
#define LONGEST_WORDS (64 * 1024 * 1024)
/* Two presses are one double click only where the agent says so. */
#define APART 1000

struct Drive {
  guint number;
  WebKitWebView *view;
  WebKitUserContentManager *content;
  GHashTable *questions;
  guint asked;
  /* The last one who pressed or typed was the agent, and that is being done now. */
  gboolean is_agents, acts;
};

typedef struct {
  guint tab;
  char *number;
} Asked;

static gboolean said(WebKitUserContentManager *of, JSCValue *words, WebKitScriptMessageReply *reply,
                     gpointer data) {
  Drive *drive = data;
  if (!jsc_value_is_string(words) || g_hash_table_size(drive->questions) >= MOST_QUESTIONS)
    return FALSE;
  char *text = jsc_value_to_string(words);
  if (strlen(text) <= LONGEST_WORDS) {
    char *question = g_strdup_printf("%u", ++drive->asked);
    g_hash_table_insert(drive->questions, GUINT_TO_POINTER(drive->asked),
                        webkit_script_message_reply_ref(reply));
    tell("said", drive->number, question, text, NULL);
    g_free(question);
  }
  g_free(text);
  return TRUE;
}

static gboolean acted(GtkWidget *view, GdkEvent *event, gpointer data) {
  Drive *drive = data;
  drive->is_agents = drive->acts;
  return FALSE;
}

/* A menu that an agent's press opens would lie over the page until the person closes it. */
gboolean drive_hides_menu(const Drive *drive) { return drive && drive->is_agents; }

/* The list of a <select>, which would stay open as a menu does. An agent chooses without it. */
static gboolean lists(WebKitWebView *view, WebKitOptionMenu *menu, GdkEvent *event, GdkRectangle *at,
                      gpointer data) {
  if (!drive_hides_menu(data)) return FALSE;
  webkit_option_menu_close(menu);
  return TRUE;
}

static void act(Drive *drive, GdkEvent *event) {
  drive->acts = TRUE;
  gtk_widget_event(GTK_WIDGET(drive->view), event);
  drive->acts = FALSE;
  gdk_event_free(event);
}

Drive *drive_new(guint number, WebKitWebView *view, WebKitUserContentManager *content,
                 const char *page, const char *console) {
  Drive *drive = g_new0(Drive, 1);
  drive->number = number;
  drive->view = view;
  drive->content = g_object_ref(content);
  drive->questions = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL,
                                           (GDestroyNotify)webkit_script_message_reply_unref);
  g_signal_connect(view, "button-press-event", G_CALLBACK(acted), drive);
  g_signal_connect(view, "key-press-event", G_CALLBACK(acted), drive);
  g_signal_connect(view, "show-option-menu", G_CALLBACK(lists), drive);
  webkit_user_content_manager_register_script_message_handler_with_reply(content, PORT, WORLD);
  g_signal_connect(content, "script-message-with-reply-received::" PORT, G_CALLBACK(said), drive);
  WebKitUserScript *script = webkit_user_script_new_for_world(
      page, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES, WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, WORLD,
      NULL, NULL);
  webkit_user_content_manager_add_script(content, script);
  webkit_user_script_unref(script);
  script = webkit_user_script_new(console, WEBKIT_USER_CONTENT_INJECT_ALL_FRAMES,
                                  WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
  webkit_user_content_manager_add_script(content, script);
  webkit_user_script_unref(script);
  return drive;
}

void drive_free(Drive *drive) {
  if (!drive) return;
  g_signal_handlers_disconnect_by_data(drive->content, drive);
  g_signal_handlers_disconnect_by_data(drive->view, drive);
  webkit_user_content_manager_unregister_script_message_handler_in_world(drive->content, PORT, WORLD);
  webkit_user_content_manager_remove_all_scripts(drive->content);
  g_hash_table_destroy(drive->questions);
  g_object_unref(drive->content);
  g_free(drive);
}

static void reply(Drive *drive, const char *question, const char *text) {
  gpointer key = GUINT_TO_POINTER(strtoul(question, NULL, 10));
  WebKitScriptMessageReply *to = g_hash_table_lookup(drive->questions, key);
  if (!to) return;
  JSCContext *context = jsc_context_new();
  JSCValue *value = jsc_value_new_string(context, text);
  webkit_script_message_reply_return_value(to, value);
  g_object_unref(value);
  g_object_unref(context);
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
