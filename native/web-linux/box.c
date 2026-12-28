/* Whether the engine keeps a page in a box here ("box" as the first argument): a page of ours is loaded with the box on,
 * as a tab's is, and the process that runs it is looked at. Only that tells: the engine ends where the system makes it no
 * box, and in some containers it runs the page without one and says nothing. */

#define _GNU_SOURCE
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <unistd.h>

#include "web.h"

/* A number of a process's, as the system tells it in /proc/<pid>/status; of "NSpid" how many there are, one for each
 * space of processes that it is in. */
static int number(int pid, const char *what, gboolean how_many) {
  char *file = g_strdup_printf("/proc/%d/status", pid), *all = NULL;
  int is = -1;
  if (g_file_get_contents(file, &all, NULL, NULL)) {
    char **lines = g_strsplit(all, "\n", -1);
    for (char **line = lines; *line; line++) {
      char *with = strchr(*line, ':');
      if (!with || strncmp(*line, what, with - *line) || strlen(what) != (gsize)(with - *line)) continue;
      char **words = g_strsplit_set(g_strstrip(with + 1), " \t", -1);
      is = how_many ? (int)g_strv_length(words) : atoi(words[0]);
      g_strfreev(words);
    }
    g_strfreev(lines);
  }
  g_free(all);
  g_free(file);
  return is;
}

static gboolean is_of_ours(int pid) {
  int us = getpid();
  for (int above = 0; pid > 1 && above < 16; above++) {
    if (pid == us) return TRUE;
    pid = number(pid, "PPid", FALSE);
  }
  return FALSE;
}

/* All processes that run pages have a space of processes of their own and a filter for what they ask of the system. */
static gboolean is_boxed(void) {
  int here = number(getpid(), "NSpid", TRUE), boxed = 0, open = 0;
  GDir *all = g_dir_open("/proc", 0, NULL);
  for (const char *name; all && (name = g_dir_read_name(all));) {
    int pid = atoi(name);
    char *file = g_strdup_printf("/proc/%d/comm", pid), *is = NULL;
    if (pid > 0 && g_file_get_contents(file, &is, NULL, NULL) && g_str_has_prefix(is, "WebKitWebProces") &&
        is_of_ours(pid)) {
      if (number(pid, "NSpid", TRUE) > here && number(pid, "Seccomp", FALSE) == 2)
        boxed++;
      else
        open++;
    }
    g_free(is);
    g_free(file);
  }
  if (all) g_dir_close(all);
  return boxed > 0 && !open;
}

static void loaded(WebKitWebView *of, WebKitLoadEvent event, gpointer data) {
  if (event != WEBKIT_LOAD_FINISHED) return;
  say("box", is_boxed() ? "1" : "0");
  gtk_main_quit();
}

static void ended(WebKitWebView *of, WebKitWebProcessTerminationReason why, gpointer data) { _exit(3); }

/* Where the box fails the engine ends by a signal: nobody wants to be told of a crash. */
static void quiet(void) { setrlimit(RLIMIT_CORE, &(struct rlimit){0, 0}); }

static guint waits;

static void checked(WebKitWebView *of, WebKitLoadEvent event, gpointer then) {
  if (event != WEBKIT_LOAD_FINISHED) return;
  if (!is_boxed()) {
    g_printerr("talia: the engine left the sandbox out\n");
    _exit(4);
  }
  g_source_remove(waits);
  g_signal_handlers_disconnect_by_func(of, G_CALLBACK(checked), then);
  g_signal_handlers_disconnect_by_func(of, G_CALLBACK(ended), NULL);
  ((void (*)(void))then)();
}

static gboolean stuck(gpointer data) {
  g_printerr("talia: the sandbox does not start\n");
  _exit(5);
}

void needs_box(WebKitWebView *view, void (*then)(void)) {
  quiet();
  waits = g_timeout_add_seconds(20, stuck, NULL);
  g_signal_connect(view, "load-changed", G_CALLBACK(checked), then);
  g_signal_connect(view, "web-process-terminated", G_CALLBACK(ended), NULL);
  webkit_web_view_load_html(view, "<!doctype html>", NULL);
}

int box(void) {
  quiet();
  WebKitWebContext *context = webkit_web_context_new_ephemeral();
  webkit_web_context_set_sandbox_enabled(context, TRUE);
  WebKitWebView *view = g_object_ref_sink(g_object_new(WEBKIT_TYPE_WEB_VIEW, "web-context", context, NULL));
  g_signal_connect(view, "load-changed", G_CALLBACK(loaded), NULL);
  g_signal_connect(view, "web-process-terminated", G_CALLBACK(ended), NULL);
  webkit_web_view_load_html(view, "<!doctype html><title>box</title>", NULL);
  gtk_main();
  return 0;
}
