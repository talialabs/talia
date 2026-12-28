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
/* At most so many signs of it, for g_free. */
char *cut(const char *words, glong most);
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
/* `opener` is what drives the tab whose page opened this one, or none. */
Drive *drive_new(guint number, WebKitWebView *view, WebKitUserContentManager *content,
                 const char *page, const char *console, const Drive *opener);
/* What a tab that its page opens is made with. */
WebKitUserContentManager *drive_content(const Drive *drive);
/* A frame of this name is in the tab: it loaded TELLS with it. */
#define TELLS "talia-driver"
void drive_named(Drive *drive, const char *frame);
void drive_free(Drive *drive);
/* Whether what the page does now is the agent's doing and not the person's. */
gboolean drive_is_agents(const Drive *drive);
/* What the page opens now, by its script and by Shift. That it is a tab counts once. */
typedef enum { OPENS_UNSAID, OPENS_TAB, OPENS_WINDOW } Opens;
Opens drive_opens(Drive *drive);
/* Another page comes, of which nothing is said yet. */
void drive_leaves(Drive *drive);
/* Whether it was for it. `with` has `count` fields. */
gboolean drive_told(Drive *drive, const char *what, guint count, char **with);

int tabs(int count, char **words);
/* box.c */
int box(void);
/* Before the engine is asked for anything: `needs_box` has to go on within 20 seconds of it, or the program ends. */
void asks_for_box(void);
/* Goes on with `then` once the engine keeps this view, which has shown nothing yet, in a sandbox. Else the program ends:
 * the app's trial can be long ago, and in some containers the engine leaves the sandbox out and says nothing. */
void needs_box(WebKitWebView *view, void (*then)(void));

#endif
