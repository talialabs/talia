// Calls the server, one after the other, and stops at the first that fails:
// node calls.mjs <port> <the test session's secret> '[["preview.open", {...}], ...]'
const [port, secret, calls] = process.argv.slice(2);
const todo = JSON.parse(calls);
const socket = new WebSocket(`ws://127.0.0.1:${port}/ws?orchestrationProtocol=2&wsTicket=${encodeURIComponent(secret)}`);
const fail = (why) => {
  console.error(why);
  process.exit(1);
};
setTimeout(() => fail("no answer in 60 seconds"), 60_000);
socket.onerror = () => fail("no socket");
let id = 0;
const send = () => {
  if (id === todo.length) process.exit(0);
  const [tag, payload] = todo[id];
  id += 1;
  socket.send(JSON.stringify({ _tag: "Request", id: String(id), tag, payload, headers: [] }));
};
socket.onopen = send;
socket.onmessage = ({ data }) => {
  const message = JSON.parse(data);
  if (message._tag !== "Exit" || message.requestId !== String(id)) return;
  if (message.exit._tag !== "Success") fail(data);
  console.log(JSON.stringify(message.exit.value ?? null));
  send();
};
