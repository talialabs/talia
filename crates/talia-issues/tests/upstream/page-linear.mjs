// The Linear that the browser step of the issue trackers talks to: the invented
// workspace of `tracker-fixtures.mjs`, over plain HTTP on this machine. The
// server is pointed here with `T3CODE_LINEAR_API_URL`, which upstream reads too.

import { createServer } from "node:http";

import { LINEAR_KEY, linear } from "./tracker-fixtures.mjs";

export const LINEAR = {
  key: LINEAR_KEY,
  wrongKey: "lin_api_invented_and_wrong",
  team: "Engineering (ENG)",
  row: "Title of ENG-7",
  body: "The body of seven.",
  said: "A word from the walk",
};

/** `asked` lists the operations, in the order they came. */
export async function serveLinear() {
  const asked = [];
  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      let answer;
      try {
        const body = JSON.parse(Buffer.concat(chunks).toString());
        asked.push(body.operationName);
        answer = linear({ authorization: request.headers.authorization, body });
      } catch (error) {
        answer = { status: 500, body: { errors: [{ message: String(error.message) }] } };
      }
      response.writeHead(answer.status ?? 200, { "content-type": "application/json", ...answer.headers });
      response.end(JSON.stringify(answer.body));
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}/graphql`,
    asked,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}
