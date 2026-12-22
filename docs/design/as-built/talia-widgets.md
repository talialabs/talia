# talia-widgets

`homeWidgets.subscribe`, `homeWidgets.applyEdits` and `homeWidgets.delete`
(upstream `homeWidgets.ts`): the widgets an agent writes for the Home Screen of
the user's phone, in the table `home_widgets`. `WidgetsFeature` registers the
three methods. `Widgets::set` creates and replaces a widget as upstream's
`t3_widget_set` does.

Only upstream's phone app calls these methods; the web app never does (no walk
step).

## Not built

- The agent tools `t3_widget_set`, `t3_widget_list` and `t3_widget_delete`
  (talia-mcp). Upstream serves them only behind its `home_widgets` flag, so a
  widget can exist on a talia server only if a T3 Code server wrote it.
- The `cause` upstream sends with a database or decoding error: talia logs it.

## Proof

`tests/upstream/record.sh` runs `cases.json` through upstream's service on an
in-memory database with a fixed clock and fixed random bytes; the test compares
every answer and every stored row byte for byte.
