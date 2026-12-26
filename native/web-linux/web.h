/* What the two programs in this one share: a page of its own (main.c) and a browser's tabs
 * (tabs.c, drive.c). */

#ifndef TALIA_WEB_H
#define TALIA_WEB_H

#include <gtk/gtk.h>
#include <webkit2/webkit2.h>

/* A line to the app: "what with". Nothing is said where `with` has a line break in it. */
void say(const char *what, const char *with);
/* Calls `told` with each line of the app's, and ends the program when the app is gone. */
void listen(void (*told)(char *line));
gboolean is_web(const char *address);
/* The CSS name of the cursor a window has. */
const char *cursor_name(GdkWindow *window);
/* Takes what the app does not do out of a page's menu. True for one with nothing left. */
gboolean only_known(WebKitContextMenu *menu, gboolean is_tab);
gboolean refuse(WebKitWebView *of, WebKitPermissionRequest *request, gpointer data);
/* What would open a window of its own. */
gboolean leave_out(WebKitWebView *of, gpointer request, gpointer data);

/* As `say`, of a tab. The fields end with NULL. */
void tell(const char *what, guint of, ...);

/* What drives a tab (drive.c). */
typedef struct Drive Drive;
Drive *drive_new(guint number, WebKitWebView *view, WebKitUserContentManager *content,
                 const char *page, const char *console);
void drive_free(Drive *drive);
/* Whether the page's menu is one that the person did not ask for. */
gboolean drive_hides_menu(const Drive *drive);
/* Whether it was for it. `with` has `count` fields. */
gboolean drive_told(Drive *drive, const char *what, guint count, char **with);

int tabs(int count, char **words, gboolean boxed);

#endif
