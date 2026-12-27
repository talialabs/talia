/* The web engine of a Linux system (WebKitGTK), for one page inside talia's window. The app starts
 * this program, is its whole display (crates/display) and tells it what to show. It is C and a
 * program of its own because the engine is a library of the system's, which talia has to run
 * without.
 *
 * Standard input is the socket of the display (WAYLAND_SOCKET=0). Standard output is a socket with
 * lines. "show <address>" and "reload <folder> <address>" come in: what is in the folder is loaded
 * anew, else the address. "link <address>", for the person's browser, and "cursor <name>" go out. The
 * argument is the script that runs before the page's own.
 *
 * With "app" after it the page is an MCP app: "run <script>" and "ground <colour>" come in too, "said <words>" is what its
 * script gives to the message handler "ipc", "left" says that another document is in the page, and
 * it opens nothing.
 *
 * What a page may do is what crates/app/src/web_engine.rs says.
 *
 * With "tabs" as its first argument it is a browser's tabs instead: see tabs.c. With "box" it only says whether a page
 * can be kept in a box here: see box.c. */

#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "web.h"

static WebKitWebView *view;
static int out;
static gboolean is_app;
/* As long as an MCP app's longest message, with what stands before it (LONGEST of mcp.rs). */
#define LONGEST (1024 * 1024 + 64)
/* Of what GTK shows over a page, a side and the signs in it. */
#define LONGEST_OVER 2048
#define LONGEST_WORDS 4096

void say(const char *what, const char *with) {
  /* A line is a message: an address has no line breaks, and nothing else is passed on. */
  if (strpbrk(with, "\r\n")) return;
  char *line = g_strdup_printf("%s %s\n", what, with);
  /* The app reads on a thread of its own: what does not fit yet will soon. */
  for (gsize at = 0, all = strlen(line); at < all;) {
    ssize_t went = write(out, line + at, all - at);
    if (went > 0)
      at += went;
    else if (errno == EAGAIN)
      poll(&(struct pollfd){.fd = out, .events = POLLOUT}, 1, -1);
    else if (errno != EINTR)
      break;
  }
  g_free(line);
}

gboolean is_web(const char *address) {
  return g_str_has_prefix(address, "http://") || g_str_has_prefix(address, "https://");
}

static void told(char *line) {
  if (g_str_has_prefix(line, "show ")) webkit_web_view_load_uri(view, line + 5);
  GdkRGBA ground;
  if (g_str_has_prefix(line, "ground ") && gdk_rgba_parse(&ground, line + 7))
    webkit_web_view_set_background_color(view, &ground);
  if (is_app && g_str_has_prefix(line, "run "))
    webkit_web_view_evaluate_javascript(view, line + 4, -1, NULL, NULL, NULL, NULL, NULL);
  char *address = g_str_has_prefix(line, "reload ") ? strchr(line + 7, ' ') : NULL;
  if (address) {
    *address++ = 0;
    const char *now = webkit_web_view_get_uri(view);
    if (now && g_str_has_prefix(now, line + 7))
      webkit_web_view_reload(view);
    else
      webkit_web_view_load_uri(view, address);
  }
}

static gboolean hears(GIOChannel *from, GIOCondition condition, gpointer to) {
  char *line = NULL;
  gsize end = 0;
  GIOStatus status;
  while ((status = g_io_channel_read_line(from, &line, NULL, &end, NULL)) == G_IO_STATUS_NORMAL) {
    line[end] = 0;
    ((void (*)(char *))to)(line);
    g_free(line);
  }
  if (status == G_IO_STATUS_AGAIN) return G_SOURCE_CONTINUE;
  /* The app is gone, or does not want the page any more. */
  gtk_main_quit();
  return G_SOURCE_REMOVE;
}

void listen(void (*told)(char *line)) {
  GIOChannel *app = g_io_channel_unix_new(out);
  g_io_channel_set_flags(app, G_IO_FLAG_NONBLOCK, NULL);
  g_io_channel_set_encoding(app, "UTF-8", NULL);
  /* Else every sign that ends a paragraph would end a line. */
  g_io_channel_set_line_term(app, "\n", 1);
  g_io_add_watch(app, G_IO_IN | G_IO_HUP | G_IO_ERR, hears, (gpointer)told);
}

/* A new window is a tab of the person's browser, and only a press opens one. The view itself goes
 * to pages, never to another program's addresses. */
static gboolean decide(WebKitWebView *of, WebKitPolicyDecision *decision,
                       WebKitPolicyDecisionType type, gpointer data) {
  if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
    WebKitResponsePolicyDecision *answer = WEBKIT_RESPONSE_POLICY_DECISION(decision);
    if (webkit_response_policy_decision_is_mime_type_supported(answer)) return FALSE;
    webkit_policy_decision_ignore(decision);
    return TRUE;
  }
  WebKitNavigationAction *action = webkit_navigation_policy_decision_get_navigation_action(
      WEBKIT_NAVIGATION_POLICY_DECISION(decision));
  const char *address = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
  if (type == WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION) {
    if (!is_app && address && is_web(address) && webkit_navigation_action_is_user_gesture(action))
      say("link", address);
    webkit_policy_decision_ignore(decision);
    return TRUE;
  }
  if (address && (is_web(address) || g_str_has_prefix(address, "about:") ||
                  g_str_has_prefix(address, "blob:") || g_str_has_prefix(address, "data:")))
    return FALSE;
  webkit_policy_decision_ignore(decision);
  return TRUE;
}

static void said(WebKitUserContentManager *of, WebKitJavascriptResult *result, gpointer data) {
  JSCValue *value = webkit_javascript_result_get_js_value(result);
  char *words = jsc_value_is_string(value) ? jsc_value_to_string(value) : g_strdup("");
  /* Of what the script never says only that it came: the app counts it. */
  if (strlen(words) > LONGEST || strpbrk(words, "\r\n")) words[0] = 0;
  say("said", words);
  g_free(words);
}

static void loaded(WebKitWebView *of, WebKitLoadEvent event, gpointer data) {
  static gboolean has_page;
  if (event != WEBKIT_LOAD_COMMITTED) return;
  if (has_page) say("left", "");
  has_page = TRUE;
}

static GtkWidget *no_window(WebKitWebView *of, WebKitNavigationAction *action, gpointer data) {
  return NULL;
}

gboolean refuse(WebKitWebView *of, WebKitPermissionRequest *request, gpointer data) {
  webkit_permission_request_deny(request);
  return TRUE;
}

/* What would open a window of its own: printing, and choosing a file or a colour. */
gboolean leave_out(WebKitWebView *of, gpointer request, gpointer data) {
  if (WEBKIT_IS_FILE_CHOOSER_REQUEST(request)) webkit_file_chooser_request_cancel(request);
  return TRUE;
}

static void no_download(WebKitWebContext *of, WebKitDownload *download, gpointer data) {
  webkit_download_cancel(download);
}

gboolean only_known(WebKitContextMenu *menu, gboolean is_tab) {
  GList *items = g_list_copy(webkit_context_menu_get_items(menu));
  for (GList *one = items; one; one = one->next) {
    switch (webkit_context_menu_item_get_stock_action(one->data)) {
      case WEBKIT_CONTEXT_MENU_ACTION_GO_BACK:
      case WEBKIT_CONTEXT_MENU_ACTION_GO_FORWARD:
      case WEBKIT_CONTEXT_MENU_ACTION_STOP:
      case WEBKIT_CONTEXT_MENU_ACTION_RELOAD:
      case WEBKIT_CONTEXT_MENU_ACTION_COPY:
      case WEBKIT_CONTEXT_MENU_ACTION_CUT:
      case WEBKIT_CONTEXT_MENU_ACTION_PASTE:
      case WEBKIT_CONTEXT_MENU_ACTION_DELETE:
      case WEBKIT_CONTEXT_MENU_ACTION_SELECT_ALL:
      case WEBKIT_CONTEXT_MENU_ACTION_COPY_LINK_TO_CLIPBOARD:
        break;
      case WEBKIT_CONTEXT_MENU_ACTION_DOWNLOAD_LINK_TO_DISK:
      case WEBKIT_CONTEXT_MENU_ACTION_DOWNLOAD_IMAGE_TO_DISK:
      case WEBKIT_CONTEXT_MENU_ACTION_COPY_IMAGE_URL_TO_CLIPBOARD:
        if (is_tab) break;
        /* fall through */
      default:
        webkit_context_menu_remove(menu, one->data);
    }
  }
  g_list_free(items);
  return webkit_context_menu_get_n_items(menu) == 0;
}

static gboolean menu(WebKitWebView *of, WebKitContextMenu *menu, GdkEvent *event,
                     WebKitHitTestResult *on, gpointer data) {
  return only_known(menu, FALSE);
}

/* GDK gives the same object for the same name, which it does not tell. */
const char *cursor_name(GdkWindow *window) {
  static const char *names[] = {
      "pointer",   "text",        "grab",      "grabbing",  "crosshair", "move",      "all-scroll",
      "wait",      "progress",    "help",      "copy",      "alias",     "no-drop",   "not-allowed",
      "col-resize", "row-resize", "ew-resize", "ns-resize", "e-resize",  "w-resize",  "n-resize",
      "s-resize",  "nesw-resize", "nwse-resize", "ne-resize", "nw-resize", "se-resize", "sw-resize",
      "zoom-in",   "zoom-out",    "cell",      "none",
  };
  GdkCursor *now = gdk_window_get_cursor(window);
  for (gsize at = 0; now && at < G_N_ELEMENTS(names); at++) {
    GdkCursor *one = gdk_cursor_new_from_name(gdk_window_get_display(window), names[at]);
    gboolean is_it = one == now;
    g_clear_object(&one);
    if (is_it) return names[at];
  }
  return "default";
}

static void cursor_changed(GObject *window, GParamSpec *of, gpointer data) {
  static const char *last = "default";
  const char *name = cursor_name(GDK_WINDOW(window));
  if (strcmp(last, name)) say("cursor", name);
  last = name;
}

static void realized(GtkWidget *widget, gpointer data) {
  g_signal_connect(gtk_widget_get_window(widget), "notify::cursor", G_CALLBACK(cursor_changed), NULL);
}

static void crashed(WebKitWebView *of, WebKitWebProcessTerminationReason why, gpointer data) {
  g_printerr("talia: the page ended (%d)\n", why);
  exit(3);
}

/* The engine keeps a page in a box where the system can make one. Where it cannot, it would end. For a file of the
 * project and an MCP app, which run without one then; a browser's tab does not. */
static gboolean has_box(void) {
  char *proxy = g_find_program_in_path("xdg-dbus-proxy");
  char *test[] = {"bwrap", "--unshare-all", "--ro-bind", "/", "/", "true", NULL};
  int status = 1;
  gboolean ran = proxy && g_spawn_sync(NULL, test, NULL,
                                       G_SPAWN_SEARCH_PATH | G_SPAWN_STDOUT_TO_DEV_NULL |
                                           G_SPAWN_STDERR_TO_DEV_NULL,
                                       NULL, NULL, NULL, NULL, &status, NULL);
  g_free(proxy);
  return ran && status == 0;
}

/* What GTK shows over a page (the picture of what is dragged, a tooltip, a list of choices, what a form says is
 * wrong) is as large as the page likes, and GTK ends this program, with all its tabs, when it gets no memory
 * for one. Each says here how large it is to be, by what is in it and by what was asked for. What is beyond is
 * cut off. */
static GtkWidgetClass windows, bubbles;
static GtkWidgetClass *theirs(GtkWidget *over) { return GTK_IS_POPOVER(over) ? &bubbles : &windows; }
static void cuts(GtkWidget *over, int *least, int *wished) {
  if (GTK_IS_WINDOW(over) && gtk_window_get_window_type(GTK_WINDOW(over)) != GTK_WINDOW_POPUP) return;
  *least = MIN(*least, LONGEST_OVER);
  *wished = MIN(*wished, LONGEST_OVER);
}
static void width(GtkWidget *over, int *least, int *wished) {
  theirs(over)->get_preferred_width(over, least, wished);
  cuts(over, least, wished);
}
static void height(GtkWidget *over, int *least, int *wished) {
  theirs(over)->get_preferred_height(over, least, wished);
  cuts(over, least, wished);
}
static void width_for(GtkWidget *over, int height, int *least, int *wished) {
  theirs(over)->get_preferred_width_for_height(over, height, least, wished);
  cuts(over, least, wished);
}
static void height_for(GtkWidget *over, int width, int *least, int *wished) {
  theirs(over)->get_preferred_height_for_width(over, width, least, wished);
  cuts(over, least, wished);
}
static void asked(GtkWidget *over, GtkOrientation way, int *least, int *wished) {
  theirs(over)->adjust_size_request(over, way, least, wished);
  cuts(over, least, wished);
}
/* Before GTK makes a kind of its own from this one: that has it then as well. */
static void cut_kind(GType kind, GtkWidgetClass *was) {
  GtkWidgetClass *now = g_type_class_ref(kind);
  *was = *now;
  now->get_preferred_width = width;
  now->get_preferred_height = height;
  now->get_preferred_width_for_height = width_for;
  now->get_preferred_height_for_width = height_for;
  now->adjust_size_request = asked;
}

/* The engine calls these three instead of the libraries'. Much text in a tooltip or in what a form says holds
 * up all tabs while it is laid out. */
void gtk_tooltip_set_text(GtkTooltip *tooltip, const char *words) {
  void (*set)(GtkTooltip *, const char *);
  *(void **)&set = dlsym(RTLD_NEXT, "gtk_tooltip_set_text");
  char *some = words ? cut(words, LONGEST_WORDS) : NULL;
  set(tooltip, some);
  g_free(some);
}
void gtk_label_set_text(GtkLabel *label, const char *words) {
  void (*set)(GtkLabel *, const char *);
  *(void **)&set = dlsym(RTLD_NEXT, "gtk_label_set_text");
  char *some = cut(words, LONGEST_WORDS);
  set(label, some);
  g_free(some);
}
/* A picture of what is dragged that is longer than cairo draws is none, and the engine does not look. */
void cairo_surface_set_device_offset(cairo_surface_t *picture, double x, double y) {
  static void (*set)(cairo_surface_t *, double, double);
  if (!set) *(void **)&set = dlsym(RTLD_NEXT, "cairo_surface_set_device_offset");
  if (picture) set(picture, x, y);
}

int main(int count, char **words) {
  /* What a library prints is no message to the app. */
  out = dup(1);
  dup2(2, 1);
  gtk_init(NULL, NULL);
  cut_kind(GTK_TYPE_WINDOW, &windows);
  cut_kind(GTK_TYPE_POPOVER, &bubbles);
  if (count < 2 || out < 0) return 2;
  if (!strcmp(words[1], "box")) return box();
  if (!strcmp(words[1], "tabs")) return tabs(count, words);
  is_app = count > 2 && !strcmp(words[2], "app");

  WebKitWebContext *context = webkit_web_context_new_ephemeral();
  webkit_web_context_set_sandbox_enabled(context, has_box());
  g_signal_connect(context, "download-started", G_CALLBACK(no_download), NULL);

  WebKitUserContentManager *content = webkit_user_content_manager_new();
  WebKitUserScript *script =
      webkit_user_script_new(words[1], WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
                             WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, NULL, NULL);
  webkit_user_content_manager_add_script(content, script);
  if (is_app) {
    g_signal_connect(content, "script-message-received::ipc", G_CALLBACK(said), NULL);
    webkit_user_content_manager_register_script_message_handler(content, "ipc");
  }

  WebKitSettings *settings = webkit_settings_new_with_settings(
      "enable-developer-extras", FALSE, "javascript-can-open-windows-automatically", FALSE,
      "media-playback-requires-user-gesture", TRUE,
      /* A swipe ends with a sign that not every mouse and touchpad gives. */
      "enable-back-forward-navigation-gestures", FALSE,
      "enable-smooth-scrolling", FALSE, NULL);

  view = g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, "user-content-manager", content,
                      "settings", settings, NULL);
  g_signal_connect(view, "decide-policy", G_CALLBACK(decide), NULL);
  if (is_app) g_signal_connect(view, "load-changed", G_CALLBACK(loaded), NULL);
  g_signal_connect(view, "create", G_CALLBACK(no_window), NULL);
  g_signal_connect(view, "permission-request", G_CALLBACK(refuse), NULL);
  g_signal_connect(view, "print", G_CALLBACK(leave_out), NULL);
  g_signal_connect(view, "run-file-chooser", G_CALLBACK(leave_out), NULL);
  g_signal_connect(view, "run-color-chooser", G_CALLBACK(leave_out), NULL);
  g_signal_connect(view, "context-menu", G_CALLBACK(menu), NULL);
  g_signal_connect(view, "web-process-terminated", G_CALLBACK(crashed), NULL);
  g_signal_connect(view, "realize", G_CALLBACK(realized), NULL);

  GtkWidget *window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  gtk_window_set_decorated(GTK_WINDOW(window), FALSE);
  g_signal_connect(window, "destroy", G_CALLBACK(gtk_main_quit), NULL);
  gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));
  gtk_widget_grab_focus(GTK_WIDGET(view));
  listen(told);
  gtk_widget_show_all(window);
  gtk_main();
  return 0;
}
