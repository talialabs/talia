/* The tabs of a browser, all of one profile: they share cookies, storage and the cache, so one
 * program has them.
 *
 *   talia-web tabs <folder of the profile, or nothing for one that is kept nowhere> <folder for downloads>
 *
 * Every line, in and out, is a word, the number of a tab and more fields, with a space between two
 * and each field percent-encoded. Numbers of the app's are its choice; a tab that a page opens has
 * one from FIRST_OF_PAGES on, and is the app's from "take" on. Its window has its number in the
 * title, for the display (crates/display).
 *
 * In:  open <n> <address> [1, for one that the server drives], take <n>, seen <n> <0|1>, close <n>,
 *      go <n> <address>, back <n>, forward <n>, stop <n>, reload <n>, hard <n>, zoom <n> <factor>, answer <n> <0|1> <text>,
 *      sign <n> [<name> <password>], give <n> [<file>...], find <n> <words>, next <n>,
 *      previous <n>, unfind <n>, drop 0 <download>, scheme 0 <light|dark>, clear 0 <cookies|cache|all>,
 *      here 0 <0|1>, door 0 <wish> [<proxy>], drives 0 <script of a world of its own> <script>,
 *      cookie <import> <name> <value> <domain> <path> <expires> <lax|strict|none> <secure> <http only>,
 *      cookies <import>, once all of them were said,
 *      kept <n> <0|1>, look <n> <number> <1, where the page's scripts do not reach> <body of a function>,
 *      and those of drive.c
 * Out: at <n> <loads begun> <address> <title> <loading> <back> <forward>,
 *      failed <n> <loads begun> <address> <kind> <code> <words>, crashed <n>,
 *      popup <n> <new n> <a window of its own> <by an agent>, opens <n> <address> <by an agent>, closed <n>, ask <n> <kind> <words> <default>, asked <n>,
 *      auth <n> <host> <realm> <again>, authed <n>, files <n> <several> <kinds>, filed <n>,
 *      downloaded <n> <id> <bytes> <name> <url> <ms>, broken <n> <name> <url> <ms>, found <n> <count>, cursor <n> <name>,
 *      local <n> <wish> <|proxy|rules>, free 0 <wish>, begun <n> <loads begun> <address>,
 *      came <n> <loads begun> <address> <status> <back> <forward>, fetches <n> <loads begun>,
 *      looked <n> <number> <0|1> <text>, imported <import> <the places of those that were not taken, with commas>,
 *      and those of drive.c
 *
 * A page may say and do anything. So nothing here grows with what it does: its state is told at
 * most every PACE, it asks one thing at a time, opens a tab only after a press and MOST_NEW at
 * most, and MOST_DOWNLOADS lie here until the app drops them. It has no way to say a word to the app
 * itself: a script in a world that it does not reach has one, where "drives" gave it.
 *
 * "localhost" is the server's computer, not this one, unless the app said "here 0 1". A tab that goes
 * there is held: "local" asks the app for a door, a proxy with a secret that leads there
 * (client/src/browser/door.rs), and "door" gives it, or none, and then the page does not load. All
 * that this program asks goes through it, so it is there only while a tab is at such an address;
 * "free" says that it is not used any more. No page gets anything from this
 * computer's localhost, and none but one of localhost from the server's. */

#include <glib/gstdio.h>
#include <libsoup/soup.h>
#include <stdlib.h>
#include <string.h>

#include "web.h"

/* Newer than what the program can do without (2.42): none of them is there where they are not. */
#pragma weak webkit_settings_get_all_features
#pragma weak webkit_settings_set_feature_enabled
#pragma weak webkit_feature_list_get_length
#pragma weak webkit_feature_list_get
#pragma weak webkit_feature_get_identifier
#pragma weak webkit_feature_list_unref

/* Milliseconds from one word on where a tab is to the next. */
#define PACE 50
#define FIRST_OF_PAGES (1u << 30)
/* Tabs that pages opened and the app does not know yet. */
#define MOST_NEW 8
/* New tabs that a page may ask for in one second: one press can stand for many. */
#define MOST_OPENED 4
#define MOST_DOWNLOADS 20
#define LARGEST_DOWNLOAD (1024ull * 1024 * 1024)
/* Signs of a title, an address or a question that are passed on. */
#define LONGEST_TITLE 512
#define LONGEST_ADDRESS 16384
#define LONGEST_QUESTION 4096
/* Loads of a tab that wait for the door: its frames ask too, and nothing tells them from the page. */
#define MOST_HELD 16
/* Seconds between two looks at whether the door is used, for how long it stays after the last load
 * that went there, and for how long more while something else loads, which its end breaks off. */
#define LOOK 2
#define LINGER 10
#define LONGEST_LINGER 120
/* So many times a page of another site has the door opened without a press. */
#define MOST_LEADS 3
/* Bytes of an answer that the page's own scripts may have made. */
#define LONGEST_ANSWER (256 * 1024)
/* The world of the app's scripts, which the page's do not reach. */
#define MARKS "talia-marks"
/* Nothing listens there, and only the system's own programs can. */
#define NOWHERE "socks5://127.0.0.1:1"

typedef struct {
  guint number;
  WebKitWebView *view;
  GtkWidget *window;
  Drive *drive;
  gboolean is_new, is_seen, is_kept;
  guint begun, waits, opened;
  gint64 opened_since;
  WebKitScriptDialog *question;
  WebKitAuthenticationRequest *sign_in;
  WebKitFileChooserRequest *chooser;
  const char *cursor;
  /* The page that is there, not the one that is to come, is one of localhost. */
  gboolean is_at_local;
  guint leads;
  gint64 led;
  /* When the app ran a script last in it, or in one of those that opened one another. They share a process, and
   * WebKit takes such a script for a press of the person's in all of it. */
  gint64 *looked;
  /* When somebody pressed here last. */
  gint64 pressed;
  /* Where it, or a frame of it, was not let. */
  char *refused;
} Tab;

typedef struct {
  guint of, id;
  gboolean has_ended;
  guint64 bytes;
  gint64 began;
  char *name, *file;
} Download;

/* What a page or a frame wants, or without a decision what the app said. */
typedef struct {
  WebKitPolicyDecision *decision;
  char *address;
  guint of;
  gboolean is_told;
} Held;

static GHashTable *all;
/* The tab where the button that things are dragged with was pressed last, or none once it is let go. */
static guint holder;
/* The downloads that run, and the files of those that have ended. */
static GHashTable *running, *kept;
static WebKitWebContext *context;
static WebKitSettings *settings;
/* The first is of every tab that the server does not drive, each other of one that it does. A page's
 * service worker goes by those of the page that came last, also when that is gone: so they all stay,
 * and what is forbidden changes in all. */
static GPtrArray *contents;
static const char *downloads;
/* What a tab gets that the server drives. */
static char *driver, *console;
/* What pages may ask for, by where the server is, and the third while no page gets anything of localhost. */
static WebKitUserContentFilter *for_here, *for_elsewhere, *for_all;
/* The way to localhost. SHUT is what is left of a door that is gone while a page still counts on it. */
static gboolean is_here, is_closed;
typedef enum { STRAIGHT, OPEN, SHUT } Way;
static Way way = STRAIGHT;
static GPtrArray *held;
/* The last one wished for, a number that grows also from one program to the next. */
static gint64 wish, went_local, went_shut, unused;
static gboolean wishes, is_looked_up;
static const char *cannot = "";
/* None but pages ask for anything while no door is there. */
static gboolean is_guarded;
static guint looks;
static guint next_new = FIRST_OF_PAGES, next_download = 1;

static WebKitWebView *made(Tab *tab, WebKitWebView *opener, gboolean drives);
static gboolean is_local(const char *address);

char *cut(const char *words, glong most) {
  char *whole = g_utf8_make_valid(words ? words : "", -1);
  if (g_utf8_strlen(whole, -1) > most) *g_utf8_offset_to_pointer(whole, most) = 0;
  return whole;
}

/* `fields` end with NULL. */
void tell(const char *what, guint of, ...) {
  GString *line = g_string_new(NULL);
  g_string_append_printf(line, "%u", of);
  va_list fields;
  va_start(fields, of);
  for (const char *one; (one = va_arg(fields, const char *));) {
    char *safe = g_uri_escape_string(one, NULL, FALSE);
    g_string_append_c(line, ' ');
    g_string_append(line, safe);
    g_free(safe);
  }
  va_end(fields);
  say(what, line->str);
  g_string_free(line, TRUE);
}

static const char *yes(gboolean is) { return is ? "1" : "0"; }

static Tab *tab_of(gpointer view) { return g_object_get_data(G_OBJECT(view), "tab"); }

/* Where it is. */

static gboolean tell_place(gpointer data) {
  Tab *tab = data;
  tab->waits = 0;
  char *address = cut(webkit_web_view_get_uri(tab->view), LONGEST_ADDRESS);
  char *title = cut(webkit_web_view_get_title(tab->view), LONGEST_TITLE);
  char *begun = g_strdup_printf("%u", tab->begun);
  tell("at", tab->number, begun, address, title, yes(webkit_web_view_is_loading(tab->view)),
       yes(webkit_web_view_can_go_back(tab->view)), yes(webkit_web_view_can_go_forward(tab->view)),
       NULL);
  g_free(begun);
  g_free(title);
  g_free(address);
  return G_SOURCE_REMOVE;
}

static void moved(Tab *tab) {
  if (!tab->waits) tab->waits = g_timeout_add(PACE, tell_place, tab);
}

static void changed(GObject *view, GParamSpec *what, gpointer data) { moved(data); }

/* What it asked is not asked any more. */
static void end_question(Tab *tab) {
  if (!tab->question) return;
  WebKitScriptDialog *question = tab->question;
  tab->question = NULL;
  webkit_script_dialog_close(question);
  webkit_script_dialog_unref(question);
  tell("asked", tab->number, NULL);
}

static void end_chooser(Tab *tab, const char *const *files) {
  if (!tab->chooser) return;
  WebKitFileChooserRequest *chooser = tab->chooser;
  tab->chooser = NULL;
  if (files && files[0])
    webkit_file_chooser_request_select_files(chooser, files);
  else
    webkit_file_chooser_request_cancel(chooser);
  g_object_unref(chooser);
  tell("filed", tab->number, NULL);
}

static void end_sign_in(Tab *tab, WebKitCredential *with) {
  if (!tab->sign_in) return;
  WebKitAuthenticationRequest *sign_in = tab->sign_in;
  tab->sign_in = NULL;
  g_signal_handlers_disconnect_by_data(sign_in, tab);
  if (with)
    webkit_authentication_request_authenticate(sign_in, with);
  else
    webkit_authentication_request_cancel(sign_in);
  g_object_unref(sign_in);
  tell("authed", tab->number, NULL);
}

/* At once, and in order with what the page's script says: it is of the page that came last. */
static void tell_load(Tab *tab, WebKitLoadEvent event) {
  if (!tab->drive || (event != WEBKIT_LOAD_STARTED && event != WEBKIT_LOAD_COMMITTED)) return;
  char *begun = g_strdup_printf("%u", tab->begun);
  char *address = cut(webkit_web_view_get_uri(tab->view), LONGEST_ADDRESS);
  if (event == WEBKIT_LOAD_STARTED) {
    tell("begun", tab->number, begun, address, NULL);
  } else {
    drive_leaves(tab->drive);
    WebKitWebResource *page = webkit_web_view_get_main_resource(tab->view);
    WebKitURIResponse *response = page ? webkit_web_resource_get_response(page) : NULL;
    char *status = g_strdup_printf("%u", response ? webkit_uri_response_get_status_code(response) : 0);
    tell("came", tab->number, begun, address, status, yes(webkit_web_view_can_go_back(tab->view)),
         yes(webkit_web_view_can_go_forward(tab->view)), NULL);
    g_free(status);
  }
  g_free(address);
  g_free(begun);
}

static void loads(WebKitWebView *of, WebKitLoadEvent event, gpointer data) {
  Tab *tab = data;
  if (event == WEBKIT_LOAD_STARTED) tab->begun++;
  tell_load(tab, event);
  if (event == WEBKIT_LOAD_COMMITTED) {
    end_chooser(tab, NULL);
    tab->is_at_local = is_local(webkit_web_view_get_uri(of));
    tab->leads = 0;
    g_clear_pointer(&tab->refused, g_free);
  }
  moved(tab);
}

static void failed(Tab *tab, const char *address, const char *kind, int code, const char *words) {
  char *begun = g_strdup_printf("%u", tab->begun);
  char *number = g_strdup_printf("%d", code);
  char *at = cut(address, LONGEST_ADDRESS);
  tell("failed", tab->number, begun, at, kind, number, words, NULL);
  g_free(at);
  g_free(number);
  g_free(begun);
}

static gboolean load_failed(WebKitWebView *of, WebKitLoadEvent event, const char *address,
                            GError *error, gpointer data) {
  /* A load that another one or a download took the place of is no failure. */
  if (g_error_matches(error, WEBKIT_NETWORK_ERROR, WEBKIT_NETWORK_ERROR_CANCELLED) ||
      g_error_matches(error, WEBKIT_POLICY_ERROR,
                      WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE))
    return TRUE;
  Tab *tab = data;
  /* It has no word for this one, and after a redirect it has the address before it. */
  if (tab->refused && error->domain == WEBKIT_POLICY_ERROR) {
    failed(tab, tab->refused, "g-io-error-quark", G_IO_ERROR_CONNECTION_REFUSED, "");
    return TRUE;
  }
  failed(data, address, g_quark_to_string(error->domain), error->code, error->message);
  return TRUE;
}

static gboolean load_unsafe(WebKitWebView *of, const char *address, GTlsCertificate *with,
                            GTlsCertificateFlags errors, gpointer data) {
  failed(data, address, "certificate", errors, "");
  return TRUE;
}

static void crashed(WebKitWebView *of, WebKitWebProcessTerminationReason why, gpointer data) {
  Tab *tab = data;
  end_question(tab);
  end_chooser(tab, NULL);
  end_sign_in(tab, NULL);
  char *begun = g_strdup_printf("%u", tab->begun);
  tell("crashed", tab->number, begun, NULL);
  g_free(begun);
}

/* Where it may go. */

static gboolean is_attachment(WebKitURIResponse *response) {
  SoupMessageHeaders *headers = webkit_uri_response_get_http_headers(response);
  char *kind = NULL;
  GHashTable *more = NULL;
  if (!headers || !soup_message_headers_get_content_disposition(headers, &kind, &more)) return FALSE;
  gboolean is = !g_ascii_strcasecmp(kind, "attachment");
  g_free(kind);
  g_hash_table_unref(more);
  return is;
}

/* The way to localhost. */

/* As crates/client/src/browser/here.rs has it. */
static const char *own_names[] = {"localhost", "localhost.localdomain", "ip6-localhost",
                                  "ip6-loopback"};

static gboolean is_local(const char *address) {
  if (!address) return FALSE;
  if (g_str_has_prefix(address, "blob:")) address += 5;
  if (!is_web(address)) return FALSE;
  char *host = NULL;
  /* What cannot be read is not let through. */
  if (!g_uri_split_network(address, G_URI_FLAGS_PARSE_RELAXED, NULL, &host, NULL, NULL) || !host)
    return TRUE;
  for (gsize end = strlen(host); end && host[end - 1] == '.'; end--) host[end - 1] = 0;
  gboolean is = g_str_has_suffix(host, ".localhost");
  for (gsize at = 0; !is && at < G_N_ELEMENTS(own_names); at++)
    is = !g_ascii_strcasecmp(host, own_names[at]);
  GInetAddress *ip = g_inet_address_new_from_string(host);
  if (ip) {
    const guint8 *bytes = g_inet_address_to_bytes(ip);
    static const guint8 mapped[12] = {[10] = 0xff, [11] = 0xff};
    is = g_inet_address_get_is_loopback(ip) || g_inet_address_get_is_any(ip);
    if (g_inet_address_get_family(ip) == G_SOCKET_FAMILY_IPV6 && !memcmp(bytes, mapped, 12)) {
      static const guint8 any[4];
      is = bytes[12] == 127 || !memcmp(bytes + 12, any, 4);
    }
    g_object_unref(ip);
  }
  g_free(host);
  return is;
}

static void filters(WebKitUserContentFilter *filter, gboolean are) {
  for (guint at = 0; at < contents->len; at++) {
    if (are)
      webkit_user_content_manager_add_filter(contents->pdata[at], filter);
    else
      webkit_user_content_manager_remove_filter(contents->pdata[at], filter);
  }
}

static WebKitUserContentManager *new_content(void) {
  WebKitUserContentManager *content = webkit_user_content_manager_new();
  g_ptr_array_add(contents, content);
  webkit_user_content_manager_add_filter(content, is_here ? for_here : for_elsewhere);
  if (is_closed) webkit_user_content_manager_add_filter(content, for_all);
  return content;
}

/* Whether pages get nothing from localhost at all: so it is wherever there is no door. */
static void closes_off(gboolean is) {
  if (is == is_closed || !for_all) return;
  is_closed = is;
  filters(for_all, is);
}

static void goes_by(Way new_way, const char *proxy) {
  if (new_way != OPEN) closes_off(!is_here);
  if (new_way != way || new_way == OPEN) {
    WebKitWebsiteDataManager *of = webkit_web_context_get_website_data_manager(context);
    WebKitNetworkProxySettings *by =
        new_way == STRAIGHT ? NULL
                            : webkit_network_proxy_settings_new(new_way == OPEN ? proxy : NOWHERE, NULL);
    webkit_website_data_manager_set_network_proxy_settings(
        of, by ? WEBKIT_NETWORK_PROXY_MODE_CUSTOM : WEBKIT_NETWORK_PROXY_MODE_DEFAULT, by);
    if (by) webkit_network_proxy_settings_free(by);
  }
  if (new_way == SHUT) went_shut = g_get_monotonic_time();
  way = new_way;
  if (way == OPEN) closes_off(FALSE);
}

static void drop_held(gpointer data) {
  Held *one = data;
  if (one->decision) g_object_unref(one->decision);
  g_free(one->address);
  g_free(one);
}

/* The person wants it, which the engine does not know: no page before has used that up. */
static void goes_to(Tab *tab, const char *address) {
  tab->leads = 0;
  webkit_web_view_load_uri(tab->view, address);
}

/* What waited loads, or fails. A page and its frames look the same: a load that is let go where all is
 * closed off fails by itself, and the engine says so for the page alone. */
static void let_go(gboolean loads) {
  GPtrArray *all_held = held;
  held = g_ptr_array_new_with_free_func(drop_held);
  for (guint at = 0; at < all_held->len; at++) {
    Held *one = all_held->pdata[at];
    Tab *tab = g_hash_table_lookup(all, GUINT_TO_POINTER(one->of));
    if (tab && one->decision && !loads) {
      g_free(tab->refused);
      tab->refused = g_strdup(one->address);
    }
    if (one->decision && (loads || is_closed))
      webkit_policy_decision_use(one->decision);
    else if (one->decision)
      webkit_policy_decision_ignore(one->decision);
    else if (tab && loads)
      goes_to(tab, one->address);
    else if (tab) {
      failed(tab, one->address, "g-io-error-quark", G_IO_ERROR_CONNECTION_REFUSED, "");
      moved(tab);
    }
  }
  g_ptr_array_unref(all_held);
}

/* The tab goes somewhere else, or is gone. */
static void forget_held(guint of) {
  for (guint at = held->len; at-- > 0;) {
    Held *one = held->pdata[at];
    if (one->of != of) continue;
    one = g_ptr_array_steal_index(held, at);
    if (one->decision) webkit_policy_decision_ignore(one->decision);
    drop_held(one);
    /* The other one could have let go of some. */
    at = MIN(at, held->len);
  }
}

static void say_free(gint64 which) {
  char *number = g_strdup_printf("%" G_GINT64_FORMAT, which);
  tell("free", 0, number, NULL);
  g_free(number);
}

static void needs_no_door(void) {
  if (looks) g_source_remove(looks);
  looks = 0;
  unused = 0;
  if (way == STRAIGHT && !wishes) return;
  wishes = FALSE;
  goes_by(STRAIGHT, NULL);
  /* Said after it: nobody comes to a door that is not there any more. */
  say_free(wish);
}

/* A door whose app gave it up, or lost it. */
static void loses_door(void) {
  if (way == OPEN) goes_by(SHUT, NULL);
}

static gboolean is_used(gboolean *loads) {
  gint64 now = g_get_monotonic_time();
  gboolean is = held->len || (way != SHUT && now - went_local < LINGER * G_USEC_PER_SEC);
  /* A page that lost its door does not keep other sites from the network for ever: by then it has
   * heard that localhost is closed off. */
  gboolean counts = way != SHUT || now - went_shut < LINGER * G_USEC_PER_SEC;
  GHashTableIter each;
  gpointer one;
  g_hash_table_iter_init(&each, all);
  while (g_hash_table_iter_next(&each, NULL, &one)) {
    Tab *tab = one;
    is |= counts && (tab->is_at_local || is_local(webkit_web_view_get_uri(tab->view)));
    *loads |= webkit_web_view_is_loading(tab->view);
  }
  g_hash_table_iter_init(&each, running);
  while (g_hash_table_iter_next(&each, NULL, &one)) *loads |= !((Download *)one)->has_ended;
  return is;
}

static gboolean look_for_use(gpointer data) {
  gboolean loads = FALSE;
  gint64 now = g_get_monotonic_time();
  if (is_used(&loads)) {
    unused = 0;
    if (way == OPEN) closes_off(FALSE);
    return G_SOURCE_CONTINUE;
  }
  if (!unused) unused = now;
  if (way == OPEN && loads && now - unused < LONGEST_LINGER * G_USEC_PER_SEC)
    return G_SOURCE_CONTINUE;
  /* First all pages hear that localhost is closed off, and the door goes with the next look. */
  if (way == OPEN && !is_closed) {
    closes_off(TRUE);
    return G_SOURCE_CONTINUE;
  }
  looks = 0;
  needs_no_door();
  return G_SOURCE_REMOVE;
}

static void tell_held(void) {
  char *number = g_strdup_printf("%" G_GINT64_FORMAT, wish);
  for (guint at = 0; at < held->len; at++) {
    Held *one = held->pdata[at];
    if (!one->is_told) tell("local", one->of, number, cannot, NULL);
    one->is_told = TRUE;
  }
  g_free(number);
}

/* The door cannot do what this computer's proxy does for other sites, and does not go by it. */
static void looked_up(GObject *of, GAsyncResult *result, gpointer data) {
  char **ways = g_proxy_resolver_lookup_finish(G_PROXY_RESOLVER(of), result, NULL);
  if (ways && ways[0] && !g_str_has_prefix(ways[0], "direct:")) cannot = "proxy";
  g_strfreev(ways);
  is_looked_up = TRUE;
  tell_held();
}

static void hold(Tab *tab, WebKitPolicyDecision *decision, const char *address) {
  guint waits = 0;
  for (guint at = 0; at < held->len; at++) waits += ((Held *)held->pdata[at])->of == tab->number;
  if (waits >= MOST_HELD) {
    webkit_policy_decision_ignore(decision);
    return;
  }
  Held *one = g_new0(Held, 1);
  one->decision = decision ? g_object_ref(decision) : NULL;
  one->address = g_strdup(address);
  one->of = tab->number;
  g_ptr_array_add(held, one);
  if (!looks) looks = g_timeout_add_seconds(LOOK, look_for_use, NULL);
  if (!wishes) {
    wishes = TRUE;
    is_looked_up = FALSE;
    cannot = is_guarded ? "" : "rules";
    wish = MAX(wish + 1, g_get_monotonic_time());
    g_proxy_resolver_lookup_async(g_proxy_resolver_get_default(), "https://example.com/", NULL,
                                  looked_up, NULL);
  } else if (is_looked_up) {
    tell_held();
  }
}

/* Where the app sends a tab. The engine knocks at an address before it asks whether it may go there, so
 * it hears of one of localhost only with the door. */
static void go(Tab *tab, const char *address) {
  forget_held(tab->number);
  if (is_here || way == OPEN || !is_local(address))
    goes_to(tab, address);
  else
    hold(tab, NULL, address);
}

/* Whether what the page wants may have a door opened, or keep it: a page of another site could do so
 * for ever with its frames. */
static gboolean may_lead(Tab *tab, gboolean is_pressed) {
  gint64 now = g_get_monotonic_time();
  if (tab->is_at_local || is_pressed) return TRUE;
  if (!tab->leads || now - tab->led > LINGER * G_USEC_PER_SEC) {
    if (tab->leads >= MOST_LEADS) return FALSE;
    tab->leads++;
    tab->led = now;
  }
  return TRUE;
}

static void door(const char *of, const char *proxy) {
  gint64 which = g_ascii_strtoll(of, NULL, 10);
  if (which != wish || (way == STRAIGHT && !wishes)) {
    say_free(which);
    return;
  }
  wishes = FALSE;
  gboolean is = *proxy && is_guarded;
  if (is)
    goes_by(OPEN, proxy);
  else
    loses_door();
  let_go(is);
}

/* Before 2.52 the rules do not hold for service workers, which run on when their page is gone and ask
 * for whatever they like. */
static gboolean lets_workers(gboolean are) {
  if (webkit_get_major_version() > 2 || webkit_get_minor_version() >= 52) return TRUE;
  if (!webkit_settings_get_all_features) return FALSE;
  gboolean is_done = FALSE;
  WebKitFeatureList *features = webkit_settings_get_all_features();
  for (gsize at = 0; at < webkit_feature_list_get_length(features); at++) {
    WebKitFeature *one = webkit_feature_list_get(features, at);
    if (strcmp(webkit_feature_get_identifier(one), "ServiceWorkers")) continue;
    webkit_settings_set_feature_enabled(settings, one, are);
    is_done = TRUE;
  }
  webkit_feature_list_unref(features);
  return is_done;
}

static void server_is_here(gboolean is) {
  if (is == is_here) return;
  is_here = is;
  lets_workers(is);
  GHashTableIter each;
  gpointer one;
  g_hash_table_iter_init(&each, all);
  while (!is && g_hash_table_iter_next(&each, NULL, &one))
    g_clear_pointer(&((Tab *)one)->drive, drive_free);
  /* Never without either. */
  filters(is ? for_here : for_elsewhere, TRUE);
  filters(is ? for_elsewhere : for_here, FALSE);
  closes_off(!is);
  if (!is) return;
  needs_no_door();
  let_go(TRUE);
}

typedef struct {
  WebKitUserContentFilter *filter;
  gboolean is_done;
} Compiled;

static void compiled(GObject *store, GAsyncResult *result, gpointer data) {
  Compiled *to = data;
  GError *error = NULL;
  to->filter = webkit_user_content_filter_store_save_finish(WEBKIT_USER_CONTENT_FILTER_STORE(store),
                                                            result, &error);
  if (error) g_printerr("talia: no rules for pages: %s\n", error->message);
  g_clear_error(&error);
  to->is_done = TRUE;
}

/* Hosts as the engine writes them; a name ends in any number of dots, as the app reads it. */
static const char *own_hosts[] = {
#include "own-hosts.h"
};
static const char *local_hosts[] = {
#include "local-hosts.h"
};

/* The addresses of all these, as words of a JSON list. */
static void add_hosts(GPtrArray *to, const char **hosts, gsize count) {
  for (gsize at = 0; at < count; at++) {
    char *host = g_strescape(hosts[at], NULL);
    g_ptr_array_add(to, g_strdup_printf("\"^[a-z]+://([^/@]*@)?%s(:[0-9]+)?/\"", host));
    g_free(host);
  }
}

static GPtrArray *hosts(gboolean own, gboolean local) {
  GPtrArray *all = g_ptr_array_new_with_free_func(g_free);
  if (own) add_hosts(all, own_hosts, G_N_ELEMENTS(own_hosts));
  if (local) add_hosts(all, local_hosts, G_N_ELEMENTS(local_hosts));
  return all;
}

/* One rule for each address. `more` stands in each. */
static void add_rules(GString *json, gboolean own, const char *more, const char *does) {
  GPtrArray *all = hosts(own, !own);
  for (guint at = 0; at < all->len; at++)
    g_string_append_printf(json, "%s{\"trigger\":{\"url-filter\":%s%s},\"action\":{\"type\":\"%s\"}}",
                           json->len > 1 ? "," : "", (char *)all->pdata[at], more, does);
  g_ptr_array_unref(all);
}

/* `, "unless-top-url": [...]`, or "if-top-url" */
static char *from(const char *are, gboolean own, gboolean local) {
  GPtrArray *all = hosts(own, local);
  g_ptr_array_add(all, NULL);
  char *joined = g_strjoinv(",", (char **)all->pdata);
  char *words = g_strdup_printf(",\"%s-top-url\":[%s]", are, joined);
  g_free(joined);
  g_ptr_array_unref(all);
  return words;
}

/* Takes the list of rules, which is not closed. */
static WebKitUserContentFilter *filter(WebKitUserContentFilterStore *store, const char *name,
                                       GString *json) {
  g_string_append_c(json, ']');
  GBytes *source = g_string_free_to_bytes(json);
  Compiled one = {0};
  webkit_user_content_filter_store_save(store, name, source, NULL, compiled, &one);
  while (!one.is_done) g_main_context_iteration(NULL, TRUE);
  g_bytes_unref(source);
  return one.filter;
}

/* As crates/client/src/browser/rules.rs has them for a Mac. Nothing of the local network for a page
 * that is not from there. With the server on this computer one of localhost is, and localhost is
 * open to every page. With the server elsewhere a page of localhost is far from here, and only such
 * a one gets anything from localhost, while there is a door. */
static void make_rules(void) {
  char *folder = g_dir_make_tmp("talia-rules-XXXXXX", NULL);
  if (!folder) return;
  WebKitUserContentFilterStore *store = webkit_user_content_filter_store_new(folder);
  char *own = from("unless", TRUE, FALSE), *local = from("unless", FALSE, TRUE);
  char *both = from("unless", TRUE, TRUE), *of_own = from("if", TRUE, FALSE);
  GString *json = g_string_new("[");
  add_rules(json, FALSE, local, "block");
  /* "localhost" is a word like the name of a router: as a page, and as what one asks for. */
  add_rules(json, FALSE, of_own, "block");
  add_rules(json, TRUE, "", "ignore-previous-rules");
  add_rules(json, TRUE, own, "block");
  for_elsewhere = filter(store, "elsewhere", json);
  json = g_string_new("[");
  add_rules(json, FALSE, both, "block");
  add_rules(json, TRUE, "", "ignore-previous-rules");
  for_here = filter(store, "here", json);
  json = g_string_new("[");
  add_rules(json, TRUE, "", "block");
  for_all = filter(store, "all", json);
  g_free(own);
  g_free(local);
  g_free(both);
  g_free(of_own);
  g_object_unref(store);
  /* The engine has them open. */
  GDir *files = g_dir_open(folder, 0, NULL);
  for (const char *name; files && (name = g_dir_read_name(files));) {
    char *file = g_build_filename(folder, name, NULL);
    g_unlink(file);
    g_free(file);
  }
  if (files) g_dir_close(files);
  g_rmdir(folder);
  g_free(folder);
}

static gboolean may_open(Tab *tab) {
  gint64 now = g_get_monotonic_time();
  if (!tab->opened_since || now - tab->opened_since > G_USEC_PER_SEC) {
    tab->opened_since = now;
    tab->opened = 0;
  }
  return ++tab->opened <= MOST_OPENED;
}

/* Whether the person or an agent pressed: the engine takes a script of the app's for a press too. A page can
 * hold one up, and what it does later for it, until it likes. So only a press that came after the last counts. */
static gboolean is_pressed(const Tab *tab, gboolean is_gesture) {
  return is_gesture && (!*tab->looked || tab->pressed > *tab->looked);
}

static gboolean pressed(GtkWidget *view, GdkEvent *event, gpointer data) {
  Tab *tab = data;
  tab->pressed = g_get_monotonic_time();
  if (event->type == GDK_BUTTON_PRESS && event->button.button == GDK_BUTTON_PRIMARY) holder = tab->number;
  return FALSE;
}

static gboolean released(GtkWidget *view, GdkEvent *event, gpointer data) {
  if (event->button.button == GDK_BUTTON_PRIMARY) holder = 0;
  return FALSE;
}

static gboolean calls_off(gpointer drag) {
  /* The display has said by then that nothing becomes of it yet: GTK begins with what the page would like. */
  gdk_display_sync(gdk_display_get_default());
  gtk_drag_cancel(drag);
  return FALSE;
}

/* A page may take its time to say what is dragged. When the person has let go meanwhile and holds something in
 * another tab, GTK would drag the thing of this page there. The engine hears of the end only once it has begun. */
static void drags(GtkWidget *view, GdkDragContext *drag, gpointer data) {
  if (holder == ((Tab *)data)->number)
    /* No view hears of the button while it lasts. */
    holder = 0;
  else
    g_idle_add_full(G_PRIORITY_HIGH, calls_off, g_object_ref(drag), g_object_unref);
}

typedef struct {
  guint tab;
  gboolean is_apart;
  char *number;
} Look;

static void looked(GObject *of, GAsyncResult *result, gpointer data) {
  Look *look = data;
  JSCValue *value = webkit_web_view_call_async_javascript_function_finish(WEBKIT_WEB_VIEW(of), result, NULL);
  char *text = value && jsc_value_is_string(value) ? jsc_value_to_string(value) : NULL;
  gboolean is = text && (look->is_apart || strlen(text) <= LONGEST_ANSWER);
  tell("looked", look->tab, look->number, yes(is), is ? text : "The page did not answer", NULL);
  g_free(text);
  g_clear_object(&value);
  g_free(look->number);
  g_free(look);
}

/* Runs a script of the app's in the page. It is no press of anybody's. */
static void looks_at(Tab *tab, const char *number, gboolean is_apart, const char *body) {
  /* A world that nobody holds is forgotten after a while (seen with WebKitGTK 2.52), with all that a script
   * left in it. This script is given to no page. */
  static WebKitUserScript *holds;
  if (!holds)
    holds = webkit_user_script_new_for_world("", WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
                                             WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START, MARKS, NULL, NULL);
  *tab->looked = g_get_monotonic_time();
  Look *look = g_new(Look, 1);
  *look = (Look){tab->number, is_apart, g_strdup(number)};
  webkit_web_view_call_async_javascript_function(tab->view, body, -1, NULL, is_apart ? MARKS : NULL, NULL,
                                                 NULL, looked, look);
}

static gboolean decide(WebKitWebView *of, WebKitPolicyDecision *decision,
                       WebKitPolicyDecisionType type, gpointer data) {
  Tab *tab = data;
  if (type == WEBKIT_POLICY_DECISION_TYPE_RESPONSE) {
    WebKitResponsePolicyDecision *answer = WEBKIT_RESPONSE_POLICY_DECISION(decision);
    if (webkit_response_policy_decision_is_mime_type_supported(answer) &&
        !is_attachment(webkit_response_policy_decision_get_response(answer)))
      return FALSE;
    if (tab->drive && webkit_response_policy_decision_is_main_frame_main_resource(answer)) {
      char *begun = g_strdup_printf("%u", tab->begun);
      tell("fetches", tab->number, begun, NULL);
      g_free(begun);
    }
    webkit_policy_decision_download(decision);
    return TRUE;
  }
  WebKitNavigationAction *action = webkit_navigation_policy_decision_get_navigation_action(
      WEBKIT_NAVIGATION_POLICY_DECISION(decision));
  const char *address = webkit_uri_request_get_uri(webkit_navigation_action_get_request(action));
  /* Never to another program's addresses, nor to a file. */
  if (!address || !(is_web(address) || g_str_has_prefix(address, "about:") ||
                    g_str_has_prefix(address, "blob:") || g_str_has_prefix(address, "data:"))) {
    webkit_policy_decision_ignore(decision);
    return TRUE;
  }
  /* What is a new window comes as one ("create"). A link with Ctrl or the wheel's button is a tab too. */
  if (type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION &&
      webkit_navigation_action_get_navigation_type(action) == WEBKIT_NAVIGATION_TYPE_LINK_CLICKED &&
      is_pressed(tab, webkit_navigation_action_is_user_gesture(action)) && is_web(address) &&
      (webkit_navigation_action_get_mouse_button(action) == 2 ||
       webkit_navigation_action_get_modifiers(action) & GDK_CONTROL_MASK)) {
    if (may_open(tab)) {
      char *whole = cut(address, LONGEST_ADDRESS);
      tell("opens", tab->number, whole, yes(drive_is_agents(tab->drive)), NULL);
      g_free(whole);
    }
    webkit_policy_decision_ignore(decision);
    return TRUE;
  }
  if (type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION && !is_here && is_local(address)) {
    if (!may_lead(tab, is_pressed(tab, webkit_navigation_action_is_user_gesture(action)))) {
      webkit_policy_decision_ignore(decision);
      return TRUE;
    }
    went_local = g_get_monotonic_time();
    if (way == OPEN) {
      closes_off(FALSE);
      return FALSE;
    }
    hold(tab, decision, address);
    return TRUE;
  }
  return FALSE;
}

typedef struct {
  guint opener, number;
  gboolean is_agents, is_tab;
} New;

/* Whether the page asked for more than a tab, by what WebKit tells: a size, a place, and what it wants to
 * be without. It does not tell of `popup`, of what the page wants to have, nor of a size or a place of
 * nothing. */
static gboolean is_window(WebKitWindowProperties *of) {
  GdkRectangle at;
  webkit_window_properties_get_geometry(of, &at);
  return at.x || at.y || at.width || at.height || !webkit_window_properties_get_toolbar_visible(of) ||
         !webkit_window_properties_get_menubar_visible(of) ||
         !webkit_window_properties_get_locationbar_visible(of) ||
         !webkit_window_properties_get_statusbar_visible(of) ||
         !webkit_window_properties_get_scrollbars_visible(of) ||
         !webkit_window_properties_get_resizable(of);
}

/* WebKit knows what was asked for once it has the view. */
static gboolean tells_new(gpointer data) {
  New *new = data;
  Tab *tab = g_hash_table_lookup(all, GUINT_TO_POINTER(new->number));
  if (!tab) return G_SOURCE_REMOVE;
  char *number = g_strdup_printf("%u", new->number);
  gboolean is_tab = new->is_tab && !is_window(webkit_web_view_get_window_properties(tab->view));
  tell("popup", new->opener, number, yes(!is_tab), yes(new->is_agents), NULL);
  g_free(number);
  return G_SOURCE_REMOVE;
}

/* Whether nothing but a tab can be meant: a link or a form asks for no more, and what a script asked for
 * page.js knows. Whatever is not known to be a tab is a window, which no agent has. */
static gboolean is_tabs(Tab *tab, WebKitNavigationAction *action) {
  Opens said = drive_opens(tab->drive);
  WebKitNavigationType type = webkit_navigation_action_get_navigation_type(action);
  return said != OPENS_WINDOW && !(webkit_navigation_action_get_modifiers(action) & GDK_SHIFT_MASK) &&
         (said == OPENS_TAB || type == WEBKIT_NAVIGATION_TYPE_LINK_CLICKED ||
          type == WEBKIT_NAVIGATION_TYPE_FORM_SUBMITTED);
}

static GtkWidget *opens(WebKitWebView *of, WebKitNavigationAction *action, gpointer data) {
  Tab *tab = data;
  guint unknown = 0;
  GHashTableIter each;
  gpointer one;
  g_hash_table_iter_init(&each, all);
  while (g_hash_table_iter_next(&each, NULL, &one)) unknown += ((Tab *)one)->is_new;
  if (!is_pressed(tab, webkit_navigation_action_is_user_gesture(action)) || unknown >= MOST_NEW || !may_open(tab))
    return NULL;
  gboolean is_tab = !tab->drive || is_tabs(tab, action);
  Tab *new = g_new0(Tab, 1);
  new->looked = g_rc_box_acquire(tab->looked);
  new->number = next_new++;
  new->is_new = TRUE;
  WebKitWebView *view = made(new, of, FALSE);
  New *news = g_new(New, 1);
  *news = (New){tab->number, new->number, drive_is_agents(tab->drive), is_tab};
  /* Before anything that the new page says. */
  g_idle_add_full(G_PRIORITY_HIGH, tells_new, news, g_free);
  return GTK_WIDGET(view);
}

/* Which tab a frame is in (drive.c). Nothing is there. */
static void named(WebKitURISchemeRequest *request, gpointer data) {
  WebKitWebView *view = webkit_uri_scheme_request_get_web_view(request);
  Tab *tab = view ? g_object_get_data(G_OBJECT(view), "tab") : NULL;
  if (tab) drive_named(tab->drive, webkit_uri_scheme_request_get_path(request));
  GError *error = g_error_new_literal(G_IO_ERROR, G_IO_ERROR_NOT_FOUND, "Nothing is there");
  webkit_uri_scheme_request_finish_error(request, error);
  g_error_free(error);
}

static void closes(WebKitWebView *of, gpointer data) { tell("closed", ((Tab *)data)->number, NULL); }

/* What it asks the person. */

static gboolean asks(WebKitWebView *of, WebKitScriptDialog *dialog, gpointer data) {
  Tab *tab = data;
  end_question(tab);
  static const char *kinds[] = {"alert", "confirm", "prompt", "beforeunload"};
  WebKitScriptDialogType type = webkit_script_dialog_get_dialog_type(dialog);
  if (type >= G_N_ELEMENTS(kinds)) return FALSE;
  tab->question = webkit_script_dialog_ref(dialog);
  char *words = cut(webkit_script_dialog_get_message(dialog), LONGEST_QUESTION);
  char *given = cut(type == WEBKIT_SCRIPT_DIALOG_PROMPT
                        ? webkit_script_dialog_prompt_get_default_text(dialog)
                        : "",
                    LONGEST_QUESTION);
  tell("ask", tab->number, kinds[type], words, given, NULL);
  g_free(given);
  g_free(words);
  return TRUE;
}

static void answered(Tab *tab, gboolean accepts, const char *words) {
  if (!tab->question) return;
  WebKitScriptDialogType type = webkit_script_dialog_get_dialog_type(tab->question);
  if (type == WEBKIT_SCRIPT_DIALOG_CONFIRM || type == WEBKIT_SCRIPT_DIALOG_BEFORE_UNLOAD_CONFIRM)
    webkit_script_dialog_confirm_set_confirmed(tab->question, accepts);
  if (type == WEBKIT_SCRIPT_DIALOG_PROMPT && accepts)
    webkit_script_dialog_prompt_set_text(tab->question, words);
  end_question(tab);
}

static void sign_in_gone(WebKitAuthenticationRequest *of, gpointer data) {
  Tab *tab = data;
  if (tab->sign_in != of) return;
  tab->sign_in = NULL;
  tell("authed", tab->number, NULL);
  g_object_unref(of);
}

static gboolean signs_in(WebKitWebView *of, WebKitAuthenticationRequest *request, gpointer data) {
  Tab *tab = data;
  switch (webkit_authentication_request_get_scheme(request)) {
    case WEBKIT_AUTHENTICATION_SCHEME_DEFAULT:
    case WEBKIT_AUTHENTICATION_SCHEME_HTTP_BASIC:
    case WEBKIT_AUTHENTICATION_SCHEME_HTTP_DIGEST:
    case WEBKIT_AUTHENTICATION_SCHEME_NTLM:
      break;
    default:
      webkit_authentication_request_cancel(request);
      return TRUE;
  }
  if (tab->sign_in) {
    webkit_authentication_request_cancel(request);
    return TRUE;
  }
  webkit_authentication_request_set_can_save_credentials(request, FALSE);
  tab->sign_in = g_object_ref(request);
  g_signal_connect(request, "cancelled", G_CALLBACK(sign_in_gone), tab);
  const char *host = webkit_authentication_request_get_host(request);
  char *place = g_strdup_printf("%s:%u", host ? host : "",
                                webkit_authentication_request_get_port(request));
  char *realm = cut(webkit_authentication_request_get_realm(request), LONGEST_TITLE);
  tell("auth", tab->number, place, realm, yes(webkit_authentication_request_is_retry(request)),
       NULL);
  g_free(realm);
  g_free(place);
  return TRUE;
}

static gboolean chooses(WebKitWebView *of, WebKitFileChooserRequest *request, gpointer data) {
  Tab *tab = data;
  if (!is_pressed(tab, TRUE)) {
    webkit_file_chooser_request_cancel(request);
    return TRUE;
  }
  end_chooser(tab, NULL);
  tab->chooser = g_object_ref(request);
  const char *const *kinds = webkit_file_chooser_request_get_mime_types(request);
  char *joined = kinds ? g_strjoinv(",", (char **)kinds) : g_strdup("");
  char *short_ = cut(joined, LONGEST_QUESTION);
  tell("files", tab->number, yes(webkit_file_chooser_request_get_select_multiple(request)), short_,
       NULL);
  g_free(short_);
  g_free(joined);
  return TRUE;
}

static void opens_link(GSimpleAction *action, GVariant *none, gpointer data) {
  guint number = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(action), "of"));
  tell("opens", number, (const char *)data, yes(FALSE), NULL);
}

/* The engine's own way to a new window from here is one without a press, which is refused. */
static gboolean shows_menu(WebKitWebView *of, WebKitContextMenu *menu, GdkEvent *event,
                           WebKitHitTestResult *on, gpointer data) {
  gboolean has_none = only_known(menu, TRUE);
  if (drive_is_agents(((Tab *)data)->drive)) return TRUE;
  const char *link = webkit_hit_test_result_context_is_link(on)
                         ? webkit_hit_test_result_get_link_uri(on)
                         : NULL;
  if (!link || !is_web(link)) return has_none;
  GSimpleAction *action = g_simple_action_new("open-link", NULL);
  g_object_set_data(G_OBJECT(action), "of", GUINT_TO_POINTER(((Tab *)data)->number));
  g_signal_connect_data(action, "activate", G_CALLBACK(opens_link), cut(link, LONGEST_ADDRESS),
                        (GClosureNotify)(void (*)(void))g_free, 0);
  webkit_context_menu_prepend(menu, webkit_context_menu_item_new_from_gaction(
                                        G_ACTION(action), "Open Link in New Tab", NULL));
  g_object_unref(action);
  return FALSE;
}

static void counted(WebKitFindController *of, guint count, gpointer data) {
  char *number = g_strdup_printf("%u", count);
  tell("found", ((Tab *)data)->number, number, NULL);
  g_free(number);
}

static void not_found(WebKitFindController *of, gpointer data) { counted(of, 0, data); }

/* Downloads. */

static void forget_download(gpointer data, GObject *gone) {
  Download *download = data;
  g_hash_table_remove(running, gone);
  if (download->file) g_unlink(download->file);
  g_free(download->name);
  g_free(download->file);
  g_free(download);
}

static gboolean destined(WebKitDownload *of, const char *name, gpointer data) {
  Download *download = data;
  g_free(download->name);
  download->name = cut(name, LONGEST_TITLE);
  /* Under a name of ours: the page's is only words until the person saves it. */
  char *id = g_strdup_printf("%u", download->id);
  g_free(download->file);
  download->file = g_build_filename(downloads, id, NULL);
  char *address = g_filename_to_uri(download->file, NULL, NULL);
  if (address) webkit_download_set_destination(of, address);
  g_free(address);
  g_free(id);
  return TRUE;
}

static void received(WebKitDownload *of, guint64 bytes, gpointer data) {
  Download *download = data;
  download->bytes += bytes;
  if (download->bytes > LARGEST_DOWNLOAD) webkit_download_cancel(of);
}

/* Where it came from in the end, after what it was led through. */
static char *came_from(WebKitDownload *of) {
  WebKitURIResponse *response = webkit_download_get_response(of);
  const char *from = response ? webkit_uri_response_get_uri(response) : NULL;
  if (!from || !*from) from = webkit_uri_request_get_uri(webkit_download_get_request(of));
  return cut(from ? from : "", LONGEST_ADDRESS);
}

static char *lasted(const Download *download) {
  return g_strdup_printf("%" G_GINT64_FORMAT, (g_get_monotonic_time() - download->began) / 1000);
}

static void broke(WebKitDownload *of, GError *error, gpointer data) {
  Download *download = data;
  /* "finished" comes after this too. */
  download->has_ended = TRUE;
  if (download->file) g_unlink(download->file);
  char *from = came_from(of), *took = lasted(download);
  tell("broken", download->of, download->name ? download->name : "", from, took, NULL);
  g_free(took);
  g_free(from);
}

static void finished(WebKitDownload *of, gpointer data) {
  Download *download = data;
  if (download->has_ended || !download->file) return;
  download->has_ended = TRUE;
  char *id = g_strdup_printf("%u", download->id);
  char *bytes = g_strdup_printf("%" G_GUINT64_FORMAT, download->bytes);
  char *from = came_from(of), *took = lasted(download);
  tell("downloaded", download->of, id, bytes, download->name, from, took, NULL);
  g_free(took);
  g_free(from);
  g_free(bytes);
  g_free(id);
  g_hash_table_insert(kept, GUINT_TO_POINTER(download->id), g_steal_pointer(&download->file));
}

static void drop_file(gpointer file) {
  g_unlink(file);
  g_free(file);
}

static void downloads_it(WebKitWebContext *of, WebKitDownload *download, gpointer data) {
  WebKitWebView *view = webkit_download_get_web_view(download);
  Tab *tab = view ? tab_of(view) : NULL;
  const char *address = webkit_uri_request_get_uri(webkit_download_get_request(download));
  /* From a page's menu it comes without having been asked for. */
  gboolean is_this_computers = !is_here && way != OPEN && is_local(address);
  if (!tab || is_this_computers ||
      g_hash_table_size(running) + g_hash_table_size(kept) >= MOST_DOWNLOADS) {
    char *last = g_path_get_basename(address ? address : "");
    char *name = cut(last, LONGEST_TITLE);
    char *from = cut(address ? address : "", LONGEST_ADDRESS);
    if (tab) tell("broken", tab->number, name, from, "0", NULL);
    g_free(from);
    g_free(name);
    g_free(last);
    webkit_download_cancel(download);
    return;
  }
  Download *one = g_new0(Download, 1);
  one->of = tab->number;
  one->id = next_download++;
  one->began = g_get_monotonic_time();
  g_hash_table_insert(running, download, one);
  g_object_weak_ref(G_OBJECT(download), forget_download, one);
  g_signal_connect(download, "decide-destination", G_CALLBACK(destined), one);
  g_signal_connect(download, "received-data", G_CALLBACK(received), one);
  g_signal_connect(download, "failed", G_CALLBACK(broke), one);
  g_signal_connect(download, "finished", G_CALLBACK(finished), one);
}

/* Those of a tab that is gone, or with 0 all: nobody is there to save them. */
static void end_downloads(guint tab) {
  GPtrArray *ends = g_ptr_array_new_with_free_func(g_object_unref);
  GHashTableIter each;
  gpointer download, one;
  g_hash_table_iter_init(&each, running);
  while (g_hash_table_iter_next(&each, &download, &one)) {
    Download *of = one;
    if (of->has_ended || (tab && of->of != tab)) continue;
    of->has_ended = TRUE;
    if (of->file) g_unlink(of->file);
    g_ptr_array_add(ends, g_object_ref(download));
  }
  for (guint at = 0; at < ends->len; at++) webkit_download_cancel(ends->pdata[at]);
  g_ptr_array_unref(ends);
}

/* The tabs. */

static void cursor_changed(GObject *window, GParamSpec *of, gpointer data) {
  Tab *tab = data;
  const char *name = cursor_name(GDK_WINDOW(window));
  if (tab->cursor != name) tell("cursor", tab->number, name, NULL);
  tab->cursor = name;
}

static void realized(GtkWidget *widget, gpointer data) {
  g_signal_connect(gtk_widget_get_window(widget), "notify::cursor", G_CALLBACK(cursor_changed), data);
}

/* The app closes tabs, the display only asks: nobody else ends one. */
static gboolean stays(GtkWidget *window, GdkEvent *event, gpointer data) { return TRUE; }

static WebKitWebView *made(Tab *tab, WebKitWebView *opener, gboolean drives) {
  Tab *from = opener ? g_object_get_data(G_OBJECT(opener), "tab") : NULL;
  const Drive *drive = from ? from->drive : NULL;
  /* The server's own computer alone: another one's agents do not work here. */
  drives = drive || (drives && driver && is_here);
  WebKitUserContentManager *content =
      drive ? drive_content(drive) : drives ? new_content() : contents->pdata[0];
  WebKitWebView *view =
      opener ? g_object_new(WEBKIT_TYPE_WEB_VIEW, "related-view", opener, "user-content-manager",
                            content, "settings", settings, NULL)
             : g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, "user-content-manager",
                            content, "settings", settings, NULL);
  tab->view = view;
  if (drives) tab->drive = drive_new(tab->number, view, content, driver, console, drive);
  g_object_set_data(G_OBJECT(view), "tab", tab);
  g_signal_connect(view, "notify::uri", G_CALLBACK(changed), tab);
  g_signal_connect(view, "notify::title", G_CALLBACK(changed), tab);
  g_signal_connect(view, "notify::is-loading", G_CALLBACK(changed), tab);
  g_signal_connect(view, "load-changed", G_CALLBACK(loads), tab);
  g_signal_connect(view, "load-failed", G_CALLBACK(load_failed), tab);
  g_signal_connect(view, "load-failed-with-tls-errors", G_CALLBACK(load_unsafe), tab);
  g_signal_connect(view, "web-process-terminated", G_CALLBACK(crashed), tab);
  g_signal_connect(view, "decide-policy", G_CALLBACK(decide), tab);
  g_signal_connect(view, "create", G_CALLBACK(opens), tab);
  g_signal_connect(view, "close", G_CALLBACK(closes), tab);
  g_signal_connect(view, "script-dialog", G_CALLBACK(asks), tab);
  g_signal_connect(view, "authenticate", G_CALLBACK(signs_in), tab);
  g_signal_connect(view, "run-file-chooser", G_CALLBACK(chooses), tab);
  g_signal_connect(view, "run-color-chooser", G_CALLBACK(leave_out), NULL);
  g_signal_connect(view, "print", G_CALLBACK(leave_out), NULL);
  g_signal_connect(view, "permission-request", G_CALLBACK(refuse), NULL);
  g_signal_connect(view, "context-menu", G_CALLBACK(shows_menu), tab);
  g_signal_connect(view, "realize", G_CALLBACK(realized), tab);
  g_signal_connect(view, "button-press-event", G_CALLBACK(pressed), tab);
  g_signal_connect(view, "key-press-event", G_CALLBACK(pressed), tab);
  g_signal_connect(view, "button-release-event", G_CALLBACK(released), tab);
  g_signal_connect(view, "drag-begin", G_CALLBACK(drags), tab);
  WebKitFindController *find = webkit_web_view_get_find_controller(view);
  g_signal_connect(find, "found-text", G_CALLBACK(counted), tab);
  g_signal_connect(find, "failed-to-find-text", G_CALLBACK(not_found), tab);

  tab->window = gtk_window_new(GTK_WINDOW_TOPLEVEL);
  char *title = g_strdup_printf("talia %u", tab->number);
  gtk_window_set_title(GTK_WINDOW(tab->window), title);
  g_free(title);
  gtk_window_set_decorated(GTK_WINDOW(tab->window), FALSE);
  g_signal_connect(tab->window, "delete-event", G_CALLBACK(stays), NULL);
  gtk_container_add(GTK_CONTAINER(tab->window), GTK_WIDGET(view));
  gtk_widget_show(GTK_WIDGET(view));
  g_hash_table_insert(all, GUINT_TO_POINTER(tab->number), tab);
  return view;
}

static void ended(gpointer data) {
  Tab *tab = data;
  end_downloads(tab->number);
  forget_held(tab->number);
  end_question(tab);
  end_chooser(tab, NULL);
  end_sign_in(tab, NULL);
  if (tab->waits) g_source_remove(tab->waits);
  g_object_set_data(G_OBJECT(tab->view), "tab", NULL);
  g_signal_handlers_disconnect_by_data(webkit_web_view_get_find_controller(tab->view), tab);
  g_signal_handlers_disconnect_by_data(tab->view, tab);
  GdkWindow *window = gtk_widget_get_window(GTK_WIDGET(tab->view));
  if (window) g_signal_handlers_disconnect_by_data(window, tab);
  drive_free(tab->drive);
  gtk_widget_destroy(tab->window);
  g_free(tab->refused);
  g_rc_box_release(tab->looked);
  g_free(tab);
}

/* A page that an agent works in, or that is recorded, is there also while nobody looks: a hidden one
 * draws nothing and takes no press. */
static void see(Tab *tab) {
  if (tab->is_seen || tab->is_kept)
    gtk_widget_show(tab->window);
  else
    gtk_widget_hide(tab->window);
}

/* The cookies that the app brings from another browser. Nothing of them is ever said or printed: the
 * answer has only the places of those that were not taken. */
typedef struct {
  guint number, count, open;
  gboolean is_whole;
  GString *refused;
} Import;

typedef struct {
  Import *import;
  guint at;
} Added;

static Import *import;

static void import_ends(Import *one) {
  if (!one->is_whole || one->open) return;
  char *words = g_strdup_printf("%u %s", one->number, one->refused->str);
  say("imported", words);
  g_free(words);
  g_string_free(one->refused, TRUE);
  g_free(one);
}

static void not_added(Import *one, guint at) {
  g_string_append_printf(one->refused, "%s%u", one->refused->len ? "," : "", at);
}

/* By then it is in the file: the engine writes each as it comes. */
static void cookie_added(GObject *manager, GAsyncResult *result, gpointer data) {
  Added *added = data;
  if (!webkit_cookie_manager_add_cookie_finish(WEBKIT_COOKIE_MANAGER(manager), result, NULL))
    not_added(added->import, added->at);
  added->import->open--;
  import_ends(added->import);
  g_free(added);
}

/* <name> <value> <domain> <path> <expires, seconds since 1970, or nothing> <lax|strict|none> <secure> <http only> */
static void add_cookie(guint number, char **words, guint count) {
  if (!import) {
    import = g_new0(Import, 1);
    import->number = number;
    import->refused = g_string_new(NULL);
  }
  guint at = import->count++;
  SoupCookie *cookie = count < 8 ? NULL : soup_cookie_new(words[0], words[1], words[2], words[3], -1);
  /* libsoup drops one for a whole public suffix, such as github.io, and does not say so. */
  const char *domain = cookie ? soup_cookie_get_domain(cookie) : NULL;
  if (!domain || (!g_hostname_is_ip_address(domain) && soup_tld_domain_is_public_suffix(domain))) {
    g_clear_pointer(&cookie, soup_cookie_free);
    not_added(import, at);
    return;
  }
  if (*words[4]) {
    GDateTime *expires = g_date_time_new_from_unix_utc(g_ascii_strtoll(words[4], NULL, 10));
    if (expires) {
      soup_cookie_set_expires(cookie, expires);
      g_date_time_unref(expires);
    }
  }
  soup_cookie_set_same_site_policy(cookie, !strcmp(words[5], "none")     ? SOUP_SAME_SITE_POLICY_NONE
                                           : !strcmp(words[5], "strict") ? SOUP_SAME_SITE_POLICY_STRICT
                                                                         : SOUP_SAME_SITE_POLICY_LAX);
  soup_cookie_set_secure(cookie, !strcmp(words[6], "1"));
  soup_cookie_set_http_only(cookie, !strcmp(words[7], "1"));
  Added *added = g_new0(Added, 1);
  added->import = import;
  added->at = at;
  import->open++;
  WebKitWebsiteDataManager *manager = webkit_web_context_get_website_data_manager(context);
  webkit_cookie_manager_add_cookie(webkit_website_data_manager_get_cookie_manager(manager), cookie, NULL,
                                   cookie_added, added);
  soup_cookie_free(cookie);
}

/* That was the last one. */
static void cookies_are_whole(guint number) {
  Import *one = import;
  import = NULL;
  if (!one) {
    one = g_new0(Import, 1);
    one->number = number;
    one->refused = g_string_new(NULL);
  }
  one->is_whole = TRUE;
  import_ends(one);
}

/* What the app says. */

static void told(char *line) {
  char **words = g_strsplit(line, " ", -1);
  guint count = g_strv_length(words);
  for (guint at = 0; at < count; at++) {
    /* A field that is none, such as one with a zero in it, is empty. */
    char *plain = g_uri_unescape_string(words[at], NULL);
    g_free(words[at]);
    words[at] = plain ? plain : g_strdup("");
  }
  if (count < 2) {
    g_strfreev(words);
    return;
  }
  const char *what = words[0], *with = count > 2 ? words[2] : "", *more = count > 3 ? words[3] : "";
  guint number = strtoul(words[1], NULL, 10);
  Tab *tab = g_hash_table_lookup(all, GUINT_TO_POINTER(number));
  gboolean is = !strcmp(with, "1");
#define IS(name) (!strcmp(what, name))
  /* A page that asks waits, and goes nowhere before it is answered. */
  if (tab && (IS("go") || IS("back") || IS("forward") || IS("reload") || IS("hard"))) {
    end_question(tab);
    tab->leads = 0;
  }
  if (IS("here")) {
    server_is_here(is);
  } else if (IS("door")) {
    door(with, more);
  } else if (IS("drives")) {
    if (*with && !driver) {
      driver = g_strdup(with);
      console = g_strdup(more);
    }
  } else if (IS("scheme")) {
    g_object_set(gtk_settings_get_default(), "gtk-application-prefer-dark-theme",
                 !strcmp(with, "dark"), NULL);
  } else if (IS("drop")) {
    g_hash_table_remove(kept, GUINT_TO_POINTER(strtoul(with, NULL, 10)));
  } else if (IS("clear")) {
    WebKitWebsiteDataTypes types = WEBKIT_WEBSITE_DATA_ALL;
    const WebKitWebsiteDataTypes cache =
        WEBKIT_WEBSITE_DATA_MEMORY_CACHE | WEBKIT_WEBSITE_DATA_DISK_CACHE;
    /* With the cookies goes all that a site knows a person by. */
    if (!strcmp(with, "cookies")) types &= ~cache;
    if (!strcmp(with, "cache")) types = cache;
    webkit_website_data_manager_clear(webkit_web_context_get_website_data_manager(context), types, 0,
                                      NULL, NULL, NULL);
  } else if (IS("cookie")) {
    add_cookie(number, words + 2, count - 2);
  } else if (IS("cookies")) {
    cookies_are_whole(number);
  } else if (IS("open") && !tab && number < FIRST_OF_PAGES) {
    tab = g_new0(Tab, 1);
    tab->looked = g_rc_box_new0(gint64);
    tab->number = number;
    /* What the tabs before it left behind has nobody to go wrong for. */
    if (!g_hash_table_size(all)) needs_no_door();
    made(tab, NULL, !strcmp(more, "1"));
    go(tab, with);
  } else if (!tab) {
    /* It has just been closed. */
  } else if (IS("take")) {
    tab->is_new = FALSE;
    moved(tab);
  } else if (IS("seen")) {
    tab->is_seen = is;
    see(tab);
    if (is) gtk_widget_grab_focus(GTK_WIDGET(tab->view));
  } else if (IS("kept")) {
    tab->is_kept = is;
    see(tab);
  } else if (IS("look")) {
    looks_at(tab, with, !strcmp(more, "1"), count > 4 ? words[4] : "");
  } else if (tab->drive && drive_told(tab->drive, what, count - 2, words + 2)) {
    /* An agent's. Its scripts may do what a press may. */
    if (IS("run")) tab->pressed = g_get_monotonic_time();
  } else if (IS("close")) {
    /* The app shuts the door with the last tab, which still says goodbye to its server. */
    if (g_hash_table_size(all) == 1) loses_door();
    g_hash_table_remove(all, GUINT_TO_POINTER(number));
  } else if (IS("go")) {
    go(tab, with);
  } else if (IS("back")) {
    webkit_web_view_go_back(tab->view);
  } else if (IS("forward")) {
    webkit_web_view_go_forward(tab->view);
  } else if (IS("stop")) {
    forget_held(number);
    webkit_web_view_stop_loading(tab->view);
    moved(tab);
  } else if (IS("reload")) {
    webkit_web_view_reload(tab->view);
  } else if (IS("hard")) {
    webkit_web_view_reload_bypass_cache(tab->view);
  } else if (IS("zoom")) {
    webkit_web_view_set_zoom_level(tab->view, CLAMP(g_ascii_strtod(with, NULL), 0.05, 10));
  } else if (IS("answer")) {
    answered(tab, is, more);
  } else if (IS("sign")) {
    WebKitCredential *credential =
        count > 3 ? webkit_credential_new(with, more, WEBKIT_CREDENTIAL_PERSISTENCE_FOR_SESSION)
                  : NULL;
    end_sign_in(tab, credential);
    if (credential) webkit_credential_free(credential);
  } else if (IS("give")) {
    end_chooser(tab, (const char *const *)words + 2);
  } else if (IS("find")) {
    WebKitFindController *find = webkit_web_view_get_find_controller(tab->view);
    webkit_find_controller_search(
        find, with, WEBKIT_FIND_OPTIONS_CASE_INSENSITIVE | WEBKIT_FIND_OPTIONS_WRAP_AROUND, 1000);
  } else if (IS("next")) {
    webkit_find_controller_search_next(webkit_web_view_get_find_controller(tab->view));
  } else if (IS("previous")) {
    webkit_find_controller_search_previous(webkit_web_view_get_find_controller(tab->view));
  } else if (IS("unfind")) {
    webkit_find_controller_search_finish(webkit_web_view_get_find_controller(tab->view));
  }
#undef IS
  g_strfreev(words);
}

static WebKitWebView *first;

static void begins(void) {
  gtk_widget_destroy(GTK_WIDGET(first));
  g_clear_object(&first);
  listen(told);
}

int tabs(int count, char **words) {
  if (count < 4) return 2;
  const char *folder = words[2];
  downloads = words[3];
  all = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, ended);
  running = g_hash_table_new(g_direct_hash, g_direct_equal);
  kept = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, drop_file);

  WebKitWebsiteDataManager *manager;
  if (*folder) {
    char *data = g_build_filename(folder, "data", NULL);
    char *cache = g_build_filename(folder, "cache", NULL);
    manager = webkit_website_data_manager_new("base-data-directory", data, "base-cache-directory",
                                              cache, NULL);
    char *cookies = g_build_filename(folder, "cookies.sqlite", NULL);
    webkit_cookie_manager_set_persistent_storage(
        webkit_website_data_manager_get_cookie_manager(manager), cookies,
        WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE);
    g_free(cookies);
    g_free(cache);
    g_free(data);
  } else {
    manager = webkit_website_data_manager_new_ephemeral();
  }
  webkit_website_data_manager_set_itp_enabled(manager, TRUE);
  context = webkit_web_context_new_with_website_data_manager(manager);
  /* From a page with TLS too. */
  webkit_web_context_register_uri_scheme(context, TELLS, named, NULL, NULL);
  webkit_security_manager_register_uri_scheme_as_secure(
      webkit_web_context_get_security_manager(context), TELLS);
  /* Without one no tab (box.c). */
  webkit_web_context_set_sandbox_enabled(context, TRUE);
  g_signal_connect(context, "download-started", G_CALLBACK(downloads_it), NULL);

  held = g_ptr_array_new_with_free_func(drop_held);
  make_rules();
  /* No tab without them: a public page could reach the router. */
  if (!for_here || !for_elsewhere || !for_all) return 1;
  contents = g_ptr_array_new_with_free_func(g_object_unref);
  new_content();
  closes_off(TRUE);

  settings = webkit_settings_new_with_settings(
      "enable-developer-extras", FALSE, "javascript-can-open-windows-automatically", FALSE,
      "media-playback-requires-user-gesture", TRUE, "enable-back-forward-navigation-gestures", FALSE,
      "enable-smooth-scrolling", FALSE, "enable-fullscreen", FALSE, NULL);
  is_guarded = lets_workers(FALSE);

  /* What the engine does about it is the same for all pages of this program. */
  first = g_object_ref_sink(g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, NULL));
  needs_box(first, begins);
  gtk_main();
  /* So that what is written down is whole. */
  end_downloads(0);
  g_hash_table_destroy(all);
  g_hash_table_destroy(kept);
  g_ptr_array_unref(contents);
  g_object_unref(context);
  g_object_unref(manager);
  return 0;
}
