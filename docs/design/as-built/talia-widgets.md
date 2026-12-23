# talia-widgets

`homeWidgets.subscribe`, `homeWidgets.applyEdits` and `homeWidgets.delete`
(upstream `homeWidgets.ts`): the widgets an agent writes for the Home Screen of
the user's phone, in the table `home_widgets`. `WidgetsFeature` registers the
three methods. `Widgets::set` creates and replaces a widget as upstream's
`t3_widget_set` does.

Only upstream's phone app calls these methods; the web app never does. The
agent tools `t3_widget_set`, `t3_widget_list` and `t3_widget_delete` are in
talia-mcp (`tools/widgets.rs`), behind the `home_widgets` flag as upstream's.
The walk has an agent write a widget and reads the table.

## Not built

- The line of the orchestration instructions that tells an agent to prefer
  `t3_widget_set` over widget code (`WIDGET_ROUTING`): the providers' recorded
  texts were made without it.
- The `cause` upstream sends with a database or decoding error: talia logs it.

## Proof

`tests/upstream/record.sh` runs `cases.json` through upstream's service on an
in-memory database with a fixed clock and fixed random bytes; the test compares
every answer and every stored row byte for byte.
